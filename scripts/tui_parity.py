#!/usr/bin/env python3
"""Compare what the Rust and the Python Freehand show in a terminal.

Each scenario runs one program, then the other, in a pane of a private tmux server (other tmux sessions are not
touched). Both runs use a fresh home in the same directories, a fake Responses API and the same keys, and the
screen is captured at named points. Captures are compared after masking what changes between any two runs:
durations, ports, session ids, dates and the version. Run it with the Python Freehand's interpreter, which supplies
the fake server (tests/fakes.py) and writes the settings:

    $FREEHAND_PY/.venv/bin/python scripts/tui_parity.py [-o DIR] [SCENARIO ...]

FREEHAND_PY is the Python checkout (default ../FreeHand). FREEHAND_PY_BIN and FREEHAND_RS_BIN override the two
programs (default: the checkout's .venv/bin/freehand and target/release/freehand). Captures stay in DIR (default: a
new temporary directory) as SCENARIO/SHOT.SIDE.txt, the text plus a last line with the pane state (alternate
screen, cursor, mouse, line wrap), and SHOT.SIDE.ansi with colours. Compare the actual colours and attributes,
ignoring the phase of the animated shimmer. Exit status 1 means a capture differs or a scenario failed.
"""
from __future__ import annotations

import argparse
import difflib
import itertools
import json
import os
import re
import shlex
import shutil
import subprocess
import sys
import tempfile
import threading
import time
from pathlib import Path

from prompt_toolkit.formatted_text import ANSI, to_formatted_text

ROOT = Path(__file__).resolve().parents[1]
PY_CHECKOUT = Path(os.environ.get("FREEHAND_PY") or ROOT.parent / "FreeHand").resolve()
sys.path.insert(0, str(PY_CHECKOUT / "tests"))
import freehand  # noqa: E402
from fakes import FakeResponses, call, say  # noqa: E402

PROGRAMS = {
    "py": os.environ.get("FREEHAND_PY_BIN") or str(PY_CHECKOUT / ".venv/bin/freehand"),
    "rs": os.environ.get("FREEHAND_RS_BIN") or str(ROOT / "target/release/freehand"),
}
WAIT_S = 10.0
HELLO = "hello " * 60

# A step is ("type", text), ("key", tmux key name, ...), ("wait", regex the screen must show), ("shot", name: the
# screen once it holds still) or ("exit", name: everything left once the program ended, scrollback included).
# A bash call that runs until the script lets it end with a ("touch", "go") step, having written two lines.
RUNNING = "echo line1; echo line2; while [ ! -e go ]; do sleep 0.05; done; echo finished"
# Expand the log, then extend it past the four lines of the live tail before finishing the command.
GROWING = ("printf 'start-%s\\n' first; while [ ! -f more ]; do sleep .05; done; "
           "printf 'middle-%s\\n' arrived; printf 'tail-%s\\n' 1 2 3 4 5 6; "
           "for i in {1..400}; do [ -f finish ] && break; sleep .05; done")
# A bash call that edits the session's context: transcript.json becomes one message of 60000 characters (about 15K
# tokens), which plays the slam.
_MESSAGE = ('{"items": [{"type": "message", "role": "user", "content": [{"type": "input_text", "text": "',
            '"}]}]}')
EDIT = (f"{{ printf '%s' {shlex.quote(_MESSAGE[0])}; head -c 60000 /dev/zero | tr '\\0' x; "
        f"printf '%s' {shlex.quote(_MESSAGE[1])}; }} > \"$FREEHAND_SESSION/transcript.json\"")

# A scenario with hold=N keeps the fake server's answer to request N until a ("release",) step; ("held",) waits until
# that request has come, so the model is surely working.
SCENARIOS: dict[str, dict] = {
    # tests/test_fullscreen.py: test_quitting_gives_the_terminal_back_as_it_was
    "turn": dict(size=(100, 30), key=True, replies=[[say(HELLO)]], steps=[
        ("wait", r"Ask anything"), ("shot", "idle"),
        ("type", "hi"), ("shot", "typed"),
        ("key", "Enter"), ("wait", r"Worked for"), ("shot", "replied"),
        ("key", "C-d"), ("exit", "exit"),
    ]),
    "input-wrap": dict(size=(36, 21), key=True, hold=0, replies=[[say("done")]], steps=[
        ("wait", r"Ask anything"), ("shot", "empty"), ("resize", 37, 21), ("shot", "just-fits"),
        ("resize", 36, 21), ("type", "1234567890" * 3 + "abcd"), ("shot", "edge"),
        ("type", "日本語"), ("shot", "cjk"), ("key", "C-a"), ("type", "!!"), ("shot", "shell"),
        ("key", "C-e", "C-u"), ("type", "wait"), ("key", "Enter"), ("held",), ("shot", "waiting"),
        ("release",), ("wait", "Worked for"), ("key", "C-d"), ("exit", "exit"),
    ]),
    "input-height": dict(size=(46, 24), key=True, replies=[], steps=[
        ("wait", "Ask anything"), ("paste", "\n".join(f"line {i:02d}" for i in range(1, 15))),
        ("wait", "line 14"), ("shot", "bottom"), ("key", *(["Up"] * 13)), ("shot", "top"),
        ("key", "C-c", "C-d"), ("exit", "exit"),
    ]),
    "code": dict(size=(74, 34), key=True, replies=[[say(
        "**Python** and `Rust` ~~old~~\n\n```python\ndef join(name):\n    return 'hello ' + name  # greeting\n```\n\n"
        "```rust\nfn main() {\n    let x = 42;\n    println!(\"{x}\");\n}\n```\n\n"
        "```diff\n-old line\n+new line\n```"
    )]], steps=[
        ("wait", r"Ask anything"), ("type", "sample"), ("key", "Enter"),
        ("wait", r"Worked for"), ("shot", "dark"), ("type", "/theme light"), ("key", "Enter"),
        ("wait", r"light"), ("shot", "light"), ("key", "C-d"), ("exit", "exit"),
    ]),
    "markdown": dict(size=(70, 33), key=True, replies=[[say(
        "## Changes\n\nCheck the command 执行完成后，请检查所有文件的内容（包括子文件夹），然后保存。\n\n"
        "| Folder | Status message | Size |\n|:---|:---:|---:|\n"
        "| tests/unit | Three local changes | 12345 |\n| 短い | **OK** | 1 |"
    )]], steps=[
        ("wait", r"Ask anything"), ("type", "show changes"), ("key", "Enter"),
        ("wait", r"Worked for"), ("shot", "wide"), ("resize", 36, 33), ("shot", "narrow"),
        ("resize", 60, 33), ("shot", "wider"), ("key", "C-d"), ("exit", "exit"),
    ]),
    # tests/test_tui_details.py: a message written while the model works waits for its next step (here the model has
    # none left: the message is the next turn)
    "queue": dict(size=(100, 30), key=True, hold=0, replies=[[say("first reply")], [say("second reply")]], steps=[
        ("wait", r"Ask anything"),
        ("type", "first"), ("key", "Enter"), ("held",), ("shot", "working"),
        ("type", "second"), ("key", "Enter"), ("wait", r"↳ second"), ("shot", "queued"),
        ("release",), ("wait", r"(?s)Worked for.*Worked for"), ("shot", "replied"),
        ("key", "C-d"), ("exit", "exit"),
    ]),
    # tests/test_terminal.py: test_the_activity_line_names_the_running_command_and_times_it
    "running": dict(size=(100, 30), key=True, replies=[[call("bash", 1, command=RUNNING)], [say("done")]], steps=[
        ("wait", r"Ask anything"),
        ("type", "run it"), ("key", "Enter"), ("wait", r"│    line2"), ("shot", "running"),
        ("touch", "go"), ("wait", r"Worked for"), ("shot", "ran"),
        ("key", "C-d"), ("exit", "exit"),
    ]),
    "expanded": dict(size=(100, 34), key=True, replies=[[call("bash", 1, command=GROWING)], [say("done")]], steps=[
        ("wait", r"Ask anything"), ("type", "follow output"), ("key", "Enter"), ("wait", r"start-first"),
        ("key", "C-o"), ("wait", r"Showing every command"), ("touch", "more"), ("wait", r"middle-arrived"),
        ("shot", "growing"), ("touch", "finish"), ("wait", r"Worked for"), ("shot", "finished"),
        ("key", "C-d"), ("exit", "exit"),
    ]),
    # tests/test_context_window.py: test_a_context_edit_plays_the_slam_and_the_bar_shows_the_estimate. The stage is
    # captured once the result has landed and the sparks are gone (its words and bar stay still for about two
    # seconds), and the log once the stage has closed.
    "edit": dict(size=(100, 30), key=True, replies=[[call("bash", 1, command=EDIT)], [say("done")]], steps=[
        ("wait", r"Ask anything"),
        ("type", "edit it"), ("key", "Enter"), ("wait", r"The model edited its own context ·"), ("shot", "landed"),
        ("wait", r"Worked for"), ("shot", "replied"),
        ("key", "C-d"), ("exit", "exit"),
    ]),
    "undo": dict(size=(100, 34), key=True, replies=[[call("bash", 1, command="echo hello > hello.txt")],
                                                   [say("written")]], steps=[
        ("wait", r"Ask anything"), ("type", "greeting"), ("key", "Enter"), ("wait", r"Worked for"),
        ("type", "/diff"), ("key", "Enter"), ("wait", r"\+hello"), ("shot", "changes"),
        ("type", "/undo"), ("key", "Enter"), ("wait", r"Undo these changes"), ("shot", "confirm"),
        ("key", "Down", "Enter"), ("wait", r"Undone: 1 file restored"), ("shot", "restored"),
        ("key", "C-d"), ("exit", "exit"),
    ]),
    "rewind": dict(size=(100, 32), key=True, replies=[[say("kept")],[say("changed")]],steps=[
        ("wait", r"Ask anything"), ("type", "first"), ("key", "Enter"), ("wait", r"Worked for"),
        ("type", "second"), ("key", "Enter"), ("wait", r"(?s)Worked for.*Worked for"),
        ("key", "Escape"), ("wait", "Esc again"), ("key", "Escape"), ("wait","Go back to before"),
        ("shot", "messages"), ("key", "Enter"), ("wait", "Restore conversation"), ("shot", "options"),
        ("key", "Enter"), ("wait","Rewound to before"), ("shot","restored"),
        ("key", "C-c"), ("key", "C-d"), ("exit", "exit"),
    ]),
    "sessions": dict(size=(100, 34), key=True, replies=[[say("kept")]], steps=[
        ("wait", "Ask anything"), ("type", "first"), ("key", "Enter"), ("wait", "Worked for"),
        ("type", "/new"), ("key", "Enter"), ("wait", "New session"), ("shot", "new"),
        ("type", "/resume"), ("key", "Enter"), ("wait", "ctrl.r rename"), ("shot", "choose"),
        ("key", "C-r"), ("wait", "Rename the session"), ("shot", "rename"),
        ("key", "C-u"), ("type", "renamed"), ("key", "Enter"), ("wait", "ctrl.r rename"), ("shot", "renamed"),
        ("key", "C-d"), ("wait","No, keep it"), ("shot", "delete"),
        ("key", "Enter"), ("wait", "ctrl.r rename"), ("key", "Enter"), ("wait", "Resumed ·"), ("shot", "replay"),
        ("key", "C-d"), ("exit", "exit"),
    ]),
    "status": dict(size=(100, 34), key=True, replies=[[say("kept")]], steps=[
        ("wait", "Ask anything"), ("type", "/status"), ("key", "Enter"), ("wait", "Credentials"), ("shot","fresh"),
        ("type", "first"), ("key", "Enter"), ("wait", "Worked for"), ("type", "/usage"), ("key", "Enter"),
        ("wait", "This session: 1 model call"), ("shot", "usage"), ("type","/status"), ("key","Enter"),
        ("wait", "model calls 1"), ("shot","status"), ("type", "/thinking"), ("key", "Enter"),
        ("wait", "nothing anywhere"), ("shot","thinking"), ("key","Down","Enter"),
        ("wait", "Reasoning summaries: full"), ("shot","chosen"), ("key", "C-d"), ("exit", "exit"),
    ]),
    "models": dict(size=(100, 32), key=True, saved=["gpt-6.1-sol","example","another"],replies=[],steps=[
        ("wait", "Ask anything"), ("type", "/model"), ("key","Enter"), ("wait", "Used for this session"),
        ("shot","choose"), ("type","exam"), ("shot","filter"), ("key","Enter"), ("wait","Model: example"),
        ("shot","chosen"), ("type","/effort"), ("key","Enter"), ("wait","Reasoning effort"), ("shot","effort"),
        ("key","Up","Enter"), ("wait","Reasoning effort: medium"), ("shot","changed"),
        ("type","/model exampel"), ("key","Enter"), ("wait","Did you mean one"), ("shot","typo"),
        ("key","Escape"), ("key","C-d"), ("exit","exit"),
    ]),
    "vim": dict(size=(100, 28),key=True, replies=[],steps=[
        ("wait", "Ask anything"), ("type", "/vim"), ("key","Enter"), ("wait", "Vim keys in the input"),
        ("type","hello world"), ("key","Escape"), ("wait", "NORMAL"), ("shot","normal"),
        ("type","0xx"), ("wait","llo world"), ("shot","delete"), ("type","A!"), ("shot","append"),
        ("key","Escape"), ("wait","NORMAL"), ("type","0d$"), ("type","i/vim"), ("key","Enter"),
        ("wait","The usual keys"), ("shot","exit-mode"), ("key","C-d"), ("exit","exit"),
    ]),
    "theme": dict(size=(100, 35), key=True, settings={"context_bar": "line"}, replies=[], steps=[
        ("wait", "Ask anything"), ("type", "/theme"), ("key", "Enter"), ("wait", "follow terminal appearance"),
        ("shot", "choices"), ("key", "Down", "Enter"), ("wait", "Theme: light"), ("shot", "light"),
        ("type", "/theme dark"), ("key", "Enter"), ("wait", "Theme: dark"), ("shot", "dark"),
        ("type", "/skills"), ("key", "Enter"), ("wait", "No skills"), ("shot", "skills"),
        ("key", "C-d"), ("exit", "exit"),
    ]),
    "help": dict(size=(116, 57), key=True, replies=[], steps=[
        ("wait", "Ask anything"), ("type", "/help"), ("key", "Enter"), ("wait", "these keys"),
        ("shot", "wide"), ("resize", 66, 38), ("shot", "narrow"), ("key", "C-d"), ("exit", "exit"),
    ]),
    "menus": dict(size=(100, 30), key=True, replies=[], steps=[
        ("wait", r"Ask anything"),
        ("type", "/"), ("shot", "commands"), ("key", "BSpace"),
        ("type", "?"), ("shot", "shortcuts"), ("key", "Escape"), ("shot", "closed"),
        ("key", "C-d"), ("exit", "exit"),
    ]),
    "shell": dict(size=(112, 25), key=True, replies=[], steps=[
        ("wait", r"Ask anything"), ("type", "!echo hello"), ("shot", "typed"),
        ("key", "Enter"), ("wait", r"will see this output"), ("shot", "shared"),
        ("type", "!!echo private; exit 3"), ("key", "Enter"),
        ("wait", r"(?m)^ +exit 3$"), ("wait", r"Ask anything"), ("shot", "private"),
        ("type", "!echo running; while [ ! -e go ]; do sleep 0.05; done"), ("key", "Enter"),
        ("wait", r"esc to stop waiting"), ("shot", "working"), ("key", "Escape"),
        ("wait", r"stopped: echo"), ("shot", "stopped"), ("key", "C-d"), ("exit", "exit"),
    ]),
    "history": dict(size=(86, 25), key=True, replies=[[say("thanks")]], steps=[
        ("wait", r"Ask anything"), ("type", "earlier"), ("key", "Enter"), ("wait", r"Worked for"),
        ("type", "replace me"), ("key", "C-r"), ("wait", r"Search what you sent"), ("shot", "open"),
        ("type", "ear"), ("shot", "filter"), ("key", "Enter"), ("shot", "selected"),
        ("key", "Up"), ("shot", "restored"), ("key", "C-c"), ("shot", "cleared"),
        ("key", "C-d"), ("exit", "exit"),
    ]),
    "paste": dict(size=(90, 23), key=True, replies=[[say("Got it.")]], images=["one image.png"], steps=[
        ("wait", r"Ask anything"), ("type", "inspect "), ("paste", "one image.png"),
        ("wait", r"inspect \[Image #1\]"), ("shot", "image"),
        ("paste", "many lines\n"*23), ("type", "please"), ("wait", r"\+23 lines\] please"), ("shot", "long"),
        ("key", "Enter"), ("wait", r"Worked for"), ("shot", "replied"),
        ("key", "C-d"), ("exit", "exit"),
    ]),
    "files": dict(size=(84, 20), key=True, replies=[], files=["src/main.rs", "src/lib.rs", "notes.md"], steps=[
        ("wait", r"Ask anything"), ("type", "read @sr"), ("shot", "folder"),
        ("key", "Tab"), ("shot", "inside"), ("type", "mai"), ("shot", "match"),
        ("key", "Enter"), ("shot", "complete"), ("key", "C-u", "C-d"), ("exit", "exit"),
    ]),
    "search": dict(size=(110, 18), key=True, replies=[[say("\n\n".join(
        f"Text {n} is something to find here." for n in range(14)))]], steps=[
        ("wait", r"Ask anything"), ("type", "read it"), ("key", "Enter"), ("wait", r"Worked for"),
        ("type", "my draft"), ("key", "C-f"), ("type", "Find"), ("shot", "match"),
        ("key", "Enter", "n", "n", "n", "n", "n", "n"), ("shot", "older"),
        ("key", "Escape"), ("wait", r"my draft"), ("shot", "draft"),
        ("key", "End", "C-u", "C-d"), ("exit", "exit"),
    ]),
    "small-search": dict(size=(34, 12), key=True, replies=[], steps=[
        ("wait", r"Ask anything"), ("key", "C-f"), ("shot", "start"), ("type", "xyz"), ("shot", "empty"),
        ("key", "Escape"), ("wait", r"Ask anything"), ("key", "C-d"), ("exit", "exit"),
    ]),
    "scroll": dict(size=(86, 18), key=True, replies=[[say("\n\n".join(
        f"Row {n} has **bold words** and text to wrap at a narrower width." for n in range(1, 17)))]], steps=[
        ("wait", r"Ask anything"), ("type", "read along"), ("key", "Enter"), ("wait", r"Worked for"),
        ("key", "PageUp"), ("wait", r"newer lines"), ("shot", "back"),
        ("resize", 48, 18), ("shot", "narrow"), ("key", "PageDown"), ("shot", "forward"),
        ("key", "End"), ("wait", r"Worked for"), ("shot", "bottom"),
        ("resize", 86, 18), ("shot", "wide"), ("key", "C-d"), ("exit", "exit"),
    ]),
    # tests/test_fullscreen.py: test_shortcuts_can_be_paged_in_a_small_terminal
    "small-shortcuts": dict(size=(40, 12), settings={"auth": "none", "api_base": "http://127.0.0.1:1"}, steps=[
        ("wait", r"Ask anything"), ("type", "?"), ("wait", r"1/3"), ("shot", "page1"),
        ("key", "PageDown"), ("wait", r"2/3"), ("shot", "page2"),
        ("key", "Down"), ("wait", r"3/3"), ("shot", "page3"),
        ("key", "Escape"), ("key", "C-d"), ("exit", "exit"),
    ]),
    # tests/test_fullscreen.py: test_small_terminal_setup_reaches_every_choice_and_shows_how_to_cancel
    "small-setup": dict(size=(40, 12), steps=[
        ("wait", r"Set up Freehand"), ("shot", "setup"),
        ("key", "Down", "Down", "Down"), ("wait", r"Another service"), ("shot", "last-choice"),
        ("key", "Escape"), ("wait", r"Ask anything"), ("shot", "cancelled"),
        ("key", "C-d"), ("exit", "exit"),
    ]),
}

TMUX_CONF = """\
set -g default-shell /bin/sh
set -g default-terminal xterm-256color
set -g status off
set -g escape-time 0
set -g history-limit 50000
set -wg remain-on-exit on
"""
# What the program left the terminal in, beside the text.
STATE = ("alternate #{alternate_on}, cursor #{cursor_x},#{cursor_y} shown #{cursor_flag}, "
         "mouse #{mouse_any_flag}#{mouse_button_flag}#{mouse_standard_flag}#{mouse_sgr_flag}, wrap #{wrap_flag}")
SETUP = """\
import json, sys
from pathlib import Path
from freehand import session
for key, value in json.loads(sys.argv[1]).items():
    session.save_setting(key, value)
session.set_trust(Path(sys.argv[2]), True)
"""
DEAD = re.compile(r"(?m)^.*Pane is dead.*\n?")
DROP = {"COPILOT_GITHUB_TOKEN", "GH_TOKEN", "GITHUB_TOKEN", "NO_COLOR"}


def masker(versions: set[str]):
    version = "|".join(re.escape(v) for v in sorted(versions, key=len, reverse=True))
    # a session id, also one the terminal wrapped: that one keeps its line break, so the lines still pair up
    session = r"\b" + "\n?".join([r"\d"] * 8 + ["-"] + [r"\d"] * 6 + ["-"] + ["[0-9a-f]"] * 6) + r"\b"
    rules = [(re.compile(p), r) for p, r in [
        (session, lambda m: re.sub(r"[^\n]+", "<session>", m.group())),
        (r"[◜◠◝◞◡◟](?= Running )", "◜"),
        (r"127\.0\.0\.1:\d+", "127.0.0.1:<port>"),
        (r"\b\d{4}-\d{2}-\d{2}[ T]\d{2}:\d{2}(:\d{2})?", "<time>"),
        (r"\b\d+(\.\d+)?(?=(ms|s)\b)", "<n>"),
        (rf"(?<![\w.])v?({version})(-r\d+)?( \(Rust\))?", "<version>"),
    ]]

    def mask(text: str) -> str:
        for pattern, repl in rules:
            text = pattern.sub(repl, text)
        return text
    return mask


def styles(screen: str) -> list[list[str]]:
    """Compare visible attributes, independent of the order and grouping of tmux's SGR escapes."""
    rows = [[]]
    for style, text in to_formatted_text(ANSI(screen)):
        attrs = [a for a in style.split() if a not in ("ansidefault", "bg:ansidefault")]
        for ch in text:
            if ch == "\n":
                rows.append([])
            else:
                # A foreground change in a blank cell cannot be seen. Its background and underline can.
                visible = attrs
                if ch == " " and "reverse" not in attrs:
                    visible = [a for a in attrs if a.startswith("bg:") or a in ("underline", "strike")]
                rows[-1].append((ch, " ".join(visible)))
    result = []
    for row in rows:
        shimmer = re.match(r"^( ● .+?…)(?=  <n>)", "".join(ch for ch, _ in row))
        if shimmer:
            for i in range(*shimmer.span(1)):
                row[i] = (row[i][0], "")
        # tmux can retain trailing blanks painted in a non-default foreground.
        while row and row[-1] == (" ", ""):
            row.pop()
        result.append([style for _, style in row])
    return result


def environment(home: Path, freehand_home: Path) -> dict[str, str]:
    """The person's environment around a fresh home, without credentials, Freehand variables or tmux."""
    env = {k: v for k, v in os.environ.items()
           if not k.endswith("_API_KEY") and not k.startswith(("FREEHAND_", "TMUX")) and k not in DROP}
    env.update(HOME=str(home), FREEHAND_HOME=str(freehand_home), LANG="en_US.UTF-8", LC_ALL="en_US.UTF-8",
               COLORTERM="truecolor")
    return env


def wait(check, seconds: float = WAIT_S) -> bool:
    end = time.monotonic() + seconds
    while time.monotonic() < end:
        if check():
            return True
        time.sleep(0.05)
    return bool(check())


class Pane:
    """One program in a detached tmux pane of its own server."""

    def __init__(self, conf: Path, env: dict[str, str], cwd: Path, argv: list[str], size: tuple[int, int]):
        self.tmux = ["tmux", "-L", f"fh-tui-parity-{os.getpid()}", "-f", str(conf)]
        self.env = env
        cols, rows = size
        self.run("new-session", "-d", "-s", "fh", "-x", str(cols), "-y", str(rows), "-c", str(cwd),
                 " ".join(shlex.quote(a) for a in argv))
        self.socket = Path(self.show("#{socket_path}"))

    def run(self, *args: str) -> str:
        return subprocess.run([*self.tmux, *args], env=self.env, capture_output=True, text=True, check=True).stdout

    def screen(self, history: bool = False, ansi: bool = False) -> str:
        args = ["capture-pane", "-p", "-t", "fh"] + (["-e"] if ansi else [])
        return DEAD.sub("", self.run(*args, *(["-S", "-", "-E", "-"] if history else [])))

    def show(self, fmt: str) -> str:
        return self.run("display-message", "-p", "-t", "fh", fmt).strip()

    def shot(self, mask, settle: bool = False, history: bool = False) -> tuple[str, str]:
        text, still = self.settle(mask) if settle else (mask(self.screen(history)), True)
        state = self.show(STATE) + ("" if still else ", still changing")
        return f"{text}[{state}]\n", mask(self.screen(history, ansi=True))

    def settle(self, mask, seconds: float = WAIT_S, still: float = 0.5) -> tuple[str, bool]:
        end, last, since = time.monotonic() + seconds, None, time.monotonic()
        while time.monotonic() < end:
            now = mask(self.screen())
            if now != last:
                last, since = now, time.monotonic()
            elif time.monotonic() - since >= still:
                return now, True
            time.sleep(0.1)
        return last or "", False

    def close(self) -> None:
        subprocess.run([*self.tmux, "kill-server"], env=self.env, capture_output=True)
        self.socket.unlink(missing_ok=True)  # tmux leaves the socket file behind


class Run:
    def __init__(self) -> None:
        self.shots: dict[str, tuple[str, str]] = {}
        self.notes: list[str] = []


def run(side: str, scenario: dict, base: Path, mask) -> Run:
    """Run one program through a scenario in base, emptied first so that both programs see the same paths."""
    shutil.rmtree(base, ignore_errors=True)
    home, freehand_home, work = base / "home", base / "freehand-home", base / "work"
    for d in (home, freehand_home, work):
        d.mkdir(parents=True)
    for f in scenario.get("files", []):
        (work / f).parent.mkdir(parents=True, exist_ok=True)
        (work / f).touch()
    for f in scenario.get("images", []):
        (work / f).write_bytes(b"\x89PNG\r\n\x1a\nabc")
    entered, release = threading.Event(), threading.Event()

    def held(output):
        def reply(body):
            entered.set()
            release.wait(WAIT_S * 3)
            return output
        return reply
    replies = [held(r) if n == scenario.get("hold") else r for n, r in enumerate(scenario.get("replies", []))]
    srv = FakeResponses(replies) if "replies" in scenario else None
    settings = {"theme": "dark", "session_titles": "off", **scenario.get("settings", {})}
    if srv:
        settings["api_base"] = srv.url
    if "saved" in scenario:
        settings["connections"] = {"current":{"name":"local", "config":{"api_base":srv.url},
                                               "models":scenario["saved"]}}
    env = environment(home, freehand_home)
    subprocess.run([sys.executable, "-c", SETUP, json.dumps(settings), str(work)], env=env, check=True)
    if scenario.get("key"):
        env["OPENAI_API_KEY"] = "sk-test"
    conf = base / "tmux.conf"
    conf.write_text(TMUX_CONF)
    result = Run()
    pane = Pane(conf, env, work, [PROGRAMS[side], *scenario.get("argv", [])], scenario["size"])
    try:
        for kind, *args in scenario["steps"]:
            if kind == "type":
                pane.run("send-keys", "-t", "fh", "-l", args[0])
            elif kind == "paste":
                pane.run("set-buffer", "--", args[0])
                pane.run("paste-buffer", "-p", "-t", "fh")
            elif kind == "resize":
                pane.run("resize-window", "-t", "fh", "-x", str(args[0]), "-y", str(args[1]))
            elif kind == "key":
                pane.run("send-keys", "-t", "fh", *args)
            elif kind == "wait" and not wait(lambda: re.search(args[0], pane.screen())):
                result.notes.append(f"timed out waiting for {args[0]!r}")
                result.shots["timeout"] = pane.shot(mask)
                break
            elif kind == "held" and not wait(entered.is_set):
                result.notes.append("the held request did not come")
                result.shots["timeout"] = pane.shot(mask)
                break
            elif kind == "release":
                release.set()
            elif kind == "touch":
                (work / args[0]).touch()
            elif kind == "shot":
                result.shots[args[0]] = pane.shot(mask, settle=True)
            elif kind == "exit":
                if not wait(lambda: pane.show("#{pane_dead}") == "1"):
                    result.notes.append("still running")
                    result.shots["timeout"] = pane.shot(mask)
                    break
                status = pane.show("#{pane_dead_status}")
                result.notes.append(f"exit {status}")
                result.shots[args[0]] = pane.shot(mask, history=True)
    finally:
        release.set()
        pane.close()
        if srv:
            result.notes.append(f"{len(srv.requests)} requests")
            srv.close()
    return result


def main() -> int:
    parser = argparse.ArgumentParser(description="Compare the screens of the Rust and the Python Freehand.")
    parser.add_argument("-o", "--out", type=Path, help="where the captures go (default: a new temporary directory)")
    parser.add_argument("scenarios", nargs="*", metavar="SCENARIO", help=f"default: all of {', '.join(SCENARIOS)}")
    args = parser.parse_args()
    unknown = [n for n in args.scenarios if n not in SCENARIOS]
    if unknown:
        parser.error(f"unknown scenario {', '.join(unknown)}; known: {', '.join(SCENARIOS)}")
    for side, program in PROGRAMS.items():
        if not os.access(program, os.X_OK):
            print(f"{side}: {program} is not a program (set FREEHAND_{side.upper()}_BIN)", file=sys.stderr)
            return 2
    if not shutil.which("tmux"):
        print("tmux is missing", file=sys.stderr)
        return 2
    out = (args.out or Path(tempfile.mkdtemp(prefix="fh-tui-parity-"))).resolve()
    scratch = Path(tempfile.mkdtemp(prefix="fh-tui-run-")).resolve()
    rs_version = re.search(r'(?m)^version = "([^"]+)"', (ROOT / "Cargo.toml").read_text()).group(1)
    mask = masker({freehand.__version__, rs_version.split("-r")[0]})
    differing = shots = lines = failed = 0
    try:
        for name in args.scenarios or SCENARIOS:
            runs = {side: run(side, SCENARIOS[name], scratch / "run", mask) for side in PROGRAMS}
            folder = out / name
            folder.mkdir(parents=True, exist_ok=True)
            print(f"== {name}: " + "; ".join(f"{side} {', '.join(r.notes)}" for side, r in runs.items()))
            if runs["py"].notes != runs["rs"].notes or any("exit 0" not in r.notes for r in runs.values()):
                print("  scenario failed or its request count differs")
                failed += 1
            for shot in dict.fromkeys([*runs["py"].shots, *runs["rs"].shots]):
                shots += 1
                texts, colours = {}, {}
                for side, r in runs.items():
                    if shot in r.shots:
                        text, ansi = r.shots[shot]
                        if text.endswith(", still changing]\n"):
                            print(f"  {shot:<12} {side} never settled")
                            failed += 1
                        (folder / f"{shot}.{side}.txt").write_text(text)
                        (folder / f"{shot}.{side}.ansi").write_text(ansi)
                        texts[side] = text
                        colours[side] = styles(ansi)
                if texts.get("py") == texts.get("rs"):
                    rows = [str(i) for i, (a, b) in enumerate(itertools.zip_longest(colours["py"], colours["rs"]), 1)
                            if a != b]
                    if rows:
                        differing += 1
                        lines += len(rows)
                        print(f"  {shot:<12} styles differ on lines {', '.join(rows)}")
                    else:
                        print(f"  {shot:<12} same")
                    continue
                differing += 1
                if len(texts) == 1:
                    side, text = next(iter(texts.items()))
                    lines += len(text.splitlines())
                    print(f"  {shot:<12} only {side}")
                    continue
                a, b = texts["py"].splitlines(), texts["rs"].splitlines()
                diff = difflib.unified_diff(a, b, "py", "rs", lineterm="")
                (folder / f"{shot}.diff").write_text("\n".join(diff) + "\n")
                changed = sum(x != y for x, y in itertools.zip_longest(a, b))
                lines += changed
                print(f"  {shot:<12} differs in {changed} of {max(len(a), len(b))} lines")
    finally:
        shutil.rmtree(scratch, ignore_errors=True)
    print(f"{differing} of {shots} captures differ, in {lines} lines; captures: {out}")
    return 1 if differing or failed else 0


if __name__ == "__main__":
    sys.exit(main())

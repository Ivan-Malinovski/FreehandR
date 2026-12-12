"""Check that a Python session can continue in Rust and vice versa, using offline model servers.

Run with the upstream checkout's virtual environment, as for scripts/tui_parity.py.
    "$FREEHAND_PY/.venv/bin/python" scripts/session_handoff.py
"""
from __future__ import annotations

import json
import os
import subprocess
import sys
import tempfile
from contextlib import closing
from pathlib import Path
from uuid import uuid4

ROOT = Path(__file__).resolve().parents[1]
UPSTREAM = Path(os.environ.get("FREEHAND_PY") or ROOT.parent / "FreeHand").resolve()
sys.path[:0] = [str(UPSTREAM / "tests"), str(UPSTREAM / "src")]

from fake_providers import FakeAnthropic, FakeChat, text, thinking, tool_use  # noqa: E402
from fakes import FakeResponses, call, say  # noqa: E402
from freehand import mcp, session  # noqa: E402

PYTHON = Path(os.environ.get("FREEHAND_PY_BIN") or UPSTREAM / ".venv/bin/freehand").absolute()
RUST = Path(os.environ.get("FREEHAND_RS_BIN") or ROOT / "target/release/freehand").absolute()


def exercise(root: Path, first: Path, second: Path, server, provider: str, model: str):
    home, project = root / ".freehand", root / "shared project"
    home.mkdir(mode=0o700)
    project.mkdir()
    settings = {
        "projects": {session.project_key(project): "trusted"},
        "api_base": server.url, "auth": "none", "session_titles": "off", "provider": provider, "model": model,
        "mcp_servers": {"files": {"command": "unused-local-server"}, "notes": {"url": server.url + "/unused"}},
    }
    # The Anthropic transport requires a nonempty header even for the local test server.
    assert server.url.startswith("http://127.0.0.1:")
    if provider == "anthropic":
        settings.update(auth="api_key", api_key_env="FH_LOOPBACK_ONLY")
    (home / "config.json").write_text(json.dumps(settings), encoding="utf-8")

    def run(program: Path, *args: str):
        env = dict(HOME=str(root), FREEHAND_HOME=str(home), PATH=f"{program.parent}:/usr/bin:/bin",
                   LANG="en_US.UTF-8", NO_COLOR="1", TERM="dumb", COLUMNS="100")
        if provider == "anthropic":
            env["FH_LOOPBACK_ONLY"] = uuid4().hex
        # Resume from elsewhere to exercise the stored working directory.
        result = subprocess.run([program, *args], cwd=root if "--resume" in args else project, env=env,
                                stdin=subprocess.DEVNULL, capture_output=True, text=True, timeout=30)
        if result.returncode:
            raise RuntimeError(f"{program} {args} exited with {result.returncode}: {result.stderr}")
        return result.stdout

    assert "first reply" in run(first, "-p", "First message 日本語")
    directory, = (home / "sessions").iterdir()
    sid = directory.name
    assert "second reply" in run(second, "--resume", sid, "-p", "Write the file")
    assert (project / "answer").read_text() == "42"
    assert "last reply" in run(first, "--resume", sid, "-p", "Confirm")
    assert list((home / "sessions").iterdir()) == [directory]
    assert len(server.requests) == 4
    note = mcp.note(["files", "notes"], "freehand mcp")

    def history(body):
        return json.dumps(body["input" if provider == "openai-responses" else "messages"], ensure_ascii=False)

    for body in server.requests:
        assert [tool.get("function", tool)["name"] for tool in body["tools"]] == ["bash"]
        messages = history(body)
        assert messages.count(json.dumps(note)[1:-1]) == 1
        assert "unused-local-server" not in messages and "/unused" not in messages
        assert "First message 日本語" in messages
    last = history(server.requests[-1])
    for part in ("first reply", "Write the file", "tool output", "second reply", "Confirm"):
        assert part in last, f"lost message after resuming: {part}"

    def compare(*args: str):
        result = run(first, *args)
        assert result == run(second, *args), f"output differs for {args}"
        return result

    assert "last reply" in compare("sessions", "export", sid)
    assert "last reply" in compare("sessions", "export", sid, "--html")
    assert compare("trace", "--verify", sid).startswith("4 of 4 requests rebuild exactly as sent")
    for n, original in enumerate(server.requests, 1):
        saved = json.loads(compare("trace", "--request", str(n), sid))
        # The Anthropic SDK adds this field after Freehand records the request parameters.
        if provider == "anthropic":
            assert "stream" not in saved
            saved["stream"] = True
        assert saved == original, f"unexpected wire body for {provider} request {n}"


def main():
    if not __debug__:
        raise SystemExit("Run the handoff checks without Python optimization so assertions are active.")
    command = "printf 42 > answer && printf 'tool output'"
    cases = [
        ("openai-responses", "gpt-6.1-sol", FakeResponses, [
            [say("first reply")], [call("bash", 1, command=command)], [say("second reply")], [say("last reply")],
        ]),
        ("openai-chat", "example", FakeChat, [
            {"content": "first reply"}, {"reasoning": "Check", "tool_calls": [("bash", {"command": command})]},
            {"content": "second reply"}, {"content": "last reply"},
        ]),
        ("anthropic", "claude-opus-5-5", FakeAnthropic, [
            [text("first reply")], [thinking("Check", "sig"), tool_use("bash", 1, command=command)],
            [text("second reply")], [text("last reply")],
        ]),
    ]
    for provider, model, serve, script in cases:
        for first, second in ((PYTHON, RUST), (RUST, PYTHON)):
            with tempfile.TemporaryDirectory() as tmp, closing(serve(script)) as server:
                exercise(Path(tmp).resolve(), first, second, server, provider, model)
            print(provider, "Python → Rust → Python" if first == PYTHON else "Rust → Python → Rust", "passed")


if __name__ == "__main__":
    main()

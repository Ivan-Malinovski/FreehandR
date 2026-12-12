"""Regenerate the offline renderer cases with the upstream Freehand checkout.

    "$FREEHAND_PY/.venv/bin/python" scripts/renderer_cases.py > tests/data/renderer.json

Only the renderer sees these synthetic events. No session, network or command is used.
"""
from __future__ import annotations

import io
import json
import os
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
PY_CHECKOUT = Path(os.environ.get("FREEHAND_PY") or ROOT.parent / "FreeHand").resolve()
sys.path.insert(0, str(PY_CHECKOUT / "src"))

from rich.console import Console  # noqa: E402
from freehand import ui  # noqa: E402


def stream(name, delta=""):
    return ["stream", {"event": "response." + name, "data": {"delta": delta}}]


def bash(command, output, **options):
    call = {"name": "bash", "args": {"command": command, **options}}
    return [["tool_start", call], ["tool_end", dict(call, result=output)]]


def reply(text):
    return [stream("output_text.delta", text), stream("output_item.done")]


def summary(text):
    return [stream("reasoning_summary_part.added"), stream("reasoning_summary_text.delta", text),
            stream("reasoning_summary_part.done")]


def example(name, events, *, width=80, thinking="titles", interrupt=False, live=False):
    buffer = io.StringIO()
    renderer = ui.Renderer(Console(file=buffer, force_terminal=False, highlight=False, width=width),
                           thinking=thinking, draw_spinner=False, live=live, theme="dark")
    for kind, data in events:
        renderer(kind, data)
    if interrupt:
        renderer.interrupted()
    else:
        renderer.settle()
        renderer.close_line()
    return dict(name=name, width=width, thinking=thinking, interrupt=interrupt, live=live,
                events=events, text=buffer.getvalue())


def cases():
    yield example("failed command", [
        *reply("Checking the tests."), *bash("pytest -q", "".join(f"line {k}\n" for k in range(20)) +
                                            "[exit 1, 2.0s]", timeout_s=600),
        ["transcript_edit", {"when": "mid-turn", "before": 40, "after": 12}],
    ], width=100)
    yield example("silent commands", [
        *bash("printf ''", "[exit 0, 0.0s]"), *bash("line one\nline two\nline three", "[exit 7, 0.1s]"),
        *bash("foo", "command unavailable"), *reply("Done."),
    ])
    yield example("narrow output", [
        *bash("echo this is a quite long command that gets clipped\nls",
              "here is some very long text " * 2 + "\n\nlast\n[exit 0, 0.0s]", timeout_s=30),
    ], width=45)
    for mode in ("titles", "full", "off"):
        yield example("summaries in " + mode, [
            *summary("**Reading and writing files**\n\nI need to check version support.\nThere are two cases."),
            *summary("Checking the tests first.\nThen the server."), *reply("Done."),
        ], thinking=mode, width=32)
    yield example("mixed Latin and CJK text", reply(
        "The log says 执行命令（等待完成），稍后再试。 接着我会更新报告。日本語の「折り返し」も確認。"
    ), width=29)
    table = ("| Folder | Status message | Size |\n|:--|:-:|--:|\n"
             "| tests/unit | Three local changes | 12345 |\n| 短い | OK | 1 |")
    for width in (40, 32, 28, 24, 16):
        yield example(f"table at {width} columns", reply(table), width=width)
    yield example("table without body", reply("| State | Bytes |\n|:---|---:|"), width=35)
    yield example("empty cells", reply("| | |\n|---|---|\n| | |"), width=26)
    yield example("links in cells", reply(
        "| Path | Information |\n| --- | --- |\n| `lib.rs` | [read more](https://example.com) |\n"
        "| `tests` | **One** then *two* |"
    ), width=31)
    yield example("interrupted summary", summary("**Checking the server**\nAn explanation"), interrupt=True)
    yield example("truncated title", summary("A" * 120 + "\nBody"), thinking="full")
    yield example("context changes", [
        ["transcript_edit", {"when": "between turns", "before": 4, "after": 1}],
        ["transcript_edit", {"tokens_before": 48200, "tokens_after_est": 10884}],
        ["transcript_edit", {"viewed": [{"w": 64, "h": 32}], "tokens_before": 180, "tokens_after_est": 204}],
        ["transcript_edit", {"viewed": [{"kb": 23}, {"w": 512, "h": 1024}]}],
        ["compaction_start", {}],
        ["compaction", {"tokens_before": 48200, "estimated_tokens_after": 5000, "fallback": True}],
        ["compaction_failed", {"error": "nothing to compact"}],
    ])
    yield example("retry and fallback", [
        ["model_call", {}], stream("output_text.delta", "cut off"),
        ["retry", {"reason": "HTTP 429", "detail": "too many requests", "status": 429, "wait_s": 8,
                   "attempt": 2, "max_retries": 5}],
        ["model_call", {}], ["retry", {"reason": "connection cut", "wait_s": 0.5}],
        ["model_call", {}], ["transport_fallback", {"message": "trying HTTP", "detail": "closed"}],
        ["model_call", {}], *reply("Done."),
    ])
    yield example("live log on a pipe", [
        *summary("**Looking around**\n\nI will list."),
        *bash("cd /x && ls -la", "a\n[exit 0, 0.1s]"), *bash("cat a.txt", "hi\n[exit 0, 0.1s]"),
        *bash("pytest -q", "boom\n[exit 1, 2.0s]"), *reply("Done.\n"),
    ], live=True, width=100)


if __name__ == "__main__":
    print(json.dumps(list(cases()), ensure_ascii=False, indent=1))

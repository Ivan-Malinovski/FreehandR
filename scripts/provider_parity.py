"""Compare request construction and transcript conversions offline against an upstream checkout.

Run from the Rust root with the upstream virtualenv's Python. No account, provider or session is opened.
    "$FREEHAND_PY/.venv/bin/python" scripts/provider_parity.py
"""
from __future__ import annotations

import itertools
import json
import os
import subprocess
import sys
from collections import Counter
from pathlib import Path
from types import SimpleNamespace

ROOT = Path(__file__).resolve().parents[1]
PY_CHECKOUT = Path(os.environ.get("FREEHAND_PY") or ROOT.parent / "FreeHand").resolve()
sys.path.insert(0, str(PY_CHECKOUT / "src"))

from freehand.runtime import providers as p  # noqa: E402

# Include a call and its result, mixed content, a system note and an interrupted item. Only synthetic data.
ITEMS = [
    {"role": "user", "content": [{"type": "input_text", "text": "list 测试"},
                                 {"type": "input_image", "image_url": "data:image/png;base64,iVBORw0KGgo="}]},
    {"type": "reasoning", "id": "interrupted", "summary": []},
    {"type": "function_call", "id": "old", "name": "bash", "call_id": "call|long/nonstandard.id",
     "arguments": '{"command":"ls"}'},
    {"type": "function_call_output", "call_id": "call|long/nonstandard.id", "output": "example"},
    {"role": "user", "content": "continue"},
    {"type": "message", "id": "reply", "role": "assistant", "content": [{"type": "output_text", "text": "ok"}]},
]
TOOLS = [{"type": "function", "name": "bash", "description": "run",
          "parameters": {"type": "object", "properties": {"command": {"type": "string"}}, "required": ["command"]}}]
HOSTS = {
    "api.openai.com": ["gpt-5", "gpt-6.1-sol", "gpt-7-astra", "o3"],
    "openrouter.ai": ["anthropic/claude-opus-5-5", "google/gemini-4-neon", "minimax/minimax-m4"],
    "api.deepseek.com": ["deepseek-v3.2", "deepseek-v4-pro", "deepseek-flash", "deepseek-v5-pro"],
    "api.mistral.ai": ["mistral-large-4", "deepseek-v4-pro", "mistral-medium-26"],
    "api.moonshot.ai": ["kimi-k2.5", "kimi-k2.7", "kimi-k3", "kimi-k4"],
    "api.z.ai": ["glm-4.7", "glm-5.2", "glm-5.3", "glm-6"],
    "dashscope.aliyuncs.com": ["qwen3.8", "qwen4", "qwen5-max"],
    "generativelanguage.googleapis.com": ["gemini-4-neon"],
    "gateway.invalid": ["model", "glm-6", "kimi-k4", "MiniMax-M4", "deepseek-v4", "claude-opus-6"],
}
for domain in ("api.minimax.io", "api.minimax.cn", "api.minimaxi.com"):
    HOSTS[domain] = ["MiniMax-M4", "MiniMax-M3.1-Flash", "MiniMax-M3", "MiniMax-M2.5"]
EFFORT = [None, "none", "off", "low", "medium", "high", "xhigh", "max"]


def case(op, model, items, host="gateway.invalid", **options):
    cfg = dict(model=model, api_base=f"https://{host}/v1", stream=True, parallel_tool_calls=True, **options)
    return SimpleNamespace(op=op, cfg=cfg, items=items, prompt="Offline comparison.", tools=TOOLS,
                           meta={"session_id": "00000000000040008000000000000001"})


def cases():
    formats = (p.RESPONSES, p.CHAT, p.ANTHROPIC, p.COPILOT)
    transcripts = {dst: p.convert(ITEMS, p.RESPONSES, dst) for dst in formats}
    for src, dst in itertools.product(formats, repeat=2):
        a = case("convert", "", transcripts[src])
        a.src, a.dst = src, dst
        yield a, p.convert(a.items, src, dst)
    for plan, effort, stream in itertools.product([False, True], EFFORT, [False, True]):
        a = case("responses", "gpt-6.1-sol", ITEMS, reasoning_effort=effort, reasoning_summary="auto",
                 max_output_tokens=1024, service_tier="default")
        a.cfg.update(stream=stream, parallel_tool_calls=not stream)
        a.plan = plan
        yield a, p.Responses().body(a, plan)
    for name, effort in itertools.product(["claude-3-5-sonnet", "claude-opus-5-5", "claude-opus-6"], EFFORT):
        items = transcripts[p.ANTHROPIC] + [{"role": "system", "content": "note"}]
        a = case("anthropic", name, items, reasoning_effort=effort, reasoning_summary="auto")
        a.cfg.update(parallel_tool_calls=False)
        yield a, p.Anthropic().params(a)
    for host, models in HOSTS.items():
        for name, effort, style in itertools.product(models, EFFORT, ["auto", "on", "off"]):
            items = transcripts[p.CHAT] + [{"role": "assistant", "content": None, "reasoning_content": "partial"}]
            a = case("chat", name, items, host, reasoning_effort=effort, send_reasoning=style, max_output_tokens=99)
            a._no_stream_options = style == "off"
            if style == "on":
                a.cfg["request_extra"] = {"temperature": 0.1, "reasoning_effort": "low"}
            yield a, p.Chat().body(a)


def main():
    rows = list(cases())
    result = subprocess.run(["cargo", "run", "--quiet", "--locked", "--example", "provider_cases"],
                            input="".join(json.dumps(vars(row)) + "\n" for row, _ in rows),
                            cwd=ROOT, text=True, stdout=subprocess.PIPE, check=True)
    totals, different = Counter(), Counter()
    for (row, wanted), got in zip(rows, result.stdout.splitlines(), strict=True):
        totals[row.op] += 1
        if json.loads(got) != wanted:
            different[row.op, row.cfg["model"], getattr(row, "src", ""), getattr(row, "dst", "")] += 1
    print("Compared", sum(totals.values()), "cases", dict(totals))
    for group, count in different.items():
        print("Differences", *group, count)
    return int(bool(different))


if __name__ == "__main__":
    raise SystemExit(main())

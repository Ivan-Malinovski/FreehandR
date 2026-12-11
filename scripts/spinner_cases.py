#!/usr/bin/env python3
"""Record how the Python Freehand paints its headless activity line (ui.Spinner, Renderer.paint_spinner), for the
tests of src/rich.rs and src/render.rs to compare with: rich's colour codes per colour system, the colour system rich
finds in an environment, and the palette style.detect picks from a setting and COLORFGBG.

    $FREEHAND_PY/.venv/bin/python scripts/spinner_cases.py > tests/data/spinner.json

FREEHAND_PY is the Python checkout (default ../FreeHand). Nothing here reads or writes a Freehand home, and nothing
talks to a model or to the terminal.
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

from rich.color import Color, ColorSystem  # noqa: E402
from rich.console import Console  # noqa: E402
from rich.style import Style  # noqa: E402

from freehand import style  # noqa: E402

SYSTEMS = {"standard": ColorSystem.STANDARD, "256": ColorSystem.EIGHT_BIT, "truecolor": ColorSystem.TRUECOLOR}


def render(hex_: str, text: str, system: ColorSystem) -> str:
    # a new Style each time: a Style keeps the codes of its first render, whatever the colour system
    return Style(color=Color.parse(hex_)).render(text, color_system=system)


def main() -> None:
    hexes = sorted({v for p in style.PALETTES.values() for k, v in p.items() if v.startswith("#")} | {
        "#000000", "#FFFFFF", "#808080", "#7F7F7F", "#FF0000", "#00FF00", "#0000FF", "#AA5500", "#555555"})
    envs = [{}, {"TERM": "dumb"}, {"TERM": "unknown"}, {"TERM": "xterm"}, {"TERM": "xterm-256color"},
            {"TERM": "xterm-kitty"}, {"TERM": "screen-16color"}, {"TERM": "XTERM-256COLOR"}, {"TERM": "vt100"},
            {"TERM": "xterm-256color", "COLORTERM": "truecolor"}, {"TERM": "xterm", "COLORTERM": " 24bit "},
            {"TERM": "dumb", "COLORTERM": "truecolor"}, {"COLORTERM": "yes"}]
    detect = []
    for setting in ("dark", "light", "auto", None, "sepia"):
        for fgbg in (None, "15;0", "0;15", "0;7", "12;8", "0;default;15", "garbage", ""):
            style._asked[:] = [None]  # the terminal did not say: COLORFGBG decides
            if fgbg is None:
                os.environ.pop("COLORFGBG", None)
            else:
                os.environ["COLORFGBG"] = fgbg
            detect.append([setting, fgbg, style.detect(setting)])
    data = {
        "codes": [[h, {name: render(h, "x", cs) for name, cs in SYSTEMS.items()}] for h in hexes],
        "color_system": [[env, Console(file=io.StringIO(), force_terminal=True, _environ=env).color_system]
                         for env in envs],
        "detect": detect,
        "palettes": {name: {**{k: p[k] for k in ("accent", "text", "dim", "rule", "shell")},
                            "spectrum": [p[f"s{i}"] for i in range(1, 9)]} for name, p in style.PALETTES.items()},
    }
    out = [f"{json.dumps(k)}: [\n" + ",\n".join(json.dumps(v, ensure_ascii=False) for v in items) + "\n]"
           if isinstance(items, list) else f"{json.dumps(k)}: {json.dumps(items, ensure_ascii=False)}"
           for k, items in data.items()]
    sys.stdout.write("{\n" + ",\n".join(out) + "\n}\n")


if __name__ == "__main__":
    main()

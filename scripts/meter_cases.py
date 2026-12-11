#!/usr/bin/env python3
"""Record what the Python Freehand's meter.py computes, for the tests of src/meter.rs to compare with.

    $FREEHAND_PY/.venv/bin/python scripts/meter_cases.py > tests/data/meter.json

FREEHAND_PY is the Python checkout (default ../FreeHand). The meter is pure: nothing here reads or writes a Freehand
home, and nothing talks to a model.
"""
from __future__ import annotations

import json
import os
import random
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
PY_CHECKOUT = Path(os.environ.get("FREEHAND_PY") or ROOT.parent / "FreeHand").resolve()
sys.path.insert(0, str(PY_CHECKOUT / "src"))

from freehand import meter, style  # noqa: E402

P = style.PALETTES["dark"]
NOTE = "48.2K → ≈9.6K tokens (-80%)"


def runs(cells: list[meter.Cell]) -> list[list[str]]:
    """A row as runs of [text, style], neighbours with one style joined."""
    out: list[list[str]] = []
    for c in cells:
        if out and out[-1][1] == c.style():
            out[-1][0] += c.ch
        else:
            out.append([c.ch, c.style()])
    return out


def main() -> None:
    blends = [(a, b, t) for a, b in (("#9C9CA1", "#ffffff"), ("#55555C", "#A48BFF"), ("#000000", "#010305"))
              for t in (-0.5, 0.0, 0.25, 0.5, 0.9, 1.0, 2.0)]
    tints = [(P["dim"], P["accent"], t, lift) for t in (0.0, 0.35, 0.5, 0.675, 0.9, 1.0) for lift in (0.0, 0.1)]
    rnd = random.Random(44)
    slams = [(0.78, 0.16, NOTE, True), (0.05, 0.9, "", False), (1.0, 0.0, "x", True)]
    frames = [0, 3, 5, 9, 10, 40, 69, 70, 86, 95, 100, 110, 113, 114, 115, 116, 118, 121, 126, 133, 159, 160, 165,
              170, 175, 184]
    data = {
        "blend": [[a, b, t, meter.blend(a, b, t)] for a, b, t in blends],
        "tint": [[g, c, t, lift, meter.tint(g, c, t, lift)] for g, c, t, lift in tints],
        "shimmer": [[n, secs, meter.shimmer(n, secs, P, True)] for n in (1, 20, 36) for secs in (0.0, 0.7, 1.9, 7.3)],
        "random44": [rnd.random() for _ in range(100)],
        "random_seeds": [[k, random.Random(k).random()] for k in (0, 1, 44, 113, 114, 121, 2 ** 32 + 5)],
        "ramp": [[t, meter.ramp(meter.spectrum(P), t)] for t in (-1, 0, 1 / 35, 0.3, 0.5, 0.99, 1, 2)],
        "bar_width": [[c, k, meter.bar_width(c, k)] for c in (40, 71, 72, 89, 90, 99, 100, 139, 140, 300)
                      for k in meter.KINDS],
        "footer": [[lvl, n, k, runs(meter.footer(lvl, n, P, k))] for lvl in (0.0, 0.004, 0.005, 0.01, 0.27, 0.5, 0.999, 1.0)
                   for n in (12, 24) for k in meter.KINDS],
        "bar": [[pct, n, k, heat, head, trail, glint, afterglow, freed,
                 runs(meter.bar(pct, n, P, heat, head, trail, glint, afterglow, freed, k))]
                for pct, n, heat, head, trail, glint, afterglow, freed in
                ((40.0, 16, 0.5, 0.6, 5.0, 0.8, 1.0, 12.0), (78.0, 12, 0.12, 0.3, 0.0, 0.0, 1.0, 9.36),
                 (16.3, 12, 1.0, 1.0, 0.0, 1.0, 0.0, 9.36))
                for k in meter.KINDS],
        "slams": [],                                    # what each slam is: its sparks, its edge frame by frame
        "stages": [],                                   # [slam, frame, width, origin, kind, rows]
    }
    for i, (before, after, note, by_model) in enumerate(slams):
        s = meter.Slam(before, after, note, start=0.0, by_model=by_model)
        data["slams"].append({
            "before": before, "after": after, "note": note, "by_model": by_model,
            "sparks": [list(x) for x in s.sparks], "top_speed": s.top_speed,
            "edge": [[f, s.edge(f)] for f in range(-2, 100)],
            "line": runs(s.line(P)),
            "done": [[f, s.done(now=f / meter.FPS)] for f in (meter.TOTAL - 1, meter.TOTAL)],
        })
        shown = [(f, 80, (50, 12), "wide") for f in (frames if i == 0 else [5, 100, 113, 116, 121, 170])]
        shown += [(f, 100, (60, 24), "line") for f in (frames if i == 0 else [113, 116])]
        shown += [(f, 120, (70, 40), "block") for f in (5, 100, 113, 116, 170)]
        shown += [(f, 30, (20, 12), "wide") for f in (5, 116)]       # narrower than the stage wants
        for f, w, origin, k in shown:
            rows = meter.stage(s, w, P, origin, now=f / meter.FPS, kind=k)
            data["stages"].append([i, f, w, list(origin), k, [runs(r) for r in rows]])
    # an entry a line, so that a change shows where it is
    dump = lambda v: json.dumps(v, ensure_ascii=False, separators=(",", ":"))  # noqa: E731
    out = [f"{json.dumps(key)}:[\n" + ",\n".join(dump(v) for v in items) + "\n]" for key, items in data.items()]
    sys.stdout.write("{\n" + ",\n".join(out) + "\n}\n")


if __name__ == "__main__":
    main()

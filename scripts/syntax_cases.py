"""Record upstream terminal code colors from synthetic Markdown. No sessions or model calls.

    "$FREEHAND_PY/.venv/bin/python" scripts/syntax_cases.py > tests/data/syntax.json
"""
from __future__ import annotations

import io
import json
import os
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
UPSTREAM = Path(os.environ.get("FREEHAND_PY") or ROOT.parent / "FreeHand").resolve()
sys.path.insert(0, str(UPSTREAM / "src"))

from freehand import style, ui  # noqa: E402
from rich.console import Console  # noqa: E402

SAMPLES = {
    "python": "@example\nclass Test:\n    def double(self, n=2):\n        return n * 2 if n is not None else False",
    "py": "def join(name):\n    return 'hello ' + name  # greeting",
    "rust": 'fn main() {\n    let x = 42;\n    println!("{x}");\n}',
    "diff": "--- a/file\n+++ b/file\n@@ -1,1 +1,1 @@\n-old line\n+new line",
    "js": 'const msg = "hello"; // note\nfunction f(a) { return a ? true : null; }',
    "typescript": "let flag: boolean = true;",
    "json": '{"ok": false, "count": 7, "value": "yes"}',
    "go": "func test(n int) bool { return true }",
    "sql": "SELECT 'hi' FROM tests WHERE id = 42;",
    "html": '<div title="tip">Hello</div>',
    "bash": '#!/bin/bash\necho "hello $name" # output',
    "cpp": "class Foo {};\nint main() { return 0; }",
    "toml": 'title = "sample"',
    "yaml": 'id: 42\ncolor: "green"\nactive: true\nmessage: text',
    "text": "def example(n): return True",
    "unknown-example": "def example(n): return True",
}


def sample(language, code):
    palette = style.PALETTES["dark"]
    names = {v.lower(): k for k, v in palette.items()}
    names.update({palette[k].lower(): "syntax." + k for k in ("str", "num", "del", "add")})
    console = Console(file=io.StringIO(), width=150, theme=style.rich_theme(palette), color_system="truecolor")
    source = f"```{language}\n{code}\n```"
    document = ui.Md(source, style.syntax_theme(palette))
    runs = []
    for line in console.render_lines(document, pad=False):
        for text, attr, _ in line:
            # Compare the visible characters. A color transition inside a space has no visible effect.
            text = "".join(text.split())
            if not text:
                continue
            color = names[attr.color.name] if attr and attr.color else ""
            role = (("italic " if attr and attr.italic else "") + color).strip()
            if runs and runs[-1][1] == role:
                runs[-1][0] += text
            else:
                runs.append([text, role])
    return dict(language=language, source=source, runs=runs)


if __name__ == "__main__":
    print(json.dumps([sample(lang, code) for lang, code in SAMPLES.items()], indent=1, ensure_ascii=False))

"""Regenerate the inline GitHub charts from the paired observations. No external packages."""
import csv
import statistics
from pathlib import Path
from xml.etree import ElementTree as ET

ROOT = Path(__file__).resolve().parent
CASES = {'version': 'Print version', 'new': 'New session', 'resume_bash': 'Resume + Bash', 'export': 'Markdown export'}
CLIS = ('FreehandR', 'FreeHand')


def medians():
    with (ROOT / 'samples.csv').open() as f:
        rows = list(csv.DictReader(f))
    values = {}
    for case in CASES:
        for cli in CLIS:
            group = [r for r in rows if r['case'] == case and r['cli'] == cli]
            if sorted(int(r['pair']) for r in group) != list(range(1, 31)):
                raise ValueError(f'Expected 30 pairs for {case}: {cli}')
            values[case, cli] = (statistics.median(float(r['ms']) for r in group),
                                 statistics.median(int(r['peak_kib']) for r in group) / 1024)
    return values


def render(values, dark, compact):
    w, h = (460, 670) if compact else (960, 510)
    bg, ink, subtle, rule = ('#15151a', '#faf8f5', '#bbb9c5', '#35353f') if dark else (
        '#fffdfb', '#201e23', '#625f6b', '#e2dfe1')
    orange, slate = ('#ff9c60', '#9baac6') if dark else ('#b53d16', '#526784')
    mark = ET.parse(ROOT.parent / 'assets/logo-on-dark.svg').find('{*}path').get('d')
    lines = [f'<svg xmlns="http://www.w3.org/2000/svg" width="{w}" height="{h}" viewBox="0 0 {w} {h}"',
             f'  role="img" font-family="-apple-system,BlinkMacSystemFont,Segoe UI,Arial,sans-serif" fill="{ink}">',
             '<title>Median CLI time and peak resident memory, FreehandR vs Microsoft FreeHand</title>',
             '<defs>',
             '<linearGradient id="copper"><stop stop-color="#f15c39"/><stop offset="1" stop-color="#ff9f46"/></linearGradient>',
             '<radialGradient id="glow" cx="0" cy="0" r="1"><stop stop-color="#ff7831" stop-opacity=".13"/>',
             '<stop offset="1" stop-color="#ff7831" stop-opacity="0"/></radialGradient>',
             '</defs>',
             f'<rect x="1" y="1" width="{w-2}" height="{h-2}" rx="20" fill="{bg}" stroke="{rule}"/>',
             f'<rect x="2" y="2" width="{w//2}" height="180" rx="20" fill="url(#glow)"/>',
             f'<path transform="translate({22 if compact else 32} 29) scale(.21)" fill="url(#copper)" d="{mark}"/>']

    def text(x, y, label, size=18, color=ink, weight=500, anchor='start'):
        lines.append(f'<text x="{x}" y="{y}" fill="{color}" font-size="{size}" font-weight="{weight}" '
                     f'text-anchor="{anchor}" style="font-variant-numeric:tabular-nums">{label}</text>')

    def bar(x, y, width, fill):
        lines.append(f'<rect x="{x}" y="{y}" width="{width:.3f}" height="13" rx="3" fill="{fill}"/>')

    pad = 22 if compact else 32
    text(pad + 51, 49, 'CLI performance', 26 if compact else 28, weight=700)
    text(pad + 51, 78, '30 runs per CLI · Lower is better', 17, subtle)
    for i, label in enumerate(('FreehandR · Rust', 'FreeHand · Python')):
        x = (pad if compact else 520) + i * 209
        y = 111 if compact else 51
        bar(x, y, 20, ('url(#copper)', slate)[i])
        text(x + 29, y + 13, label, 17, weight=600)

    top = 148 if compact else 106
    cols = (pad, 244) if compact else (230, 598)
    span = 118 if compact else 241
    row_h = 112 if compact else 82
    if not compact:
        text(pad, top + 40, 'Command', 17, subtle, 600)
    for x, label in zip(cols, ('Time (ms)', 'Peak RSS (MiB)')):
        text(x, top + 40, label, 17, subtle, 600)
    for i in range(5):
        y = top if not i else top + 55 + (i - 1) * row_h
        lines.append(f'<path d="M{pad} {y}H{w-pad}" stroke="{rule}"/>')
    for i, (case, label) in enumerate(CASES.items()):
        y = top + 55 + i * row_h
        text(pad, y + (28 if compact else 47), label, 19, weight=600)
        for j, cli in enumerate(CLIS):
            cy = y + (44 if compact else 21) + j * 27
            for col, (x, limit) in enumerate(zip(cols, (600, 50))):
                value = values[case, cli][col]
                if not 0 < value <= limit:
                    raise ValueError('Adjust the shared scale for the entire column')
                bar(x, cy, span, rule)
                bar(x, cy, span * value / limit, ('url(#copper)', slate)[j])
                text(x + span + (74 if compact else 86), cy + 13, f'{value:.2f}', 18,
                     orange if j == 0 else ink, 600, 'end')
    return '\n'.join([*lines, '</svg>', ''])


if __name__ == '__main__':
    data = medians()
    for theme in ('dark', 'light'):
        for size in ('mobile', 'desktop'):
            svg = render(data, theme == 'dark', size == 'mobile')
            (ROOT / f'{size}-{theme}.svg').write_text(svg)

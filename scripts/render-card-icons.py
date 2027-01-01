#!/usr/bin/env python3
"""Draw the white marks on the Rune cards and render them to PNG.

Needs Google Chrome, which renders the SVG.

    python3 scripts/render-card-icons.py
"""

import math
import pathlib
import shutil
import subprocess
import tempfile

OUT = pathlib.Path(__file__).resolve().parents[1] / "src" / "rune_ui" / "marks"
SIZE = 320


def circle(cx, cy, r):
    return f"M{cx - r} {cy}a{r} {r} 0 1 0 {2 * r} 0a{r} {r} 0 1 0 {-2 * r} 0Z"


def scallop(cx, cy, r, bumps=10):
    points = []
    for index in range(bumps * 2 + 1):
        angle = math.pi * index / bumps - math.pi / 2
        reach = r * (1.0 if index % 2 == 0 else 0.86)
        points.append((cx + reach * math.cos(angle), cy + reach * math.sin(angle)))
    d = f"M{points[1][0]:.1f} {points[1][1]:.1f}"
    for index in range(1, bumps * 2, 2):
        control = points[(index + 1) % (bumps * 2)]
        end = points[(index + 2) % (bumps * 2)]
        outer = (cx + (control[0] - cx) * 1.14, cy + (control[1] - cy) * 1.14)
        d += f"Q{outer[0]:.1f} {outer[1]:.1f} {end[0]:.1f} {end[1]:.1f}"
    return d + "Z"


def box(x, y, w, h, r):
    return (
        f"M{x + r} {y}H{x + w - r}A{r} {r} 0 0 1 {x + w} {y + r}V{y + h - r}"
        f"A{r} {r} 0 0 1 {x + w - r} {y + h}H{x + r}A{r} {r} 0 0 1 {x} {y + h - r}"
        f"V{y + r}A{r} {r} 0 0 1 {x + r} {y}Z"
    )


CLOUD = (
    "M74 180C46 180 28 161 28 137C28 116 43 100 63 96C67 66 93 46 124 46"
    "C154 46 178 64 185 92C209 94 228 112 228 136C228 161 208 180 182 180Z"
)


def cut(shape, holes):
    """A white shape with `holes` cut out of it."""

    def draw(defs, body):
        defs.append(
            '<mask id="cut" maskUnits="userSpaceOnUse" x="0" y="0" width="256" height="256">'
            f'<rect width="256" height="256" fill="#fff"/>{holes}</mask>'
        )
        body.append(f'<g mask="url(#cut)">{shape}</g>')

    return draw


def white(d):
    return f'<path d="{d}" fill="#fff" stroke="#fff" stroke-width="8" stroke-linejoin="round"/>'


def line(d, width, color="#fff"):
    return (
        f'<path d="{d}" fill="none" stroke="{color}" stroke-width="{width}" '
        'stroke-linecap="round" stroke-linejoin="round"/>'
    )


LINKS = line("M112 144C98 130 98 108 112 94L140 66C154 52 176 52 190 66C204 80 204 102 190 116L176 130", 24) + line(
    "M144 112C158 126 158 148 144 162L116 190C102 204 80 204 66 190C52 176 52 154 66 140L80 126", 24
)

# The app's own arch, as `data/icons/apexshot.svg` draws it on its 128 grid.
APEXSHOT = (
    '<path d="M24 96C40 96 48 20 64 20C80 20 88 96 104 96" fill="none" stroke="#fff" '
    'stroke-width="14" stroke-linecap="round" '
    'transform="translate(128 128) scale(2.1) translate(-64 -58)"/>'
)

# The single white mark on each soft stage.
GLYPHS = {
    "apexshot": cut(APEXSHOT, ""),
    "storage": cut(white(CLOUD), line("M128 156V104M106 124l22 -22l22 22", 17, "#000")),
    "sign-in": cut(LINKS, ""),
    "device": cut(
        white(box(52, 52, 152, 112, 18)) + white(box(26, 178, 204, 18, 9)),
        line("M100 108l20 20l38 -38", 17, "#000"),
    ),
    "connected": cut(white(scallop(128, 128, 90)), line("M90 130l27 27l50 -50", 20, "#000")),
    "update": cut(
        line("M128 52v104M86 118l42 42l42 -42", 26) + line("M54 178v12q0 16 16 16h116q16 0 16 -16v-12", 22),
        "",
    ),
    "trash": cut(
        white(box(100, 42, 56, 26, 8)) + white(box(46, 64, 164, 24, 10))
        + white("M66 102H190L180 206Q178 216 168 216H88Q78 216 76 206Z"),
        line("M108 126v60M148 126v60", 14, "#000"),
    ),
    "search": cut(
        '<circle cx="112" cy="112" r="62" fill="none" stroke="#fff" stroke-width="28"/>'
        + line("M160 160l48 48", 32),
        "",
    ),
    "upscale": cut(
        line("M144 56h56v56M200 56l-60 60", 26) + line("M112 200H56v-56M56 200l60 -60", 26),
        "",
    ),
    "export": cut(
        line("M128 158V54M86 92l42 -42l42 42", 26) + line("M54 162v28q0 16 16 16h116q16 0 16 -16v-28", 22),
        "",
    ),
    "failed": cut(
        white("M128 46L218 196H38Z"),
        line("M128 106v40", 19, "#000") + '<circle cx="128" cy="173" r="11" fill="#000"/>',
    ),
    "ai-names": cut(
        white("M74 36H144L198 90V190Q198 208 180 208H74Q56 208 56 190V54Q56 36 74 36Z"),
        line("M84 114h62M84 142h84M84 170h46", 14, "#000"),
    ),
}


def svg(draw):
    defs, body = [], []
    draw(defs, body)
    return (
        f'<svg xmlns="http://www.w3.org/2000/svg" width="{SIZE}" height="{SIZE}" '
        f'viewBox="0 0 256 256"><defs>{"".join(defs)}</defs>{"".join(body)}</svg>'
    )


def main():
    chrome = shutil.which("google-chrome") or shutil.which("chromium-browser")
    if not chrome:
        raise SystemExit("Google Chrome or Chromium is needed to render the icons")
    OUT.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory() as work:
        for name, draw in GLYPHS.items():
            page = pathlib.Path(work) / f"{name}.svg"
            page.write_text(svg(draw))
            subprocess.run(
                [
                    chrome,
                    "--headless=new",
                    "--hide-scrollbars",
                    "--force-device-scale-factor=1",
                    "--default-background-color=00000000",
                    f"--user-data-dir={work}/profile",
                    f"--window-size={SIZE},{SIZE}",
                    f"--screenshot={OUT / name}.png",
                    page.as_uri(),
                ],
                check=True,
                capture_output=True,
                timeout=60,
            )
            print(name)


if __name__ == "__main__":
    main()

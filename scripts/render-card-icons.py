#!/usr/bin/env python3
"""Draw the glossy 3D icons of the Rune cards and render them to PNG.

Each icon is an SVG built from the same parts: a side face that gives it
depth, a lit front face with a rim and a sheen, and often a small badge in
front. Nothing casts a shadow. Needs Google Chrome for the SVG filters.

    python3 scripts/render-card-icons.py
"""

import math
import pathlib
import shutil
import subprocess
import tempfile

OUT = pathlib.Path(__file__).resolve().parents[1] / "src" / "rune_cards" / "icons"
SIZE = 320

# light, middle, deep, side
ORANGE = ("#FFD0A8", "#FF8A34", "#F4540A", "#C63F03")
GREEN = ("#C4F7D4", "#3DD675", "#12A44A", "#0C7C37")
RED = ("#FFC9C5", "#FF6259", "#E02B22", "#AE1C15")
STEEL = ("#FFFFFF", "#E4E7EE", "#C3C8D4", "#9AA0AF")


class Icon:
    def __init__(self):
        self.defs = []
        self.body = []
        self.count = 0

    def uid(self):
        self.count += 1
        return f"i{self.count}"

    def gradient(self, stops, x1=40, y1=30, x2=216, y2=226):
        name = self.uid()
        marks = "".join(
            f'<stop offset="{at}" stop-color="{color}" stop-opacity="{alpha}"/>'
            for at, color, alpha in stops
        )
        self.defs.append(
            f'<linearGradient id="{name}" gradientUnits="userSpaceOnUse" '
            f'x1="{x1}" y1="{y1}" x2="{x2}" y2="{y2}">{marks}</linearGradient>'
        )
        return f"url(#{name})"

    def blur(self, amount):
        name = self.uid()
        self.defs.append(
            f'<filter id="{name}" x="-80%" y="-80%" width="260%" height="260%">'
            f'<feGaussianBlur stdDeviation="{amount}"/></filter>'
        )
        return f"url(#{name})"

    def add(self, markup):
        self.body.append(markup)

    def solid(self, d, hue, depth=13, stroke=None, box=(40, 30, 216, 226), sheen=True):
        """A shape with depth. With `stroke`, `d` is a line that wide."""
        light, middle, deep, side = hue

        def paint(color, extra="", shift=(0.0, 0.0)):
            move = f'transform="translate({shift[0]} {shift[1]})"'
            if stroke:
                return (
                    f'<path d="{d}" fill="none" stroke="{color}" stroke-width="{stroke}" '
                    f'stroke-linecap="round" stroke-linejoin="round" {move} {extra}/>'
                )
            return (
                f'<path d="{d}" fill="{color}" stroke="{color}" stroke-width="6" '
                f'stroke-linejoin="round" {move} {extra}/>'
            )

        edge = self.gradient([(0, deep, 1), (1, side, 1)], *box)
        for step in range(depth, 0, -1):
            self.add(paint(edge, shift=(step * 0.42, step * 0.92)))
        face = self.gradient([(0, light, 1), (0.42, middle, 1), (1, deep, 1)], *box)
        self.add(paint(face))

        # Light caught along the upper left edge, and a sheen across the top.
        inside = self.uid()
        if stroke:
            self.defs.append(
                f'<mask id="{inside}" maskUnits="userSpaceOnUse" x="0" y="0" width="256" '
                f'height="256">{paint("#fff")}</mask>'
            )
        else:
            self.defs.append(
                f'<mask id="{inside}" maskUnits="userSpaceOnUse" x="0" y="0" width="256" '
                f'height="256">{paint("#fff")}</mask>'
            )
        x1, y1, x2, y2 = box
        rim = self.gradient([(0, "#fff", 0.75), (0.45, "#fff", 0.15), (1, "#fff", 0)], *box)
        soft = self.blur(1.6)
        if stroke:
            self.add(
                f'<g mask="url(#{inside})"><path d="{d}" fill="none" stroke="{rim}" '
                f'stroke-width="{stroke * 0.34}" stroke-linecap="round" '
                f'transform="translate({-stroke * 0.2} {-stroke * 0.26})" '
                f'filter="{soft}"/></g>'
            )
        else:
            self.add(
                f'<g mask="url(#{inside})"><path d="{d}" fill="none" stroke="{rim}" '
                f'stroke-width="12" stroke-linejoin="round" filter="{soft}"/></g>'
            )
        if sheen:
            gloss = self.gradient([(0, "#fff", 0.32), (1, "#fff", 0)], x1, y1, x1, (y1 + y2) / 2)
            cx, cy = (x1 + x2) / 2 - 16, y1 + (y2 - y1) * 0.08
            self.add(
                f'<g mask="url(#{inside})"><ellipse cx="{cx}" cy="{cy}" '
                f'rx="{(x2 - x1) * 0.6}" ry="{(y2 - y1) * 0.34}" fill="{gloss}"/></g>'
            )

    def mark(self, d, width, color="#fff"):
        """A line drawn on a face, standing a little proud of it."""
        line = (
            f'fill="none" stroke-width="{width}" stroke-linecap="round" '
            'stroke-linejoin="round"'
        )
        self.add(f'<path d="{d}" {line} stroke="{color}"/>')

    def fill(self, d, color="#fff", opacity=1.0):
        self.add(
            f'<path d="{d}" fill="{color}" stroke="{color}" stroke-width="3" '
            f'stroke-linejoin="round" opacity="{opacity}"/>'
        )

    def badge(self, hue, cx, cy, radius, glyph, width=11, scalloped=True):
        """A small disc in front, set off from what is behind it."""
        d = scallop(cx, cy, radius) if scalloped else circle(cx, cy, radius)
        self.add(
            f'<path d="{d}" fill="#fff" stroke="#fff" stroke-width="13" stroke-linejoin="round"/>'
        )
        box = (cx - radius, cy - radius, cx + radius, cy + radius)
        self.solid(d, hue, depth=6, box=box)
        self.mark(glyph, width)

    def svg(self):
        return (
            f'<svg xmlns="http://www.w3.org/2000/svg" width="{SIZE}" height="{SIZE}" '
            'viewBox="0 0 256 256">'
            f'<defs>{"".join(self.defs)}</defs>{"".join(self.body)}</svg>'
        )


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


ARCH = "M82 160C106 160 108 82 128 82S150 160 174 160"
CHECK = "M{0} {1}l{2} {2}l{3} -{3}"
CLOUD = (
    "M74 180C46 180 28 161 28 137C28 116 43 100 63 96C67 66 93 46 124 46"
    "C154 46 178 64 185 92C209 94 228 112 228 136C228 161 208 180 182 180Z"
)


def check(cx, cy, s):
    return f"M{cx - s} {cy}l{s * 0.68} {s * 0.68}l{s * 1.3} -{s * 1.3}"


def star(cx, cy, r):
    points = []
    for index in range(10):
        angle = math.pi * index / 5 - math.pi / 2
        reach = r if index % 2 == 0 else r * 0.46
        points.append(f"{cx + reach * math.cos(angle):.1f} {cy + reach * math.sin(angle):.1f}")
    return "M" + "L".join(points) + "Z"


def studio(i):
    i.solid(box(42, 108, 164, 94, 20), ORANGE, box=(42, 108, 206, 202))
    bar = "M40 76L196 48Q208 46 210 58L212 70Q214 82 202 84L46 112Q34 114 32 102L30 90Q28 78 40 76Z"
    i.solid(bar, ORANGE, box=(30, 46, 214, 114), sheen=False)
    for x in (62, 106, 150):
        y = 106 - (x - 32) * 0.18
        i.fill(f"M{x} {y - 33}l20 -3.6l-12 33l-20 3.6Z", opacity=0.95)
    i.fill("M106 135L106 176L144 155.5Z")
    i.badge(ORANGE, 196, 188, 34, "", width=1)
    i.fill(star(196, 189, 19))


def storage(i):
    i.solid(CLOUD, ORANGE, box=(28, 46, 228, 182))
    i.mark("M128 150V98M108 118l20 -20l20 20", 13)
    i.badge(RED, 194, 178, 36, "M194 160v20M194 195v1", width=12)


def sign_in(i):
    a = "M112 144C98 130 98 108 112 94L140 66C154 52 176 52 190 66C204 80 204 102 190 116L176 130"
    b = "M144 112C158 126 158 148 144 162L116 190C102 204 80 204 66 190C52 176 52 154 66 140L80 126"
    i.solid(a, ORANGE, stroke=30, box=(84, 40, 214, 150))
    i.solid(b, ORANGE, stroke=30, box=(42, 100, 172, 214))


def device(i):
    i.solid(box(52, 52, 152, 112, 18), ORANGE, box=(52, 52, 204, 164))
    i.fill(box(66, 66, 124, 84, 9), "#FFF7F0")
    for x, y, w in ((80, 84, 62), (80, 102, 94), (80, 120, 46)):
        i.mark(f"M{x} {y}h{w}", 9, "#FFC9A0")
    i.solid(box(26, 172, 204, 18, 9), ORANGE, depth=9, box=(26, 172, 230, 190), sheen=False)
    shield = "M190 126L226 140V166C226 190 211 207 190 214C169 207 154 190 154 166V140Z"
    i.add(
        f'<path d="{shield}" fill="#fff" stroke="#fff" stroke-width="15" stroke-linejoin="round"/>'
    )
    i.solid(shield, ORANGE, depth=6, box=(154, 126, 226, 214))
    i.mark(check(188, 170, 16), 11)


def connected(i):
    i.solid(scallop(128, 118, 82), GREEN, box=(46, 36, 210, 200))
    i.mark(check(122, 122, 32), 20)


def update(i):
    i.solid(box(52, 42, 152, 152, 40), ORANGE, depth=15, box=(52, 42, 204, 194))
    i.mark(ARCH, 16)
    i.badge(STEEL, 190, 184, 36, "", width=1)
    i.mark("M190 168v30M177 187l13 13l13 -13", 10, "#F4540A")


def failed(i):
    i.solid("M128 46L218 196H38Z", RED, depth=15, box=(38, 46, 218, 196))
    i.mark("M128 104v42", 18)
    i.fill(circle(128, 173, 9))


def ai_names(i):
    sheet = (
        "M74 36H144L198 90V190Q198 208 180 208H74Q56 208 56 190V54Q56 36 74 36Z"
    )
    i.solid(sheet, ORANGE, box=(56, 36, 198, 208))
    i.fill("M146 40V76Q146 88 158 88H194Z", "#FFE3CC")
    for x, y, w in ((82, 108, 62), (82, 134, 88), (82, 160, 48)):
        i.mark(f"M{x} {y}h{w}", 12)
    pencil = "M172 214l6 -28l46 -46a10 10 0 0 1 14 0l8 8a10 10 0 0 1 0 14l-46 46Z"
    i.add(
        f'<path d="{pencil}" fill="#fff" stroke="#fff" stroke-width="15" stroke-linejoin="round"/>'
    )
    i.solid(pencil, STEEL, depth=6, box=(172, 138, 248, 214))
    i.mark("M186 190l12 12", 7, "#F4540A")


def starburst(cx, cy, outer, inner, points=12):
    path = []
    for index in range(points * 2):
        angle = math.pi * index / points - math.pi / 2
        reach = outer if index % 2 == 0 else inner
        path.append(f"{cx + reach * math.cos(angle):.1f} {cy + reach * math.sin(angle):.1f}")
    return "M" + "L".join(path) + "Z"


def cut(shape, holes):
    """A white shape with `holes` cut out of it."""

    def draw(i):
        i.defs.append(
            '<mask id="cut" maskUnits="userSpaceOnUse" x="0" y="0" width="256" height="256">'
            f'<rect width="256" height="256" fill="#fff"/>{holes}</mask>'
        )
        i.add(f'<g mask="url(#cut)">{shape}</g>')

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

# The single white mark on each soft stage.
GLYPHS = {
    "studio": cut(white(starburst(128, 128, 100, 40)), ""),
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
    "failed": cut(
        white("M128 46L218 196H38Z"),
        line("M128 106v40", 19, "#000") + '<circle cx="128" cy="173" r="11" fill="#000"/>',
    ),
    "ai-names": cut(
        white("M74 36H144L198 90V190Q198 208 180 208H74Q56 208 56 190V54Q56 36 74 36Z"),
        line("M84 114h62M84 142h84M84 170h46", 14, "#000"),
    ),
}


def key(word, hue):
    """A keycap seen at an angle, with a word on it."""

    def draw(i):
        light, middle, deep, side = hue
        at = "translate(128 112) rotate(-21) skewX(7) scale(1 0.9)"
        cap = '<rect x="-96" y="-76" width="192" height="152" rx="36"'
        edge = i.gradient([(0, deep, 1), (1, side, 1)], -96, -76, 96, 76)
        for step in range(30, 0, -1):
            i.add(f'<g transform="translate(0 {step}) {at}">{cap} fill="{edge}"/></g>')
        face = i.gradient([(0, middle, 1), (1, deep, 1)], -96, -76, 96, 76)
        dish = i.gradient([(0, deep, 0.45), (1, light, 0.45)], -80, -62, 80, 62)
        size = min(68, 248 / max(len(word), 1) + 6)
        i.add(
            f'<g transform="{at}">{cap} fill="{face}"/>'
            f'{cap} fill="none" stroke="#fff" stroke-opacity="0.45" stroke-width="2.5"/>'
            f'<rect x="-80" y="-62" width="160" height="122" rx="28" fill="{dish}"/>'
            f'<text x="0" y="2" fill="#fff" font-family="Inter, Arial, sans-serif" '
            f'font-weight="800" font-size="{size:.0f}" text-anchor="middle" '
            f'dominant-baseline="central">{word}</text></g>'
        )

    return draw


KEYS = {
    "studio": key("studio", ORANGE),
    "storage": key("full", RED),
    "sign-in": key("link", ORANGE),
    "device": key("code", ORANGE),
    "connected": key("done", GREEN),
    "update": key("new", ORANGE),
    "failed": key("retry", RED),
    "ai-names": key("names", ORANGE),
}


ICONS = {
    "studio": studio,
    "storage": storage,
    "sign-in": sign_in,
    "device": device,
    "connected": connected,
    "update": update,
    "failed": failed,
    "ai-names": ai_names,
}


ICONS.update({f"glyph-{name}": draw for name, draw in GLYPHS.items()})
ICONS.update({f"key-{name}": draw for name, draw in KEYS.items()})


def main():
    chrome = shutil.which("google-chrome") or shutil.which("chromium-browser")
    if not chrome:
        raise SystemExit("Google Chrome or Chromium is needed to render the icons")
    OUT.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory() as work:
        for name, draw in ICONS.items():
            icon = Icon()
            draw(icon)
            page = pathlib.Path(work) / f"{name}.svg"
            page.write_text(icon.svg())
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

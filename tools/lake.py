"""Compose the sidebar scene: dusk on top, sunrise below, 384x160 units each.

The sun is drawn by src/win/paint/lake.rs so that it can move. lake-sky is the mask
of what it may shine through: white is open sky, black is ridges, pines and birds.

Writes assets/lake.svg and assets/lake-sky.svg. Rasterize them at 2x to a 24-bit
768x640 assets/lake.bmp and an 8-bit 768x320 assets/lake-sky.bmp, e.g.
    chrome --headless --hide-scrollbars --window-size=768,640 --screenshot=lake.png lake.svg
    magick lake.png -type TrueColor BMP3:lake.bmp
    chrome --headless --hide-scrollbars --window-size=768,320 --screenshot=sky.png lake-sky.svg
    magick sky.png -colorspace Gray -depth 8 -type Palette -compress none BMP3:lake-sky.bmp
"""
from pathlib import Path

PANEL = "#0d2228"
PINE = "M0 0l-2 9 1 -1 -3 7 1.8 -1 -3.2 6 2.8 -1 -4.4 7 3 -1 -4 7 4.2 -1.3 -5.4 7.5 5.2 -1.7 -6 7 4 -1 -5 7 10 -3v5h2v-5l9 3 -5 -7 3 1 -5 -7 5 1 -6 -8 4 2 -4 -7 2.5 1 -4.5 -7 2.5 1 -3 -6 2 1 -3.5 -7 1 1Z"
RIDGES = [
    "M87 97L217 80 239 74 263 79 276 75 282 77 302 72 317 77 345 85 357 83 389 72 443 67 480 45V110H87Z",
    "M146 90l56 -13 13 3 17 3 19 -1 15 3 14 -2 25 6 12 -1 14 3 24 -2 36 -13 24 -11 18 2 30 -12 17 -3v53H146Z",
    "M0 63L147 73 196 82 220 81 250 89 266 90 303 101 352 97 392 86 418 77 427 78 440 73 453 65 468 62 480 56V110H0Z",
    "M330 104l27 -5 25 -4 20 -7 20 -3 48 -21 10 1v48H330Z",
]
GLINTS = "M303 104h81l-21 1 -21 1 28 1 -11 1 -32 1 26 1 -37 1 9 -2 -22 -1 34 -2zm26 10 39 -2 7 1 -26 2 13 2 -34 1 7 -2 -17 -1zm-13 7 24 -1 15 1 -22 1 31 2 -14 1 -23 -2zm9 9 27 -1 -16 2 -16 1zm12 8 28 -1 -6 2 -42 1z"
BIRDS = "M246 47q5 -2 9 2 1 -5 8 -7M271 30q4 0 6 3 2 -4 6 -4M219 57q4 -1 6 1 1 -3 5 -4"

DUSK = dict(
    sky=["#0d2228", "#17383f", "#3a5c5c"],
    ridges=["#375656", "#2c4c4e", "#234246", "#1b383d"], water=["#3d5f5e", "#1d3d42"],
    glint=("#e0a878", 0.35), far="#17343a", near="#10292f", bird="#12363c", birds=0,
)
SUNRISE = dict(
    sky=["#123a42", "#4b8f8b", "#f7cf98"],
    ridges=["#e3b08f", "#b9a288", "#6f9a90", "#3f7f79"], water=["#ffdca0", "#3f8a87"],
    glint=("#fff0bf", 0.95), far="#1f5f61", near="#0f3f44", bird="#12363c", birds=1,
)
SKY = dict(
    sky=["#fff", "#fff"], ridges=["#000"] * 4, water=["#000", "#000"],
    glint=("#000", 1), far="#000", near="#000", bird="#000", birds=1,
)


def gradient(name, colors):
    stops = "".join(
        f'<stop offset="{i / (len(colors) - 1):.2f}" stop-color="{c}"/>' for i, c in enumerate(colors)
    )
    return f'<linearGradient id="{name}" x2="0" y2="1">{stops}</linearGradient>'


def pines(places):
    return "".join(f'<use href="#pine" transform="translate({x} {y}) scale({s})"/>' for x, y, s in places)


def scene(name, p, top):
    glint, opacity = p["glint"]
    ridges = "".join(f'<path fill="{c}" d="{d}"/>' for c, d in zip(p["ridges"], RIDGES))
    far = [(248 + i * 9, 92 - (i % 3) * 3 - i, 0.3 + (i % 2) * 0.08) for i in range(15)]
    near = [(374, 40, 1.75), (353, 66, 1.35), (333, 88, 0.95), (317, 104, 0.65), (304, 112, 0.45)]
    left = [(-2, 74, 1.1), (13, 86, 0.9), (27, 80, 1.0), (43, 94, 0.7), (56, 100, 0.55), (67, 105, 0.42)]
    return f"""<svg y="{top}" width="384" height="160" viewBox="0 0 384 160">
<defs>{gradient(name + "-sky", p["sky"])}{gradient(name + "-water", p["water"])}</defs>
<path fill="url(#{name}-sky)" d="M0 0H384V104H0Z"/>
<g transform="translate(-96 0)">{ridges}</g>
<path fill="url(#{name}-water)" d="M0 103H384V160H0Z"/>
<path fill="{glint}" opacity="{opacity}" transform="translate(-130 0)" d="{GLINTS}"/>
<g fill="{p['far']}">{pines(far)}<path d="M384 96L330 103 246 106 384 112Z"/></g>
<g fill="{p['near']}">{pines(left)}<path d="M0 118L60 124 112 130 0 142Z"/>{pines(near)}<path d="M384 112L340 124 290 134 384 146Z"/></g>
<path fill="none" stroke="{p['bird']}" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round" opacity="{p['birds']}" transform="translate(-86 24)" d="{BIRDS}"/>
<path fill="url(#fade)" d="M0 96H384V160H0Z"/>
</svg>"""


def document(height, panel, scenes):
    return f"""<svg xmlns="http://www.w3.org/2000/svg" width="768" height="{height * 2}" viewBox="0 0 384 {height}">
<defs><path id="pine" d="{PINE}"/>
<linearGradient id="fade" x2="0" y2="1"><stop stop-color="{panel}" stop-opacity="0"/><stop offset=".45" stop-color="{panel}" stop-opacity=".82"/><stop offset=".8" stop-color="{panel}"/></linearGradient></defs>
{scenes}
</svg>
"""


assets = Path(__file__).resolve().parents[1] / "assets"
for file, svg in {
    "lake.svg": document(320, PANEL, scene("dusk", DUSK, 0) + "\n" + scene("sunrise", SUNRISE, 160)),
    "lake-sky.svg": document(160, "#000", scene("sky", SKY, 0)),
}.items():
    (assets / file).write_text(svg, encoding="utf8", newline="\n")

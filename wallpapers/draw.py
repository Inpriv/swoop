#!/usr/bin/env python3
"""Draws the Swoop wallpapers: draw.py [WIDTH HEIGHT]   (default 3840 2160)

A sky, a low sun and five ridges. The other themes are the same scene with its
brightness mapped onto four colours, dark to light. Add your own four below.
Needs NumPy and Pillow.
"""
import sys
import numpy as np
from PIL import Image, ImageDraw, ImageFilter

THEMES = {
    "swoop": None,  # the scene as painted
    "catppuccin": "#1d1d2e #46486f #b496d2 #ead2b7",
    "gruvbox": "#282929 #514945 #987846 #e6c786",
    "nord": "#2b3443 #435771 #81a1c1 #cddce9",
    "rose-pine": "#271d34 #573c65 #d68296 #f6c4ba",
}
STOPS = [30, 90, 166, 220]  # the brightness each of the four stands for

SKY = [(0, "#18253a"), (.35, "#3e5e7a"), (.6, "#96aab4"), (.78, "#e8cdaa"), (1, "#f4be8c")]
RIDGES = [  # height and swing in 2160ths, colour
    (1330, 90, "#8696a0"), (1480, 150, "#627888"), (1660, 170, "#42586a"), (1850, 150, "#2a3a4a"), (2010, 90, "#1b2632"),
]


def rgb(c):
    return [int(c[i:i + 2], 16) for i in (1, 3, 5)]


def ramp(v, at, colours):
    return np.stack([np.interp(v, at, [rgb(c)[k] for c in colours]) for k in range(3)], -1)


def scene(w, h):
    y, x = np.mgrid[0:h, 0:w].astype("f4")
    y, x, rng = y / h, x / w, np.random.default_rng(11)
    im = ramp(y * .8 + x * .2, *zip(*SKY))
    sun = np.hypot((x - .755) * w / h, y - .574) / .287
    im += np.exp(-sun ** 2)[..., None] * np.array([60, 42, 12])
    img = Image.fromarray(im.clip(0, 255).astype("u1"))
    pen, xs = ImageDraw.Draw(img), np.linspace(0, 1, 481)
    for base, swing, colour in RIDGES:
        phase = rng.uniform(0, 6.28, 7)
        ys = base + sum(swing / (i + 1) ** 1.15 * np.sin(xs * 6.28 * 1.1 * (i + 1) ** 1.25 + phase[i]) for i in range(7))
        pen.polygon([(0, h), *zip((xs * w).tolist(), (ys * h / 2160).tolist()), (w, h)], fill=colour)
    return np.asarray(img.filter(ImageFilter.GaussianBlur(h / 1350))).astype("f4")


if __name__ == "__main__":
    w, h = map(int, sys.argv[1:3]) if len(sys.argv) > 2 else (3840, 2160)
    base = scene(w, h)
    grain = np.random.default_rng(5).normal(0, 1.6, (h, w, 1))  # keeps the sky from banding
    for name, colours in THEMES.items():
        im = ramp(base @ [.299, .587, .114], STOPS, colours.split()) if colours else base
        Image.fromarray((im + grain).clip(0, 255).astype("u1")).save(f"{name}.jpg", quality=94, subsampling=0, optimize=True)
        print(f"{name}.jpg")

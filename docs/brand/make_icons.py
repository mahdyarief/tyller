#!/usr/bin/env python3
"""Makes every shipped Tyller picture from docs/brand/tyller.svg.

Run from the repo root: python3 docs/brand/make_icons.py [evidence-dir]
Needs node_modules/.bin/tauri (its `icon` command draws the SVG) and Pillow.
"""
import json, shutil, subprocess, sys, tempfile
from pathlib import Path
from PIL import Image

ROOT = Path(__file__).resolve().parents[2]
MASTER = (ROOT / "docs/brand/tyller.svg").read_text()
TILE, INK = "#1e1e1e", "#e2e2e2"  # --background and --foreground of the dark theme
TAURI = str(ROOT / "node_modules/.bin/tauri")


def swap(svg, *pairs):
    for old, new in zip(pairs[::2], pairs[1::2]):
        assert old in svg, old
        svg = svg.replace(old, new)
    return svg


VARIANTS = {
    "dark": MASTER,
    # --muted and --foreground of the light theme.
    "light": swap(MASTER, TILE, "#ededed", INK, "#111111"),
    # 32 px and below: heavier strokes and a stronger lower arm, or it turns to mud.
    "small": swap(MASTER, 'stroke-width="92"', 'stroke-width="116"', 'opacity=".4"', 'opacity=".6"', 'r="38"', 'r="30"'),
    # No corners and the mark inside the middle 80%: the system cuts its own shape (maskable, iOS).
    "square": swap(MASTER, 'rx="230"', 'rx="0"', '<g id="mark"', '<g id="mark" transform="translate(512 512) scale(.8) translate(-512 -512)"'),
    # The mark alone, for Android's adaptive icon over a plain background.
    "glyph": "\n".join(line for line in MASTER.splitlines() if 'id="tile"' not in line),
}
VARIANTS["small-light"] = swap(VARIANTS["small"], TILE, "#ededed", INK, "#111111")


def tauri_icon(source, out, *args):
    subprocess.run([TAURI, "icon", str(source), "-o", str(out), *args], check=True, stdout=subprocess.DEVNULL)


def main():
    with tempfile.TemporaryDirectory() as tmp:
        tmp = Path(tmp)
        for name, svg in VARIANTS.items():
            (tmp / f"{name}.svg").write_text(svg)

        def png(variant, size):
            out = tmp / variant
            if not (out / f"{size}x{size}.png").exists():
                tauri_icon(tmp / f"{variant}.svg", out, "--png", str(size))
            return out / f"{size}x{size}.png"

        # The desktop, Store, Android and iOS set.
        icons = ROOT / "src-tauri/icons"
        (tmp / "set.json").write_text(json.dumps({"default": "dark.svg", "bg_color": TILE, "android_fg": "glyph.svg"}))
        shutil.rmtree(icons)
        tauri_icon(tmp / "set.json", icons)
        for name, size in {"32x32.png": 32, "Square30x30Logo.png": 30}.items():
            shutil.copy(png("small", size), icons / name)
        layers = [Image.open(png("small" if s <= 32 else "dark", s)) for s in (256, 64, 48, 32, 24, 16)]
        layers[0].save(icons / "icon.ico", sizes=[l.size for l in layers], append_images=layers[1:])

        # The web app (/app and /monitor) and the logo the app draws.
        public = ROOT / "public"
        (public / "icons").mkdir(exist_ok=True)
        for path, variant, size in [
            ("logo.png", "dark", 256),
            ("icons/icon-192.png", "dark", 192),
            ("icons/icon-512.png", "dark", 512),
            ("icons/icon-512-maskable.png", "square", 512),
            ("icons/apple-touch-icon.png", "square", 180),
        ]:
            shutil.copy(png(variant, size), public / path)
        shutil.copy(png("dark", 1024), ROOT / "tyller-icon.png")

        if len(sys.argv) > 1:  # The review pictures: each size on a dark and on a light tile.
            evidence = Path(sys.argv[1])
            evidence.mkdir(parents=True, exist_ok=True)
            for size in (16, 32, 64, 128, 512):
                for tile in ("dark", "light"):
                    variant = {"dark": "small", "light": "small-light"}[tile] if size <= 32 else tile
                    shutil.copy(png(variant, size), evidence / f"tyller-{size}-{tile}.png")


main()

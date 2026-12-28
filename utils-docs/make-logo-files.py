"""Make the logo and icon files from docs/ModemMux-Logo.png. Run it after the logo changes:

    python utils-docs/make-logo-files.py

The logo's lettering and one square are white, so it is put on a dark tile. The icons leave the
lettering out, and the smallest the squares too. Needs Pillow.
"""
import os

from PIL import Image, ImageDraw

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
TILE = "#16191d"
logo = Image.open(os.path.join(ROOT, "docs", "ModemMux-Logo.png")).convert("RGBA")
logo.putalpha(logo.getchannel("A").point(lambda a: a if a > 24 else 0))  # specks in the background


def tile(box, side, size):
    """The part of the logo in `box`, in the middle of a tile `side` wide, made `size` pixels wide."""
    part = logo.crop(box)
    art = Image.new("RGBA", (side, side), TILE)
    art.alpha_composite(part, ((side - part.width) // 2, (side - part.height) // 2))
    big = art.resize((1024, 1024), Image.LANCZOS)
    mask = Image.new("L", big.size, 0)
    ImageDraw.Draw(mask).rounded_rectangle((0, 0, 1023, 1023), 150, fill=255)
    big.putalpha(mask)
    return big.resize((size, size), Image.LANCZOS)


def whole(size):
    return tile((262, 162, 762, 862), 800, size)


def icon(size):
    """The M and the squares; below 48 pixels only the M."""
    return tile((262, 162, 762, 666), 640, size) if size >= 48 else tile((262, 162, 762, 516), 540, size)


def save(image, *path, **how):
    image.save(os.path.join(ROOT, *path), **how)


save(whole(240), "docs", "images", "logo.png", optimize=True)
save(icon(512), "companion-app", "icons", "icon.png", optimize=True)
save(icon(112), "companion-app", "ui", "icon.png", optimize=True)
sizes = [256, 128, 64, 48, 32, 24, 16]
save(icon(256), "companion-app", "icons", "icon.ico", sizes=[(s, s) for s in sizes], append_images=[icon(s) for s in sizes[1:]])
save(icon(48), "src", "ui", "favicon.ico", sizes=[(s, s) for s in (48, 32, 16)], append_images=[icon(s) for s in (32, 16)])

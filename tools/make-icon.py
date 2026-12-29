"""Draws the app icon and the GitHub social preview into assets/. Needs Pillow.

    python tools/make-icon.py
"""

import math
from pathlib import Path

from PIL import Image, ImageChops, ImageDraw, ImageFilter, ImageFont

S = 1024
ASSETS = Path(__file__).resolve().parent.parent / "assets"

BG_TOP, BG_BOTTOM = (38, 34, 48), (16, 15, 22)
SUN_TOP, SUN_BOTTOM = (255, 224, 142), (232, 116, 44)
RAY = (255, 196, 104)
RAIL, FILLED, KNOB = (82, 74, 96), (226, 98, 40), (255, 244, 226)


def gradient(top, bottom, y0=0, y1=S):
    column = Image.new("RGBA", (1, S))
    for y in range(S):
        t = min(max((y - y0) / (y1 - y0), 0), 1)
        column.putpixel((0, y), (*(round(a + (b - a) * t) for a, b in zip(top, bottom)), 255))
    return column.resize((S, S))


def paint(image, mask, fill):
    if not isinstance(fill, Image.Image):
        fill = Image.new("RGBA", (S, S), (*fill, 255))
    image.alpha_composite(Image.composite(fill, Image.new("RGBA", (S, S)), mask))


def mask():
    m = Image.new("L", (S, S), 0)
    return m, ImageDraw.Draw(m)


def circle(draw, x, y, r, fill=255):
    draw.ellipse((x - r, y - r, x + r, y + r), fill=fill)


def capsule(draw, a, b, width):
    r = width / 2
    dx, dy = b[0] - a[0], b[1] - a[1]
    length = math.hypot(dx, dy)
    nx, ny = -dy / length * r, dx / length * r
    draw.polygon(
        [(a[0] + nx, a[1] + ny), (b[0] + nx, b[1] + ny), (b[0] - nx, b[1] - ny), (a[0] - nx, a[1] - ny)],
        fill=255,
    )
    circle(draw, *a, r)
    circle(draw, *b, r)


def icon(small=False):
    """A sun rising over a slider. `small` thickens the strokes for 16-24 px."""
    image = Image.new("RGBA", (S, S))
    tile, draw = mask()
    draw.rounded_rectangle((32, 32, S - 32, S - 32), 230, fill=255)
    paint(image, tile, gradient(BG_TOP, BG_BOTTOM))

    centre, horizon = S / 2, 540
    glow, draw = mask()
    circle(draw, centre, horizon, 300, 120)
    glow = ImageChops.multiply(glow.filter(ImageFilter.GaussianBlur(130)), tile)
    paint(image, glow, (240, 120, 40))

    radius = 270 if small else 230
    sun, draw = mask()
    draw.pieslice((centre - radius, horizon - radius, centre + radius, horizon + radius), 180, 360, fill=255)
    paint(image, sun, gradient(SUN_TOP, SUN_BOTTOM, horizon - radius, horizon))

    rays, draw = mask()
    angles = (222, 270, 318) if small else (202.5, 236.25, 270, 303.75, 337.5)
    inner, outer, width = (350, 390, 96) if small else (300, 372, 52)
    for angle in angles:
        a = math.radians(angle)
        x, y = math.cos(a), math.sin(a)
        capsule(draw, (centre + x * inner, horizon + y * inner), (centre + x * outer, horizon + y * outer), width)
    paint(image, rays, RAY)

    track, thick, knob = (760, 120, 118) if small else (722, 64, 80)
    left, right, value = 190, 834, 628
    for end, colour in ((right, RAIL), (value, FILLED)):
        line, draw = mask()
        capsule(draw, (left, track), (end, track), thick)
        paint(image, line, colour)
    dot, draw = mask()
    circle(draw, value, track, knob)
    paint(image, dot, KNOB)
    return image


def social_preview(large):
    """GitHub's 1280x640 repository card."""
    card = gradient(BG_TOP, BG_BOTTOM).resize((1280, 640))
    card.alpha_composite(large.resize((360, 360), Image.LANCZOS), (130, 140))
    draw = ImageDraw.Draw(card)
    font = lambda name, size: ImageFont.truetype(f"C:/Windows/Fonts/{name}", size)
    draw.text((560, 225), "rustyslide", font=font("segoeuib.ttf", 108), fill=KNOB)
    draw.text((566, 365), "Tray brightness slider for", font=font("segoeui.ttf", 40), fill=(190, 184, 200))
    draw.text((566, 418), "SDR and HDR monitors", font=font("segoeui.ttf", 40), fill=(190, 184, 200))
    return card.convert("RGB")


def main():
    ASSETS.mkdir(exist_ok=True)
    large, small = icon(), icon(small=True)
    sizes = (16, 20, 24, 32, 40, 48, 64, 256)
    frames = [(small if n <= 24 else large).resize((n, n), Image.LANCZOS) for n in sizes]
    # Pillow drops sizes above the base image, so the largest frame has to be the base.
    frames[-1].save(
        ASSETS / "rustyslide.ico", sizes=[(n, n) for n in sizes], append_images=frames[:-1]
    )
    large.resize((512, 512), Image.LANCZOS).save(ASSETS / "icon.png", optimize=True)
    social_preview(large).save(ASSETS / "social-preview.png", optimize=True)


if __name__ == "__main__":
    main()

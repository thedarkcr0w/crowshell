"""Draws the apps' icons into assets/icons/*.ico (needs Pillow). Run from the repository root.

Each is a glossy rounded tile with a white sign, drawn at eight times the size and scaled
down; at 24 pixels and less the sign is larger and plainer.
"""
import math
import os

from PIL import Image, ImageChops, ImageDraw, ImageFilter

SIZES = [16, 20, 24, 32, 40, 48, 64, 128, 256]
N = 1024  # the drawing's size
WHITE = (255, 255, 255, 255)


def vertical(top, bottom):
    g = Image.new("RGBA", (1, N))
    for y in range(N):
        t = y / (N - 1)
        g.putpixel((0, y), tuple(round(a + (b - a) * t) for a, b in zip(top, bottom)) + (255,))
    return g.resize((N, N))


def tile(top, bottom):
    mask = Image.new("L", (N, N), 0)
    ImageDraw.Draw(mask).rounded_rectangle((40, 40, N - 40, N - 40), 220, fill=255)
    img = Image.new("RGBA", (N, N), (0, 0, 0, 0))
    img.paste(vertical(top, bottom), (0, 0), mask)
    # The light on its upper half.
    shine = Image.new("L", (N, N), 0)
    d = ImageDraw.Draw(shine)
    d.ellipse((-N * 0.35, -N * 0.75, N * 1.35, N * 0.47), fill=44)
    shine = ImageChops.multiply(shine, mask)
    img.alpha_composite(Image.merge("RGBA", [Image.new("L", (N, N), 255)] * 3 + [shine]))
    edge = Image.new("RGBA", (N, N), (0, 0, 0, 0))
    ImageDraw.Draw(edge).rounded_rectangle(
        (46, 46, N - 46, N - 46), 214, outline=(255, 255, 255, 70), width=12
    )
    img.alpha_composite(edge)
    return img


def sign(paint):
    layer = Image.new("RGBA", (N, N), (0, 0, 0, 0))
    paint(ImageDraw.Draw(layer))
    return layer


def put(base, layer, scale):
    if scale != 1:
        n = round(N * scale)
        big = layer.resize((n, n), Image.LANCZOS)
        at = (n - N) // 2
        layer = big.crop((at, at, at + N, at + N))
    shadow = Image.new("RGBA", (N, N), (0, 0, 0, 0))
    a = layer.getchannel("A").filter(ImageFilter.GaussianBlur(18)).point(lambda v: v * 0.35)
    shadow.putalpha(a)
    base.alpha_composite(shadow, (0, 14))
    base.alpha_composite(layer)
    return base


def rr(d, box, r, **k):
    d.rounded_rectangle(box, r, **k)


def line(d, points, width, color=WHITE):
    d.line(points, fill=color, width=width, joint="curve")
    r = width // 2
    for x, y in (points[0], points[-1]):
        d.ellipse((x - r, y - r, x + r, y + r), fill=color)


def files(d):
    rr(d, (230, 300, 560, 500), 50, fill=(255, 255, 255, 210))
    rr(d, (230, 360, 794, 740), 56, fill=(255, 255, 255, 210))
    rr(d, (230, 450, 794, 740), 56, fill=WHITE)


def gear(d):
    c, teeth = N / 2, 8
    for i in range(teeth):
        a = math.tau * i / teeth
        pts = []
        for r, da in ((200, -0.26), (312, -0.17), (312, 0.17), (200, 0.26)):
            pts.append((c + r * math.sin(a + da), c - r * math.cos(a + da)))
        d.polygon(pts, fill=WHITE)
    d.ellipse((c - 235, c - 235, c + 235, c + 235), fill=WHITE)
    d.ellipse((c - 105, c - 105, c + 105, c + 105), fill=(0, 0, 0, 0))


def pulse(d):
    pts = [(200, 540), (340, 540), (420, 330), (560, 720), (650, 470), (700, 540), (824, 540)]
    line(d, pts, 62)


def prompt(d):
    line(d, [(280, 350), (450, 512), (280, 674)], 72)
    line(d, [(540, 680), (750, 680)], 72)


def mountains(d):
    d.ellipse((610, 270, 760, 420), fill=WHITE)
    d.polygon([(200, 740), (440, 380), (680, 740)], fill=WHITE)
    d.polygon([(520, 740), (660, 530), (824, 740)], fill=(255, 255, 255, 200))


def wrench(d):
    line(d, [(330, 700), (600, 430)], 110)
    d.ellipse((520, 250, 780, 510), fill=WHITE)
    d.polygon([(640, 390), (700, 190), (840, 320)], fill=(0, 0, 0, 0))
    d.ellipse((595, 325, 705, 435), fill=(0, 0, 0, 0))
    d.polygon([(620, 350), (760, 180), (860, 270), (690, 420)], fill=(0, 0, 0, 0))


def clock(d):
    d.ellipse((230, 230, 794, 794), outline=WHITE, width=62)
    line(d, [(512, 360), (512, 512), (630, 590)], 56)


def crow(d):
    # A bird in flight, seen from the side.
    d.polygon(
        [(190, 560), (330, 500), (430, 300), (520, 250), (560, 420), (640, 400), (720, 420),
         (850, 480), (740, 510), (700, 600), (560, 690), (380, 690), (190, 780), (300, 640)],
        fill=WHITE,
    )
    d.ellipse((668, 440, 704, 476), fill=(20, 24, 34, 255))


def waves(d):
    # Northern lights over a hill.
    for x, top, a in ((300, 330, 150), (430, 240, 220), (560, 300, 255), (690, 220, 190)):
        rr(d, (x - 44, top, x + 44, 640), 44, fill=(255, 255, 255, a))
    d.polygon([(190, 780), (420, 590), (560, 680), (690, 600), (834, 780)], fill=WHITE)


ICONS = {
    "crowshell": ((58, 70, 96), (18, 22, 34), crow),
    "files": ((255, 205, 92), (240, 150, 32), files),
    "settings": ((132, 144, 164), (70, 80, 100), gear),
    "tasks": ((72, 205, 152), (14, 138, 98), pulse),
    "terminal": ((64, 70, 84), (22, 24, 32), prompt),
    "photos": ((86, 190, 255), (26, 108, 226), mountains),
    "manage": ((170, 132, 255), (98, 66, 205), wrench),
    "saver": ((46, 196, 182), (28, 58, 140), waves),
    "gadgets": ((255, 134, 150), (214, 52, 92), clock),
}


def main():
    os.makedirs("assets/icons", exist_ok=True)
    for name, (top, bottom, paint) in ICONS.items():
        layer = sign(paint)
        frames = []
        for size in SIZES:
            img = put(tile(top, bottom), layer, 1.22 if size <= 24 else 1.08)
            frames.append(img.resize((size, size), Image.LANCZOS))
        frames[-1].save(
            f"assets/icons/{name}.ico", sizes=[(s, s) for s in SIZES], append_images=frames[:-1]
        )
        frames[-1].save(os.path.join(os.environ.get("ICON_PREVIEW", "."), f"{name}.png")) if (
            "ICON_PREVIEW" in os.environ
        ) else None


main()

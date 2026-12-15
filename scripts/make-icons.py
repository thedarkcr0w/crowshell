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


def lines(d):
    # A sheet of paper with writing on it.
    rr(d, (270, 220, 754, 804), 56, fill=WHITE)
    for i, right in enumerate((670, 670, 590, 670, 530)):
        y = 330 + 92 * i
        rr(d, (354, y - 22, right, y + 22), 22, fill=(60, 120, 180, 255))


def letter(d):
    # A sheet with a large letter on it, and writing beside and below.
    rr(d, (270, 220, 754, 804), 56, fill=WHITE)
    ink = (44, 84, 190, 255)
    line(d, [(354, 520), (438, 320), (522, 520)], 46, ink)
    line(d, [(392, 462), (484, 462)], 38, ink)
    for y, left, right in ((340, 580, 680), (430, 580, 680), (520, 580, 680), (620, 340, 680), (710, 340, 600)):
        rr(d, (left, y - 20, right, y + 20), 20, fill=(120, 150, 200, 255))


def keys(d):
    rr(d, (270, 210, 754, 814), 66, fill=WHITE)
    rr(d, (336, 276, 688, 396), 34, fill=(40, 60, 96, 255))
    for row in range(3):
        for col in range(3):
            x, y = 336 + 124 * col, 450 + 108 * row
            last = row == 2 and col == 2
            color = (255, 140, 40, 255) if last else (140, 150, 172, 255)
            rr(d, (x, y, x + 104, y + 82), 26, fill=color)


def brush(d):
    line(d, [(770, 250), (560, 510)], 84)
    d.polygon([(500, 470), (620, 570), (560, 640), (440, 550)], fill=(255, 255, 255, 215))
    d.polygon(
        [(450, 570), (548, 648), (500, 730), (400, 780), (250, 790), (330, 700), (360, 620)],
        fill=WHITE,
    )


def cards(d):
    rr(d, (250, 250, 590, 730), 56, fill=(255, 255, 255, 190))
    rr(d, (400, 300, 780, 820), 60, fill=WHITE)
    pts = []
    for i in range(0, 361, 6):
        a = math.radians(i)
        x = 16 * math.sin(a) ** 3
        y = 13 * math.cos(a) - 5 * math.cos(2 * a) - 2 * math.cos(3 * a) - math.cos(4 * a)
        pts.append((590 + x * 9.2, 560 - y * 9.2))
    d.polygon(pts, fill=(222, 48, 62, 255))


def microphone(d):
    rr(d, (412, 210, 612, 560), 100, fill=WHITE)
    d.arc((322, 310, 702, 690), 0, 180, fill=WHITE, width=60)
    line(d, [(512, 690), (512, 800)], 60)
    line(d, [(400, 800), (624, 800)], 60)


def stopwatch(d):
    rr(d, (462, 180, 562, 290), 24, fill=WHITE)
    line(d, [(740, 300), (782, 342)], 64)
    d.ellipse((240, 262, 784, 806), outline=WHITE, width=66)
    line(d, [(512, 534), (620, 420)], 58)


def crow(d):
    # A bird in flight, seen from the side.
    d.polygon(
        [(190, 560), (330, 500), (430, 300), (520, 250), (560, 420), (640, 400), (720, 420),
         (850, 480), (740, 510), (700, 600), (560, 690), (380, 690), (190, 780), (300, 640)],
        fill=WHITE,
    )
    d.ellipse((668, 440, 704, 476), fill=(20, 24, 34, 255))


def play(d):
    d.ellipse((222, 222, 802, 802), outline=WHITE, width=58)
    d.polygon([(436, 372), (436, 652), (672, 512)], fill=WHITE)
    line(d, [(436, 372), (672, 512), (436, 652), (436, 372)], 36)


def film(d):
    # A strip of film, a play mark on it.
    rr(d, (196, 250, 828, 774), 72, outline=WHITE, width=52)
    for x in range(276, 760, 116):
        rr(d, (x, 300, x + 48, 340), 10, fill=WHITE)
        rr(d, (x, 684, x + 48, 724), 10, fill=WHITE)
    d.polygon([(450, 414), (450, 610), (618, 512)], fill=WHITE)
    line(d, [(450, 414), (618, 512), (450, 610), (450, 414)], 30)


def waves(d):
    # Northern lights over a hill.
    for x, top, a in ((300, 330, 150), (430, 240, 220), (560, 300, 255), (690, 220, 190)):
        rr(d, (x - 44, top, x + 44, 640), 44, fill=(255, 255, 255, a))
    d.polygon([(190, 780), (420, 590), (560, 680), (690, 600), (834, 780)], fill=WHITE)


def scanner(d):
    # The lid up, a page on the glass.
    line(d, [(250, 600), (760, 300)], 62)
    rr(d, (210, 620, 814, 800), 52, fill=WHITE)
    d.polygon([(390, 590), (470, 470), (720, 470), (800, 590)], fill=(255, 255, 255, 190))
def glass(d):
    line(d, [(590, 590), (770, 770)], 100)
    d.ellipse((230, 230, 650, 650), fill=WHITE)
    d.ellipse((302, 302, 578, 578), fill=(120, 190, 250, 255))
    rr(d, (414, 350, 466, 530), 22, fill=WHITE)
    rr(d, (350, 414, 530, 466), 22, fill=WHITE)


def keyboard(d):
    rr(d, (190, 320, 834, 704), 64, fill=WHITE)
    ink = (70, 84, 120, 255)
    for row, x in ((390, 262), (470, 296)):
        for i in range(6):
            rr(d, (x + i * 82, row, x + i * 82 + 52, row + 52), 14, fill=ink)
    rr(d, (350, 566, 674, 618), 22, fill=ink)


def omega(d):
    d.arc((250, 210, 774, 734), 122, 58, fill=WHITE, width=92)
    rr(d, (230, 708, 470, 796), 34, fill=WHITE)
    rr(d, (554, 708, 794, 796), 34, fill=WHITE)


def speech(d):
    # A bubble that looks back at you.
    rr(d, (200, 250, 824, 690), 130, fill=WHITE)
    d.polygon([(330, 650), (330, 840), (520, 670)], fill=WHITE)
    ink = (30, 96, 150, 255)
    d.ellipse((370, 400, 462, 520), fill=ink)
    d.ellipse((562, 400, 654, 520), fill=ink)


def dropper(d):
    # An eyedropper, its drop, and what it draws up.
    line(d, [(640, 384), (340, 684)], 150)
    line(d, [(600, 424), (345, 679)], 66, (214, 64, 148, 255))
    line(d, [(566, 320), (704, 458)], 92)
    line(d, [(660, 364), (756, 268)], 178)
    d.polygon([(287, 631), (393, 737), (236, 788)], fill=WHITE)


def snip(d):
    # The corners of a frame around a lens: a part of the screen that is taken.
    w = 74
    for x, y, dx, dy in ((220, 260, 1, 1), (804, 260, -1, 1), (220, 764, 1, -1), (804, 764, -1, -1)):
        for px, py in ((x, y + dy * 150), (x + dx * 150, y)):
            d.line((x, y, px, py), fill=WHITE, width=w)
            d.ellipse((px - w / 2, py - w / 2, px + w / 2, py + w / 2), fill=WHITE)
        d.ellipse((x - w / 2, y - w / 2, x + w / 2, y + w / 2), fill=WHITE)
    d.ellipse((402, 402, 622, 622), fill=WHITE)


def printer(d):
    rr(d, (330, 220, 694, 440), 36, fill=WHITE)
    rr(d, (210, 400, 814, 700), 70, fill=WHITE)
    ink = (52, 70, 110, 255)
    rr(d, (322, 560, 702, 820), 30, fill=ink)
    rr(d, (350, 588, 674, 800), 18, fill=WHITE)
    rr(d, (402, 640, 622, 676), 16, fill=ink)
    rr(d, (402, 716, 560, 752), 16, fill=ink)
    d.ellipse((704, 458, 756, 510), fill=ink)


def sticky(d):
    # A sheet with a corner that curls up, and writing on it.
    d.polygon([(236, 230), (788, 230), (788, 640), (640, 788), (236, 788)], fill=WHITE)
    d.polygon([(640, 788), (656, 656), (788, 640)], fill=(255, 226, 120, 255))
    for i, right in enumerate((690, 690, 560)):
        y = 356 + 104 * i
        rr(d, (328, y - 24, right, y + 24), 24, fill=(214, 160, 20, 255))


ICONS = {
    "crowshell": ((58, 70, 96), (18, 22, 34), crow),
    "files": ((255, 205, 92), (240, 150, 32), files),
    "settings": ((132, 144, 164), (70, 80, 100), gear),
    "tasks": ((72, 205, 152), (14, 138, 98), pulse),
    "terminal": ((64, 70, 84), (22, 24, 32), prompt),
    "photos": ((86, 190, 255), (26, 108, 226), mountains),
    "manage": ((170, 132, 255), (98, 66, 205), wrench),
    "player": ((255, 168, 76), (226, 84, 40), play),
    "video": ((255, 104, 120), (178, 26, 70), film),
    "saver": ((46, 196, 182), (28, 58, 140), waves),
    "gadgets": ((255, 134, 150), (214, 52, 92), clock),
    "notes": ((255, 222, 92), (244, 174, 28), sticky),
    "notepad": ((104, 196, 255), (34, 118, 214), lines),
    "write": ((120, 150, 255), (52, 72, 204), letter),
    "calc": ((92, 108, 146), (36, 46, 74), keys),
    "paint": ((255, 150, 94), (222, 62, 122), brush),
    "games": ((66, 190, 112), (12, 112, 66), cards),
    "clock": ((255, 188, 72), (232, 112, 26), stopwatch),
    "magnifier": ((92, 178, 255), (32, 92, 214), glass),
    "osk": ((150, 164, 196), (72, 86, 122), keyboard),
    "charmap": ((178, 130, 250), (106, 58, 200), omega),
    "colors": ((255, 120, 190), (112, 74, 226), dropper),
    "recorder": ((255, 112, 104), (200, 34, 54), microphone),
    "snip": ((120, 220, 130), (24, 138, 110), snip),
    "print": ((138, 168, 226), (58, 84, 158), printer),
    "scan": ((94, 214, 214), (20, 128, 152), scanner),
    "agent": ((96, 208, 255), (36, 104, 214), speech),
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

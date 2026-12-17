"""Draws the app icons (python scripts\\make-icons.py; needs Pillow) and writes `app.ico` next to each app.
One look for all: a graphite rounded tile with a soft shadow and a faint top light, one glyph in the app's colour
(the same colours as the page tiles of rust-settings). Everything is drawn 4x too big and shrunk with LANCZOS: smooth edges,
and every ico frame is made from the master, not stretched from a small one."""
import io, math, struct, sys
from pathlib import Path
from PIL import Image, ImageChops, ImageDraw, ImageFilter

ROOT = Path(__file__).resolve().parent.parent
M = 1024  # master canvas
SIZES = [16, 24, 32, 48, 64, 128, 256]


def mask(draw_fn):
    im = Image.new("L", (M, M), 0)
    draw_fn(ImageDraw.Draw(im))
    return im


def rr(box, r):
    return lambda d: d.rounded_rectangle(box, r, fill=255)


def union(*fns):
    def f(d):
        for fn in fns:
            fn(d)
    return f


def poly_line(points, w):
    """A polyline with round caps and joins."""
    def f(d):
        d.line(points, fill=255, width=w, joint="curve")
        for x, y in points:
            d.ellipse((x - w / 2, y - w / 2, x + w / 2, y + w / 2), fill=255)
    return f


def gradient(top, bottom):
    g = Image.new("RGB", (1, M))
    for y in range(M):
        t = y / (M - 1)
        g.putpixel((0, y), tuple(round(a + (b - a) * t) for a, b in zip(top, bottom)))
    return g.resize((M, M))


def lighter(c, k):
    return tuple(min(255, round(v + (255 - v) * k)) for v in c)


def darker(c, k):
    return tuple(round(v * (1 - k)) for v in c)


def paint(canvas, m, color, spread=0.22):
    """Fills mask m with a colour that is a little lighter on top and darker below."""
    canvas.paste(gradient(lighter(color, spread), darker(color, spread * 0.8)), (0, 0), m)


def cut(c, m):
    """Erases mask m from the glyph layer: the tile shows through."""
    c.putalpha(ImageChops.subtract(c.getchannel("A"), m))


def tile():
    t = Image.new("RGBA", (M, M), (0, 0, 0, 0))
    box = (56, 40, M - 56, M - 72)
    shape = mask(rr(box, 224))
    # soft drop shadow
    sh = Image.new("RGBA", (M, M), (0, 0, 0, 0))
    sh.paste((0, 0, 0, 120), (0, 26), shape.filter(ImageFilter.GaussianBlur(26)))
    t = Image.alpha_composite(t, sh)
    body = gradient((40, 43, 53), (21, 23, 29)).convert("RGBA")
    body.putalpha(shape)
    t = Image.alpha_composite(t, body)
    # hairline light along the rim, strongest at the top
    inner = mask(rr((box[0] + 5, box[1] + 5, box[2] - 5, box[3] - 5), 219))
    rim = ImageChops.subtract(shape, inner)
    fade = gradient((255, 255, 255), (60, 60, 60)).convert("L").point(lambda v: v * 38 // 255)
    rim_a = ImageChops.multiply(rim, fade)
    rim_img = Image.new("RGBA", (M, M), (255, 255, 255, 0))
    rim_img.putalpha(rim_a)
    return Image.alpha_composite(t, rim_img), shape


# ---- glyphs: each draws onto `c` (RGB master) and returns nothing; the tile colour is `ink` for cut-outs ----


def folder(c, col):
    back = mask(union(rr((250, 300, 500, 470), 56), rr((250, 360, 774, 740), 64)))
    paint(c, back, darker(col, 0.28))
    paint(c, mask(rr((250, 438, 774, 740), 64)), col)


def gear(c, col):
    n, ro, ri = 8, 330, 262
    pts = []
    for i in range(n):
        a = 2 * math.pi * i / n
        for da, r in ((-0.20, ri), (-0.13, ro), (0.13, ro), (0.20, ri)):
            pts.append((512 + r * math.cos(a + da), 512 + r * math.sin(a + da)))
    g = mask(lambda d: (d.polygon(pts, fill=255), d.ellipse((512 - ri - 8, 512 - ri - 8, 512 + ri + 8, 512 + ri + 8), fill=255)))
    hole = mask(lambda d: d.ellipse((512 - 108, 512 - 108, 512 + 108, 512 + 108), fill=255))
    paint(c, ImageChops.subtract(g, hole), col)


def bar(c, col):
    for i, (x0, x1) in enumerate(((252, 500), (524, 772))):  # two ghost windows above the bar
        paint(c, mask(rr((x0, 270, x1, 560), 44)), darker(col, 0.62), 0.1)
    paint(c, mask(rr((236, 600, 788, 740), 70)), col)
    cuts = mask(lambda d: [d.ellipse((x - 26, 670 - 26, x + 26, 670 + 26), fill=255) for x in (352, 432)] + [d.rounded_rectangle((584, 650, 700, 690), 20, fill=255)])
    cut(c, cuts)


def treemap(c, col):
    rects = [((246, 250, 536, 774), 0.0), ((568, 250, 778, 470), 0.12), ((568, 502, 664, 774), 0.26), ((696, 502, 778, 774), 0.4)]
    for box, k in rects:
        paint(c, mask(rr(box, 34)), lighter(col, k) if k else col)


def picture(c, col):
    card = mask(rr((236, 290, 788, 734), 76))
    paint(c, card, col)
    sun = mask(lambda d: d.ellipse((600 - 54, 410 - 54, 600 + 54, 410 + 54), fill=255))
    hills = mask(lambda d: d.polygon([(236, 760), (236, 650), (380, 510), (480, 610), (590, 530), (788, 710), (788, 760)], fill=255))
    paint(c, ImageChops.multiply(hills, card), darker(col, 0.38), 0.1)
    paint(c, sun, lighter(col, 0.75), 0.05)


def package(c, col):
    paint(c, mask(poly_line([(268, 590), (268, 736), (756, 736), (756, 590)], 64)), darker(col, 0.25))
    paint(c, mask(union(poly_line([(512, 262), (512, 590)], 68), poly_line([(372, 462), (512, 602), (652, 462)], 68))), col)


def keyboard(c, col):
    body = mask(rr((212, 330, 812, 694), 68))
    paint(c, body, col)
    keys = []
    for row_y, xs in [
        (398, [(268, 344), (368, 444), (468, 544), (568, 644), (668, 756)]),
        (486, [(268, 376), (400, 476), (500, 576), (600, 756)]),
        (574, [(268, 356), (380, 644), (668, 756)]),
    ]:
        for x0, x1 in xs:
            keys.append(rr((x0, row_y, x1, row_y + 56), 18))
    cut(c, mask(union(*keys)))


APPS = {
    "plugins/rust-explorer": (folder, (10, 132, 255)),
    "plugins/rust-settings": (gear, (174, 180, 194)),
    "plugins/rust-shortcuts": (keyboard, (50, 173, 230)),
    "plugins/topbar": (bar, (124, 134, 255)),
    "plugins/wiztree": (treemap, (255, 159, 10)),
    "plugins/photoview": (picture, (191, 90, 242)),
    ".": (package, (48, 209, 88)),
}


# ---- wintools: one glyph per tool ----


def note(c, col):
    paint(c, mask(rr((300, 236, 724, 778), 60)), col)
    cut(c, mask(union(*[rr((372, y, x, y + 44), 22) for y, x in ((360, 652), (476, 652), (592, 556))])))


def calculator(c, col):
    paint(c, mask(rr((296, 232, 728, 782), 72)), col)
    cut(c, mask(union(rr((356, 296, 668, 420), 30), *[rr((x, y, x + 76, y + 76), 24) for x in (356, 474, 592) for y in (482, 606)])))


def cubes(c, col):
    for x, y, k in ((262, 250, 0.3), (532, 250, 0.0), (262, 520, 0.0), (550, 538, 0.15)):
        paint(c, mask(rr((x, y, x + 230, y + 230), 48)), lighter(col, k) if k else col)


def calendar(c, col):
    paint(c, mask(rr((262, 280, 762, 752), 72)), col)
    cut(c, mask(rr((262, 400, 762, 428), 0)))
    cut(c, mask(union(rr((486, 476, 538, 618), 26), rr((486, 648, 538, 700), 26))))


def chip(c, col):
    pins = [rr(b, 20) for v in (384, 492, 600) for b in ((v, 232, v + 40, 320), (v, 704, v + 40, 792), (232, v, 320, v + 40), (704, v, 792, v + 40))]
    paint(c, mask(union(*pins)), darker(col, 0.3))
    paint(c, mask(rr((302, 302, 722, 722), 60)), col)
    cut(c, mask(rr((422, 422, 602, 602), 30)))


def drive(c, col):
    paint(c, mask(rr((240, 330, 784, 520), 54)), darker(col, 0.3))
    paint(c, mask(rr((240, 556, 784, 746), 54)), col)
    cut(c, mask(lambda d: [d.ellipse((x - 28, 651 - 28, x + 28, 651 + 28), fill=255) for x in (330, 420)]))


def play(c, col):
    paint(c, mask(lambda d: d.ellipse((244, 244, 780, 780), fill=255)), col)
    cut(c, mask(lambda d: d.polygon([(436, 376), (660, 512), (436, 648)], fill=255)))


def bell(c, col):
    body = union(rr((340, 300, 684, 650), 170), rr((340, 470, 684, 660), 0), rr((282, 620, 742, 690), 35), rr((484, 244, 540, 320), 28))
    paint(c, mask(body), col)
    paint(c, mask(lambda d: d.ellipse((456, 706, 568, 800), fill=255)), darker(col, 0.25))


TOOLS = {
    "notepad": (note, (100, 210, 255)),
    "calc": (calculator, (255, 159, 10)),
    "regedit": (cubes, (48, 176, 199)),
    "events": (calendar, (255, 69, 58)),
    "devices": (chip, (48, 209, 88)),
    "disks": (drive, (174, 180, 194)),
    "player": (play, (255, 55, 95)),
    "notify": (bell, (255, 214, 10)),
}


def render(glyph, col):
    base, _ = tile()
    layer = Image.new("RGBA", (M, M), (0, 0, 0, 0))
    glyph(layer, col)
    return Image.alpha_composite(base, layer)


def frame_bytes(img, s):
    buf = io.BytesIO()
    img.resize((s, s), Image.LANCZOS).save(buf, "PNG")
    return buf.getvalue()


def write_ico(path, img):
    frames = [(s, frame_bytes(img, s)) for s in SIZES]
    head = struct.pack("<HHH", 0, 1, len(frames))
    off = 6 + 16 * len(frames)
    entries, data = b"", b""
    for s, b in frames:
        entries += struct.pack("<BBBBHHII", s % 256, s % 256, 0, 0, 1, 32, len(b), off + len(data))
        data += b
    path.write_bytes(head + entries + data)


if __name__ == "__main__":
    sheet = Image.new("RGBA", (256 * len(APPS), 256), (255, 255, 255, 0))
    for i, (rel, (glyph, col)) in enumerate(APPS.items()):
        img = render(glyph, col)
        write_ico(ROOT / rel / "app.ico", img)
        sheet.paste(img.resize((256, 256), Image.LANCZOS), (256 * i, 0))
    (ROOT / "plugins/wintools/icons").mkdir(exist_ok=True)
    tools = Image.new("RGBA", (256 * len(TOOLS), 256), (255, 255, 255, 0))
    for i, (name, (glyph, col)) in enumerate(TOOLS.items()):
        img = render(glyph, col)
        write_ico(ROOT / "plugins/wintools/icons" / f"{name}.ico", img)
        tools.paste(img.resize((256, 256), Image.LANCZOS), (256 * i, 0))
    if len(sys.argv) > 1:
        sheet.save(sys.argv[1])
        tools.save(sys.argv[1] + ".tools.png")
    print("wrote", len(APPS), "icons")

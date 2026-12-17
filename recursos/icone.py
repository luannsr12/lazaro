"""Desenha o ícone do Lázaro (lazaro.ico): um arquivo que volta. Requer Pillow.

Uso: python recursos/icone.py
"""
import os
from PIL import Image, ImageDraw

TEAL, DARK, PAPER, FOLD = (13, 138, 125), (7, 92, 84), (250, 253, 252), (186, 222, 217)


def draw(size):
    k = 8  # desenha grande e reduz, para bordas lisas
    n = size * k
    im = Image.new('RGBA', (n, n), (0, 0, 0, 0))
    d = ImageDraw.Draw(im)
    u = n / 64
    box = lambda *v: [x * u for x in v]
    pts = lambda *v: [(x * u, y * u) for x, y in v]
    d.rounded_rectangle(box(1, 1, 63, 63), radius=14 * u, fill=TEAL)
    small = size <= 24
    # folha com o canto dobrado
    l, t, r, b, c = (13, 8, 51, 56, 13) if small else (16, 10, 48, 54, 11)
    d.polygon(pts((l, t), (r - c, t), (r, t + c), (r, b), (l, b)), fill=PAPER)
    d.polygon(pts((r - c, t), (r, t + c), (r - c, t + c)), fill=FOLD)
    # seta para cima
    w = 4.2 if small else 3.2
    top, low, half = (22, 50, 11) if small else (24, 47, 9)
    d.polygon(pts((32, top), (32 + half, top + half + 1), (32 - half, top + half + 1)), fill=DARK)
    d.rectangle(box(32 - w, top + half, 32 + w, low), fill=DARK)
    return im.resize((size, size), Image.LANCZOS)


here = os.path.dirname(os.path.abspath(__file__))
sizes = [16, 20, 24, 32, 40, 48, 64, 128, 256]
ims = [draw(s) for s in sizes]
ims[-1].save(os.path.join(here, 'lazaro.ico'), format='ICO', sizes=[(s, s) for s in sizes], append_images=ims[:-1])
ims[-1].save(os.path.join(here, 'lazaro.png'))

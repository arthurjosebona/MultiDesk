"""Gera os ícones do multidesk (PNG e ICO) a partir de primitivas.

Uso: python packaging/assets/generate_icons.py   (requer Pillow)

O desenho é original: duas telas lado a lado com um cursor atravessando
entre elas e ondas sonoras, sobre um fundo em degradê índigo → verde-água.
"""

from pathlib import Path

from PIL import Image, ImageDraw

HERE = Path(__file__).resolve().parent
S = 1024  # desenhamos grande e reduzimos para obter antisserrilhado


def lerp(a, b, t):
    return tuple(round(x + (y - x) * t) for x, y in zip(a, b))


def draw_icon() -> Image.Image:
    top, bottom = (49, 46, 129), (13, 148, 136)
    grad = Image.new("RGBA", (S, S))
    gd = ImageDraw.Draw(grad)
    for y in range(S):
        gd.line([(0, y), (S, y)], fill=lerp(top, bottom, y / (S - 1)) + (255,))

    mask = Image.new("L", (S, S), 0)
    ImageDraw.Draw(mask).rounded_rectangle([40, 40, S - 40, S - 40], radius=220, fill=255)
    img = Image.new("RGBA", (S, S), (0, 0, 0, 0))
    img.paste(grad, (0, 0), mask)
    d = ImageDraw.Draw(img)

    white = (255, 255, 255, 255)
    soft = (255, 255, 255, 120)
    # Duas telas
    for x0 in (150, 560):
        d.rounded_rectangle([x0, 300, x0 + 314, 520], radius=28, outline=white, width=30)
        d.rectangle([x0 + 137, 520, x0 + 177, 590], fill=white)
        d.rounded_rectangle([x0 + 87, 585, x0 + 227, 615], radius=14, fill=white)

    # Seta indicando a passagem do cursor entre as telas
    d.line([(420, 410), (600, 410)], fill=white, width=26)
    d.polygon([(600, 370), (660, 410), (600, 450)], fill=white)

    # Ondas de áudio
    cx, cy = 512, 760
    for r, col in ((70, white), (130, soft), (190, (255, 255, 255, 70))):
        d.arc([cx - r, cy - r // 2, cx + r, cy + r // 2], start=200, end=340, fill=col, width=24)
    d.ellipse([cx - 26, cy - 26, cx + 26, cy + 26], fill=white)
    return img


def main() -> None:
    big = draw_icon()
    for size in (512, 256):
        big.resize((size, size), Image.LANCZOS).save(HERE / f"multidesk-{size}.png")
    big.resize((256, 256), Image.LANCZOS).save(
        HERE / "multidesk.ico",
        sizes=[(16, 16), (24, 24), (32, 32), (48, 48), (64, 64), (128, 128), (256, 256)],
    )
    print("ícones gerados em", HERE)


if __name__ == "__main__":
    main()

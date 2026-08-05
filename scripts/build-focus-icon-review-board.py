#!/usr/bin/env python3
"""Build a light/dark and small-size review board for transparent focus icons."""

from __future__ import annotations

from pathlib import Path

from PIL import Image, ImageDraw, ImageFont


ROOT = Path(__file__).resolve().parents[1]
OUTPUT = ROOT / "work" / "ui-qa" / "focus-refined-review.png"
VARIANTS = [
    ("F-A", "Flow cadence", "shiyong-icon-focus-refined-1-normalized-transparent.png"),
    ("F-B", "Soft focus", "shiyong-icon-focus-finalist-1-transparent.png"),
    ("F-C", "Precision gate", "shiyong-icon-focus-finalist-2-transparent.png"),
]


def font(size: int, semibold: bool = False) -> ImageFont.FreeTypeFont | ImageFont.ImageFont:
    filename = "seguisb.ttf" if semibold else "segoeui.ttf"
    try:
        return ImageFont.truetype(f"C:/Windows/Fonts/{filename}", size)
    except OSError:
        return ImageFont.load_default()


def contain(image: Image.Image, size: int) -> Image.Image:
    copy = image.copy()
    copy.thumbnail((size, size), Image.Resampling.LANCZOS)
    canvas = Image.new("RGBA", (size, size), (0, 0, 0, 0))
    canvas.alpha_composite(copy, ((size - copy.width) // 2, (size - copy.height) // 2))
    return canvas


def place_on(board: Image.Image, icon: Image.Image, box: tuple[int, int, int, int], fill: str) -> None:
    x0, y0, x1, y1 = box
    background = Image.new("RGBA", (x1 - x0, y1 - y0), fill)
    background.alpha_composite(icon, ((background.width - icon.width) // 2, (background.height - icon.height) // 2))
    board.alpha_composite(background, (x0, y0))


def main() -> None:
    width = 1320
    height = 660
    margin = 28
    gap = 18
    tile_width = (width - margin * 2 - gap * 2) // 3
    board = Image.new("RGBA", (width, height), "#E9EFEC")
    draw = ImageDraw.Draw(board)
    title_font = font(24, semibold=True)
    body_font = font(14)
    meta_font = font(12)

    for index, (code, name, filename) in enumerate(VARIANTS):
        source = ROOT / "outputs" / filename
        with Image.open(source) as raw:
            icon = raw.convert("RGBA")

        x = margin + index * (tile_width + gap)
        y = margin
        draw.rounded_rectangle(
            (x, y, x + tile_width, height - margin),
            radius=18,
            fill="#F8FAF9",
            outline="#CED8D3",
            width=1,
        )
        draw.text((x + 22, y + 18), code, fill="#0A6A50", font=title_font)
        draw.text((x + 68, y + 24), name, fill="#44514C", font=body_font)

        large = contain(icon, 160)
        place_on(board, large, (x + 20, y + 64, x + tile_width // 2, y + 354), "#F4F7F5")
        place_on(board, large, (x + tile_width // 2, y + 64, x + tile_width - 20, y + 354), "#151A18")

        draw.text((x + 22, y + 370), "64 px", fill="#66746E", font=meta_font)
        draw.text((x + 150, y + 370), "32 px", fill="#66746E", font=meta_font)
        draw.text((x + 278, y + 370), "16 px", fill="#66746E", font=meta_font)
        for column, size in enumerate((64, 32, 16)):
            preview_x = x + 22 + column * 128
            preview = contain(icon, size)
            place_on(
                board,
                preview,
                (preview_x, y + 394, preview_x + 100, y + 494),
                "#FFFFFF" if column != 1 else "#151A18",
            )

        alpha = icon.getchannel("A")
        histogram = alpha.histogram()
        coverage = sum(histogram[9:]) / (icon.width * icon.height)
        bbox = alpha.getbbox()
        bbox_text = "none" if bbox is None else f"{bbox[2] - bbox[0]} x {bbox[3] - bbox[1]}"
        draw.text(
            (x + 22, y + 522),
            f"Transparent coverage  {coverage:.1%}",
            fill="#44514C",
            font=body_font,
        )
        draw.text(
            (x + 22, y + 550),
            f"Visible bounds  {bbox_text}",
            fill="#66746E",
            font=meta_font,
        )

    OUTPUT.parent.mkdir(parents=True, exist_ok=True)
    board.convert("RGB").save(OUTPUT, quality=94, optimize=True)
    print(OUTPUT)


if __name__ == "__main__":
    main()

from pathlib import Path

from PIL import Image, ImageDraw, ImageFont


ROOT = Path(__file__).resolve().parents[1]
OUTPUT = ROOT / "work" / "ui-qa" / "icon-exploration-v1.png"
CONCEPTS = [
    ("A", "Continuum", "a-continuum"),
    ("B", "Confluence", "b-confluence"),
    ("C", "Pivot", "c-pivot"),
    ("D", "Return path", "d-return-path"),
    ("E", "Weave", "e-weave"),
    ("F", "Focus", "f-focus"),
]


def font(size: int) -> ImageFont.FreeTypeFont | ImageFont.ImageFont:
    try:
        return ImageFont.truetype("C:/Windows/Fonts/segoeui.ttf", size)
    except OSError:
        return ImageFont.load_default()


def main() -> None:
    columns = 3
    tile_width = 400
    tile_height = 420
    board = Image.new("RGB", (tile_width * columns, tile_height * 2), "#101513")
    draw = ImageDraw.Draw(board)
    title_font = font(24)
    label_font = font(15)

    for index, (code, name, slug) in enumerate(CONCEPTS):
        source = ROOT / "outputs" / f"shiyong-icon-explore-{slug}.png"
        with Image.open(source) as image:
            image = image.convert("RGB")
            large = image.resize((300, 300), Image.Resampling.LANCZOS)
            small = image.resize((32, 32), Image.Resampling.LANCZOS)

        row, column = divmod(index, columns)
        x = column * tile_width
        y = row * tile_height
        board.paste(large, (x + 24, y + 24))
        draw.rounded_rectangle(
            (x + 333, y + 42, x + 383, y + 92),
            radius=8,
            fill="#EEF3F0",
        )
        board.paste(small, (x + 342, y + 51))
        draw.text((x + 24, y + 342), f"{code}  {name}", fill="#F2F6F4", font=title_font)
        draw.text((x + 333, y + 101), "32 px", fill="#8FA09A", font=label_font)

    OUTPUT.parent.mkdir(parents=True, exist_ok=True)
    board.save(OUTPUT, optimize=True)
    print(OUTPUT)


if __name__ == "__main__":
    main()

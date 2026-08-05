from pathlib import Path

from PIL import Image


ROOT = Path(__file__).resolve().parents[1]
ICON_DIR = ROOT / "apps" / "desktop" / "src-tauri" / "icons"
BRAND_DIR = ROOT / "apps" / "desktop" / "public" / "brand"
FINAL_DIR = ROOT / "outputs" / "brand-final"
REGULAR_SOURCE = ROOT / "outputs" / "shiyong-icon-focus-finalist-1-transparent.png"
WINDOWS_STORE_SIZES = {
    "Square30x30Logo.png": 30,
    "Square44x44Logo.png": 44,
    "Square71x71Logo.png": 71,
    "Square89x89Logo.png": 89,
    "Square107x107Logo.png": 107,
    "Square142x142Logo.png": 142,
    "Square150x150Logo.png": 150,
    "Square284x284Logo.png": 284,
    "Square310x310Logo.png": 310,
    "StoreLogo.png": 50,
}


def load_rgba(path: Path) -> Image.Image:
    if not path.exists():
        raise FileNotFoundError(f"Brand source image not found: {path}")
    with Image.open(path) as image:
        return image.convert("RGBA")


def mix(channel: int, target: int, amount: float) -> int:
    return round(channel + (target - channel) * amount)


def theme_variant(source: Image.Image, theme: str) -> Image.Image:
    """Preserve the selected F-B geometry while tuning theme contrast."""

    image = source.copy()
    pixels = image.load()
    for y in range(image.height):
        for x in range(image.width):
            red, green, blue, alpha = pixels[x, y]
            if alpha == 0:
                continue

            luminance = 0.2126 * red + 0.7152 * green + 0.0722 * blue
            neutral_light = luminance > 205 and max(red, green, blue) - min(red, green, blue) < 16
            if theme == "light":
                if neutral_light:
                    red, green, blue = 12, 103, 77
                elif luminance > 205:
                    red = mix(red, 126, 0.28)
                    green = mix(green, 194, 0.28)
                    blue = mix(blue, 160, 0.28)
                elif luminance < 90:
                    red = mix(red, 5, 0.18)
                    green = mix(green, 92, 0.18)
                    blue = mix(blue, 66, 0.18)
            elif theme == "dark":
                if luminance < 112:
                    red = mix(red, 35, 0.42)
                    green = mix(green, 166, 0.42)
                    blue = mix(blue, 116, 0.42)
                elif luminance < 175 and green > red:
                    red = mix(red, 48, 0.16)
                    green = mix(green, 190, 0.16)
                    blue = mix(blue, 139, 0.16)
            else:
                raise ValueError(f"Unsupported theme: {theme}")
            pixels[x, y] = red, green, blue, alpha
    return image


def save_png(image: Image.Image, path: Path, size: int) -> None:
    resized = image.resize((size, size), Image.Resampling.LANCZOS)
    resized.save(path, optimize=True)


def main() -> None:
    ICON_DIR.mkdir(parents=True, exist_ok=True)
    BRAND_DIR.mkdir(parents=True, exist_ok=True)
    FINAL_DIR.mkdir(parents=True, exist_ok=True)

    regular = load_rgba(REGULAR_SOURCE)
    light = theme_variant(regular, "light")
    dark = theme_variant(regular, "dark")

    regular.save(FINAL_DIR / "shiyong-mark-regular.png", optimize=True)
    light.save(FINAL_DIR / "shiyong-mark-light.png", optimize=True)
    dark.save(FINAL_DIR / "shiyong-mark-dark.png", optimize=True)

    save_png(regular, ICON_DIR / "icon.png", 512)
    save_png(regular, ICON_DIR / "32x32.png", 32)
    save_png(regular, ICON_DIR / "64x64.png", 64)
    save_png(regular, ICON_DIR / "128x128.png", 128)
    save_png(regular, ICON_DIR / "128x128@2x.png", 256)
    regular.save(
        ICON_DIR / "icon.ico",
        sizes=[(16, 16), (24, 24), (32, 32), (48, 48), (64, 64), (128, 128), (256, 256)],
    )
    regular.save(ICON_DIR / "icon.icns", format="ICNS")

    for filename, size in WINDOWS_STORE_SIZES.items():
        save_png(regular, ICON_DIR / filename, size)

    save_png(regular, BRAND_DIR / "shiyong-mark-regular-v3.png", 128)
    save_png(light, BRAND_DIR / "shiyong-mark-light-v3.png", 128)
    save_png(dark, BRAND_DIR / "shiyong-mark-dark-v3.png", 128)

    print("Generated F-B Windows icons and regular/light/dark runtime marks.")


if __name__ == "__main__":
    main()

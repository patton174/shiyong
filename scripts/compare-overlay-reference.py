from __future__ import annotations

import argparse
import json
from pathlib import Path
from typing import Any

from PIL import Image, ImageDraw, ImageFont


REFERENCE_RECTS = {
    "capture": (535, 177, 1037, 805),
    "search-initial": (2235, 173, 1235, 831),
    "search-results": (217, 1198, 1490, 834),
    "detail": (2149, 1198, 1329, 831),
}


def parse_args() -> argparse.Namespace:
    parser = argparse.ArgumentParser(
        description="Normalize v13 prototype panels against captured Shiyong overlays."
    )
    parser.add_argument(
        "--reference", default="outputs/prototype-overlay-board-v13.png"
    )
    parser.add_argument("--current", default="work/ui-qa/current")
    parser.add_argument("--output", default="work/ui-qa/current/v13-comparison.png")
    return parser.parse_args()


def crop_current(
    current: Path, metric: dict[str, Any], state: str
) -> Image.Image:
    screenshot = Image.open(current / f"{state}.png").convert("RGB")
    x, y = metric["x"], metric["y"]
    return screenshot.crop((x, y, x + metric["width"], y + metric["height"]))


def fit_panel(panel: Image.Image, box: tuple[int, int]) -> Image.Image:
    fitted = panel.copy()
    fitted.thumbnail((box[0] - 32, box[1] - 32), Image.Resampling.LANCZOS)
    canvas = Image.new("RGB", box, "#8F9592")
    canvas.paste(
        fitted,
        ((box[0] - fitted.width) // 2, (box[1] - fitted.height) // 2),
    )
    return canvas


def main() -> int:
    args = parse_args()
    reference_path = Path(args.reference).resolve()
    current = Path(args.current).resolve()
    output = Path(args.output).resolve()
    output.parent.mkdir(parents=True, exist_ok=True)

    metrics = {
        metric["state"]: metric
        for metric in json.loads((current / "metrics.json").read_text(encoding="utf-8"))
    }
    reference = Image.open(reference_path).convert("RGB")
    tile_size = (760, 500)
    label_height = 34
    states = tuple(REFERENCE_RECTS)
    board = Image.new(
        "RGB",
        (tile_size[0] * 2, (tile_size[1] + label_height) * len(states)),
        "#111815",
    )
    draw = ImageDraw.Draw(board)
    font = ImageFont.load_default()

    for row, state in enumerate(states):
        if state not in metrics:
            raise KeyError(f"Missing current metrics for {state}")
        x, y, width, height = REFERENCE_RECTS[state]
        reference_panel = reference.crop((x, y, x + width, y + height))
        current_panel = crop_current(current, metrics[state], state)
        row_y = row * (tile_size[1] + label_height)
        board.paste(fit_panel(reference_panel, tile_size), (0, row_y))
        board.paste(fit_panel(current_panel, tile_size), (tile_size[0], row_y))
        draw.text(
            (16, row_y + tile_size[1] + 10),
            f"v13 reference / {state}",
            fill="#E8F1ED",
            font=font,
        )
        draw.text(
            (tile_size[0] + 16, row_y + tile_size[1] + 10),
            f"current implementation / {state}",
            fill="#E8F1ED",
            font=font,
        )

    board.save(output, optimize=True)
    print(f"Comparison board: {output}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())

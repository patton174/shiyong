#!/usr/bin/env python3
"""Trim a transparent icon and place it on a production-size transparent canvas."""

from __future__ import annotations

import argparse
from pathlib import Path

from PIL import Image


def fail(message: str) -> None:
    raise SystemExit(f"Error: {message}")


def main() -> int:
    parser = argparse.ArgumentParser(description="Normalize transparent icon bounds and padding.")
    parser.add_argument("--input", required=True)
    parser.add_argument("--out", required=True)
    parser.add_argument("--size", type=int, default=1024)
    parser.add_argument("--padding", type=float, default=0.11)
    parser.add_argument("--alpha-threshold", type=int, default=8)
    parser.add_argument("--force", action="store_true")
    args = parser.parse_args()

    source = Path(args.input)
    output = Path(args.out)
    if not source.exists():
        fail(f"input file not found: {source}")
    if output.exists() and not args.force:
        fail(f"output already exists: {output}")
    if args.size < 32:
        fail("size must be at least 32 pixels")
    if not 0 <= args.padding < 0.4:
        fail("padding must be between 0 and 0.4")

    with Image.open(source) as raw:
        image = raw.convert("RGBA")
    alpha = image.getchannel("A")
    mask = alpha.point(lambda value: 255 if value > args.alpha_threshold else 0)
    bounds = mask.getbbox()
    if bounds is None:
        fail("input has no visible pixels")

    cropped = image.crop(bounds)
    available = round(args.size * (1 - 2 * args.padding))
    scale = min(available / cropped.width, available / cropped.height)
    resized = cropped.resize(
        (max(1, round(cropped.width * scale)), max(1, round(cropped.height * scale))),
        Image.Resampling.LANCZOS,
    )
    canvas = Image.new("RGBA", (args.size, args.size), (0, 0, 0, 0))
    position = ((args.size - resized.width) // 2, (args.size - resized.height) // 2)
    canvas.alpha_composite(resized, position)

    output.parent.mkdir(parents=True, exist_ok=True)
    canvas.save(output, optimize=True)
    print(f"Wrote {output}")
    print(f"Source bounds: {bounds}")
    print(f"Normalized size: {resized.width}x{resized.height} at {position}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())

from __future__ import annotations

import argparse
import json
import os
from pathlib import Path
from typing import Any

from PIL import Image, ImageDraw, ImageFont
from playwright.sync_api import sync_playwright


STATES = (
    ("capture", "capture", "", None),
    ("capture-ai-preview", "capture", "", "ai-preview"),
    ("capture-editor", "capture", "", "editor"),
    ("capture-editor-table", "capture", "", "editor-table"),
    ("search-initial", "search-initial", "", None),
    ("search-results", "search-results", "", None),
    ("detail", "detail", "&note=preview-excel", None),
)

EXPECTED_SIZE = {
    "capture": (800, 500),
    "capture-ai-preview": (800, 500),
    "capture-editor": (800, 500),
    "capture-editor-table": (800, 500),
    "search-initial": (928, 600),
    "search-results": (928, 600),
    "detail": (928, 600),
}


def parse_args() -> argparse.Namespace:
    parser = argparse.ArgumentParser(
        description="Capture Shiyong overlay states and build a visual QA board."
    )
    parser.add_argument("--base-url", default="http://127.0.0.1:1420")
    parser.add_argument("--output", default="work/ui-qa/current")
    parser.add_argument("--browser", choices=("msedge", "chrome"), default="msedge")
    parser.add_argument(
        "--icon-cache",
        default=str(
            Path(os.environ.get("LOCALAPPDATA", ""))
            / "com.shiyong.desktop"
            / "cache"
            / "source-icons.json"
        ),
    )
    parser.add_argument("--strict", action="store_true")
    return parser.parse_args()


def surface_metrics(page: Any, state: str) -> dict[str, Any]:
    return page.locator(".overlay-surface").evaluate(
        """(surface, expected) => {
          const rect = surface.getBoundingClientRect();
          const working = surface.querySelector('.overlay-working-surface')?.getBoundingClientRect();
          const purpose = surface.querySelector('.overlay-purpose-input')?.getBoundingClientRect();
          const table = surface.querySelector('.content-editor table');
          const headerParts = {
            brand: surface.querySelector('.overlay-brand-mark'),
            title: surface.querySelector('.overlay-product-name'),
            dot: surface.querySelector('.overlay-header-dot'),
            sourceIcon: surface.querySelector('.overlay-capture-source-inline .overlay-source-glyph'),
            sourceText: surface.querySelector('.overlay-capture-source-inline .overlay-source-identity-copy strong, .overlay-capture-source-inline .overlay-manual-source'),
          };
          const centerY = (node) => {
            if (!node) return null;
            const box = node.getBoundingClientRect();
            return box.top + box.height / 2;
          };
          const headerCenters = Object.fromEntries(
            Object.entries(headerParts)
              .map(([key, node]) => [key, centerY(node)])
              .filter(([, value]) => value !== null),
          );
          const centerValues = Object.values(headerCenters);
          const headerAlignment = centerValues.length > 1 ? {
            centers: Object.fromEntries(
              Object.entries(headerCenters).map(([key, value]) => [key, Math.round(value * 10) / 10]),
            ),
            centerDelta: Math.round((Math.max(...centerValues) - Math.min(...centerValues)) * 10) / 10,
          } : null;
          const alignmentGroup = (selectors) => {
            const centers = Object.fromEntries(
              Object.entries(selectors)
                .map(([key, selector]) => [key, centerY(surface.querySelector(selector))])
                .filter(([, value]) => value !== null),
            );
            const values = Object.values(centers);
            return values.length > 1 ? {
              centers: Object.fromEntries(
                Object.entries(centers).map(([key, value]) => [key, Math.round(value * 10) / 10]),
              ),
              centerDelta: Math.round((Math.max(...values) - Math.min(...values)) * 10) / 10,
            } : null;
          };
          const pageAlignment = {
            titlebar: alignmentGroup({
              title: '.overlay-search-titlebar h1, .overlay-detail-titlebar .overlay-back-button',
              close: '.overlay-search-dismiss, .overlay-detail-titlebar .overlay-close-button',
            }),
            searchbar: alignmentGroup({
              icon: '.overlay-searchbar > svg',
              input: '.overlay-searchbar input',
              shortcut: '.overlay-searchbar .overlay-shortcut',
            }),
            detailHeader: alignmentGroup({
              title: '.overlay-detail-header h1',
              source: '.overlay-detail-meta',
              action: '.overlay-copy-button',
            }),
          };
          const resultRows = [...surface.querySelectorAll('.overlay-result-row')].map((row) => {
            const icon = row.querySelector('.overlay-source-glyph')?.getBoundingClientRect();
            const copy = row.querySelector('.overlay-result-copy')?.getBoundingClientRect();
            return icon && copy ? {
              iconLeft: Math.round(icon.left * 10) / 10,
              copyLeft: Math.round(copy.left * 10) / 10,
            } : null;
          }).filter(Boolean);
          const resultRowAlignment = resultRows.length > 1 ? {
            iconLeftDelta: Math.round((Math.max(...resultRows.map((row) => row.iconLeft)) - Math.min(...resultRows.map((row) => row.iconLeft))) * 10) / 10,
            copyLeftDelta: Math.round((Math.max(...resultRows.map((row) => row.copyLeft)) - Math.min(...resultRows.map((row) => row.copyLeft))) * 10) / 10,
          } : null;
          const scrollables = [...surface.querySelectorAll('*')]
            .filter((node) => node.scrollHeight > node.clientHeight + 1 || node.scrollWidth > node.clientWidth + 1)
            .map((node) => ({
              className: node.className || node.tagName,
              clientWidth: node.clientWidth,
              clientHeight: node.clientHeight,
              scrollWidth: node.scrollWidth,
              scrollHeight: node.scrollHeight,
            }));
          return {
            state: expected,
            x: Math.round(rect.x),
            y: Math.round(rect.y),
            width: Math.round(rect.width),
            height: Math.round(rect.height),
            fieldHeights: working && purpose ? {
              working: Math.round(working.height),
              purpose: Math.round(purpose.height),
              delta: Math.abs(Math.round(working.height) - Math.round(purpose.height)),
            } : null,
            table: table ? {
              rows: table.rows.length,
              columns: table.rows[0]?.cells.length ?? 0,
              width: Math.round(table.getBoundingClientRect().width),
              visible: table.getBoundingClientRect().width > 0 && table.getBoundingClientRect().height > 0,
            } : null,
            headerAlignment,
            pageAlignment,
            resultRowAlignment,
            scrollables,
          };
        }""",
        state,
    )


def cached_icons(path: Path) -> dict[str, str]:
    if not path.is_file():
        return {}
    try:
        entries = json.loads(path.read_text(encoding="utf-8")).get("entries", [])
    except (OSError, ValueError, AttributeError):
        return {}
    result: dict[str, str] = {}
    for entry in entries:
        name = str(entry.get("display_name", "")).lower()
        data_url = entry.get("icon_data_url")
        if not isinstance(data_url, str) or not data_url.startswith("data:image/"):
            continue
        if "企业微信" in name or "wecom" in name or "wxwork" in name:
            result["wecom"] = data_url
        elif "excel" in name:
            result["excel"] = data_url
        elif "chrome" in name or "edge" in name or "浏览器" in name:
            result["browser"] = data_url
    return result


def inject_cached_icons(page: Any, icons: dict[str, str]) -> None:
    if not icons:
        return
    page.evaluate(
        """(icons) => {
          for (const [kind, source] of Object.entries(icons)) {
            for (const glyph of document.querySelectorAll(`.overlay-source-glyph-${kind}`)) {
              const image = document.createElement('img');
              image.src = source;
              image.alt = '';
              glyph.replaceChildren(image);
            }
          }
        }""",
        icons,
    )


def make_board(output: Path, metrics: list[dict[str, Any]]) -> Path:
    tile_size = (960, 540)
    label_height = 42
    rows = (len(metrics) + 1) // 2
    board = Image.new(
        "RGB",
        (tile_size[0] * 2, (tile_size[1] + label_height) * rows),
        "#111815",
    )
    draw = ImageDraw.Draw(board)
    font = ImageFont.load_default()
    for index, metric in enumerate(metrics):
        row, column = divmod(index, 2)
        x = column * tile_size[0]
        y = row * (tile_size[1] + label_height)
        screenshot = Image.open(output / f"{metric['state']}.png").convert("RGB")
        surface = screenshot.crop(
            (
                metric["x"],
                metric["y"],
                metric["x"] + metric["width"],
                metric["y"] + metric["height"],
            )
        )
        surface.thumbnail((tile_size[0] - 32, tile_size[1] - 24), Image.Resampling.LANCZOS)
        canvas = Image.new("RGB", tile_size, "#202825")
        canvas.paste(
            surface,
            ((tile_size[0] - surface.width) // 2, (tile_size[1] - surface.height) // 2),
        )
        board.paste(canvas, (x, y))
        expected = EXPECTED_SIZE[metric["state"]]
        label = (
            f"{metric['state']}  actual {metric['width']}x{metric['height']}  "
            f"expected {expected[0]}x{expected[1]}"
        )
        draw.text((x + 18, y + tile_size[1] + 13), label, fill="#E8F1ED", font=font)
    board_path = output / "overlay-contact-sheet.png"
    board.save(board_path, optimize=True)
    return board_path


def main() -> int:
    args = parse_args()
    output = Path(args.output).resolve()
    output.mkdir(parents=True, exist_ok=True)
    metrics: list[dict[str, Any]] = []
    icons = cached_icons(Path(args.icon_cache).resolve())

    with sync_playwright() as playwright:
        browser = playwright.chromium.launch(channel=args.browser, headless=True)
        context = browser.new_context(
            viewport={"width": 1920, "height": 1080},
            device_scale_factor=1,
            color_scheme="light",
            reduced_motion="reduce",
        )
        page = context.new_page()
        page.goto(args.base_url, wait_until="domcontentloaded")
        page.evaluate("() => localStorage.removeItem('shiyong.preview.notes.v2')")
        action_errors: list[str] = []
        for state, query_state, extra, action in STATES:
            url = f"{args.base_url}/?surface=overlay&state={query_state}{extra}"
            page.goto(url, wait_until="networkidle")
            page.locator(f'[data-overlay-state="{query_state if query_state != "search-results" else "search-results"}"]').wait_for()
            page.wait_for_timeout(250)
            inject_cached_icons(page, icons)
            if action == "ai-preview":
                page.get_by_role("button", name="使用 AI 优化排版").click()
                page.get_by_text("AI 排版预览已生成，确认后再保存", exact=True).wait_for()
                page.wait_for_timeout(100)
            elif action == "editor":
                page.get_by_role("button", name="人工编辑整理内容").click()
                page.locator(".overlay-working-surface .content-editor").wait_for()
                page.wait_for_timeout(100)
            elif action == "editor-table":
                try:
                    page.get_by_role("button", name="人工编辑整理内容").click()
                    editor = page.locator(".overlay-working-surface .content-editor")
                    editor.wait_for()
                    editable = editor.locator("[contenteditable=true]")
                    editable.click()
                    page.keyboard.press("Control+End")
                    page.keyboard.press("Enter")
                    page.keyboard.type("/表格")
                    page.locator("#bn-suggestion-menu [role=option]").filter(
                        has_text="表格"
                    ).click(timeout=3_000)
                    table = editor.locator("table")
                    table.wait_for(timeout=3_000)
                    first_cell = table.locator("td").first
                    first_cell.click()
                    initial_table = table.evaluate(
                        """(node) => ({
                          rows: node.rows.length,
                          columns: node.rows[0]?.cells.length ?? 0,
                        })"""
                    )
                    if initial_table != {"rows": 2, "columns": 3}:
                        raise RuntimeError(
                            f"expected initial BlockNote table to be 2x3, got {initial_table}"
                        )
                    editor.get_by_role("button", name="末尾增加行").click(
                        timeout=3_000
                    )
                    editor.get_by_role("button", name="末尾增加列").click(
                        timeout=3_000
                    )
                    page.wait_for_function(
                        """() => {
                          const table = document.querySelector('.content-editor table');
                          return table?.rows.length === 3 &&
                            (table.rows[0]?.cells.length ?? 0) === 4;
                        }""",
                        timeout=3_000,
                    )
                except Exception as error:
                    action_errors.append(f"{state}: {type(error).__name__}")
                    page.keyboard.press("Escape")
            page.screenshot(path=output / f"{state}.png", full_page=True)
            metric = surface_metrics(page, state)
            metric["actionError"] = next(
                (message for message in action_errors if message.startswith(f"{state}:")),
                None,
            )
            metrics.append(metric)
        context.close()
        browser.close()

    metrics_path = output / "metrics.json"
    metrics_path.write_text(json.dumps(metrics, ensure_ascii=False, indent=2), encoding="utf-8")
    board_path = make_board(output, metrics)
    print(f"Captured {len(metrics)} states to {output}")
    print(f"Contact sheet: {board_path}")

    mismatches = []
    for metric in metrics:
        expected = EXPECTED_SIZE[metric["state"]]
        if (metric["width"], metric["height"]) != expected:
            mismatches.append(
                f"{metric['state']}: {metric['width']}x{metric['height']} != {expected[0]}x{expected[1]}"
            )
        if metric.get("actionError"):
            mismatches.append(metric["actionError"])
        field_heights = metric.get("fieldHeights")
        if field_heights and field_heights["delta"] > 1:
            mismatches.append(
                f"{metric['state']}: working/purpose height delta is {field_heights['delta']}px"
            )
        if metric["state"] == "capture-editor-table":
            table = metric.get("table")
            if not table or not table["visible"] or table["rows"] < 3 or table["columns"] < 4:
                mismatches.append(
                    f"capture-editor-table: expected BlockNote controls to expand the table to 3x4, got {table}"
                )
        if metric["state"] in {"capture", "capture-ai-preview", "capture-editor", "capture-editor-table"}:
            header_alignment = metric.get("headerAlignment")
            if header_alignment and header_alignment["centerDelta"] > 1.5:
                mismatches.append(
                    f"{metric['state']}: header center delta is {header_alignment['centerDelta']}px"
                )
        for group_name, group in (metric.get("pageAlignment") or {}).items():
            if group and group["centerDelta"] > 2:
                mismatches.append(
                    f"{metric['state']}: {group_name} center delta is {group['centerDelta']}px"
                )
        row_alignment = metric.get("resultRowAlignment")
        if row_alignment and (
            row_alignment["iconLeftDelta"] > 1 or row_alignment["copyLeftDelta"] > 1
        ):
            mismatches.append(
                f"{metric['state']}: result row inset changed "
                f"(icon {row_alignment['iconLeftDelta']}px, copy {row_alignment['copyLeftDelta']}px)"
            )
    if mismatches:
        print("Geometry mismatches:")
        for mismatch in mismatches:
            print(f"  {mismatch}")
        if args.strict:
            return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())

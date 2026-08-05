from __future__ import annotations

import json
from pathlib import Path

from PIL import Image, ImageDraw, ImageFont
from playwright.sync_api import sync_playwright


BASE_URL = "http://127.0.0.1:1431"
OUTPUT = Path("work/ui-qa/motion-sample-r1").resolve()


def main() -> int:
    OUTPUT.mkdir(parents=True, exist_ok=True)
    console_errors: list[str] = []
    metrics: list[dict[str, object]] = []

    with sync_playwright() as playwright:
        browser = playwright.chromium.launch(channel="msedge", headless=True)
        page = browser.new_page(viewport={"width": 1440, "height": 900})
        page.on("console", lambda message: console_errors.append(message.text) if message.type == "error" else None)
        page.goto(BASE_URL, wait_until="networkidle")
        page.locator(".capture-window").wait_for()

        def capture(name: str) -> None:
            page.wait_for_timeout(280)
            page.screenshot(path=OUTPUT / f"{name}.png")
            metrics.append(
                page.evaluate(
                    """name => ({
                      name,
                      viewport: { width: innerWidth, height: innerHeight },
                      overflow: document.documentElement.scrollWidth > innerWidth || document.documentElement.scrollHeight > innerHeight,
                      focused: document.activeElement?.getAttribute('aria-label') || document.activeElement?.textContent?.trim().slice(0, 40) || '',
                      reduced: document.documentElement.hasAttribute('data-reduce-motion')
                    })""",
                    name,
                )
            )

        capture("01-quick-capture")
        page.get_by_role("button", name="AI 排版", exact=True).click()
        page.locator(".formatted-content").wait_for()
        capture("02-ai-format-preview")
        page.locator('[data-mode="manage"]').click()
        page.locator(".smart-command").wait_for()
        page.locator("#direction").fill("整理成清晰的执行步骤")
        page.get_by_role("button", name="生成智能编辑预览", exact=True).click()
        capture("03-management-directed")
        page.locator('[data-mode="quick"]').click()
        page.locator(".source-bar").wait_for()
        page.locator(".demo-controls label").click()
        capture("04-reduced-motion")
        browser.close()

    (OUTPUT / "metrics.json").write_text(
        json.dumps({"states": metrics, "consoleErrors": console_errors}, ensure_ascii=False, indent=2),
        encoding="utf-8",
    )

    tile = (720, 450)
    board = Image.new("RGB", (1440, 940), "#131a17")
    draw = ImageDraw.Draw(board)
    font = ImageFont.load_default()
    for index, metric in enumerate(metrics):
        row, column = divmod(index, 2)
        image = Image.open(OUTPUT / f"{metric['name']}.png").convert("RGB")
        image.thumbnail(tile, Image.Resampling.LANCZOS)
        x, y = column * tile[0], row * 470
        board.paste(image, (x, y))
        draw.text((x + 12, y + 452), str(metric["name"]), fill="#eaf2ee", font=font)
    board.save(OUTPUT / "motion-sample-contact-sheet.png", optimize=True)

    print(json.dumps({"output": str(OUTPUT), "states": len(metrics), "consoleErrors": console_errors}, ensure_ascii=False))
    return 1 if console_errors or any(bool(metric["overflow"]) for metric in metrics) else 0


if __name__ == "__main__":
    raise SystemExit(main())

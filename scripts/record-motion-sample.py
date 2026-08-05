from __future__ import annotations

from pathlib import Path

from playwright.sync_api import sync_playwright


def main() -> int:
    output = Path("work/ui-qa/motion-sample-v2").resolve()
    video_dir = output / ".recording"
    output.mkdir(parents=True, exist_ok=True)
    video_dir.mkdir(parents=True, exist_ok=True)

    with sync_playwright() as playwright:
        browser = playwright.chromium.launch(channel="msedge", headless=True)
        context = browser.new_context(
            viewport={"width": 1440, "height": 900},
            record_video_dir=video_dir,
            record_video_size={"width": 1440, "height": 900},
        )
        page = context.new_page()
        page.goto("http://127.0.0.1:1431", wait_until="networkidle")
        page.locator(".capture-window").wait_for()
        page.wait_for_timeout(800)

        page.get_by_role("button", name="AI 排版", exact=True).click()
        page.locator(".formatted-content").wait_for()
        page.wait_for_timeout(1100)

        page.locator('[data-mode="manage"]').click()
        page.locator(".smart-command").wait_for()
        page.wait_for_timeout(450)
        page.locator("#direction").fill("整理成清晰的执行步骤")
        page.wait_for_timeout(450)
        page.get_by_role("button", name="生成智能编辑预览", exact=True).click()
        page.wait_for_timeout(1000)

        page.locator("#manage-save").click()
        page.wait_for_timeout(1700)
        video = page.video
        context.close()
        if video is None:
            raise RuntimeError("Playwright did not create a video recording")
        video.save_as(output / "shiyong-motion-v2.webm")
        browser.close()

    print(output / "shiyong-motion-v2.webm")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())

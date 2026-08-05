from __future__ import annotations

import argparse
import json
from pathlib import Path
from typing import Any, Callable

from playwright.sync_api import Page, sync_playwright


def parse_args() -> argparse.Namespace:
    parser = argparse.ArgumentParser(description="Profile Shiyong UI runtime states.")
    parser.add_argument("--base-url", default="http://127.0.0.1:1420")
    parser.add_argument("--output", default="work/performance/ui-runtime.json")
    parser.add_argument("--browser", choices=("msedge", "chrome"), default="msedge")
    return parser.parse_args()


def sample(page: Page, session: Any, state: str) -> dict[str, Any]:
    raw = session.send("Performance.getMetrics")["metrics"]
    metrics = {item["name"]: item["value"] for item in raw}
    return {
        "state": state,
        "dom_elements": page.locator("*").count(),
        "js_heap_used_mib": round(metrics.get("JSHeapUsedSize", 0) / 1024 / 1024, 2),
        "js_heap_total_mib": round(metrics.get("JSHeapTotalSize", 0) / 1024 / 1024, 2),
        "documents": int(metrics.get("Documents", 0)),
        "nodes": int(metrics.get("Nodes", 0)),
        "layout_count": int(metrics.get("LayoutCount", 0)),
        "style_recalc_count": int(metrics.get("RecalcStyleCount", 0)),
        "task_duration_ms": round(metrics.get("TaskDuration", 0) * 1000, 2),
    }


def main() -> int:
    args = parse_args()
    output = Path(args.output).resolve()
    output.parent.mkdir(parents=True, exist_ok=True)
    rows: list[dict[str, Any]] = []

    with sync_playwright() as playwright:
        browser = playwright.chromium.launch(channel=args.browser, headless=True)
        context = browser.new_context(viewport={"width": 1440, "height": 900})
        states: list[tuple[str, str, Callable[[Page], None] | None]] = [
            ("overlay-capture", "/?surface=overlay&state=capture", None),
            (
                "overlay-editor",
                "/?surface=overlay&state=capture",
                lambda current: (
                    current.get_by_role("button", name="人工编辑整理内容").click(),
                    current.locator(".content-editor").wait_for(),
                ),
            ),
            ("management-library", "/", None),
            (
                "management-plan",
                "/",
                lambda current: current.get_by_role(
                    "button", name="知识规划", exact=True
                ).click(),
            ),
            (
                "management-graph",
                "/",
                lambda current: (
                    current.get_by_role("button", name="知识规划", exact=True).click(),
                    current.get_by_role("button", name="图谱", exact=True).click(),
                    current.locator(".knowledge-graph").wait_for(),
                ),
            ),
        ]

        for state, path, prepare in states:
            page = context.new_page()
            session = context.new_cdp_session(page)
            session.send("Performance.enable")
            page.goto(f"{args.base_url}{path}", wait_until="networkidle")
            if prepare is not None:
                prepare(page)
            page.wait_for_timeout(250)
            rows.append(sample(page, session, state))
            page.close()

        context.close()
        browser.close()

    output.write_text(json.dumps(rows, ensure_ascii=False, indent=2), encoding="utf-8")
    print(json.dumps(rows, ensure_ascii=False))
    print(f"Profile written to {output}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())

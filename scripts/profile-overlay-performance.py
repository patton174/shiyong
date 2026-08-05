from __future__ import annotations

import argparse
import json
from pathlib import Path
from typing import Any

from playwright.sync_api import sync_playwright


def parse_args() -> argparse.Namespace:
    parser = argparse.ArgumentParser(
        description="Measure Shiyong overlay pointer-selection rendering costs."
    )
    parser.add_argument("--base-url", default="http://127.0.0.1:1421")
    parser.add_argument("--output", default="work/ui-qa/overlay-performance-r1/interaction.json")
    parser.add_argument("--browser", choices=("msedge", "chrome"), default="msedge")
    parser.add_argument("--strict", action="store_true")
    return parser.parse_args()


def cdp_metrics(session: Any) -> dict[str, float]:
    values = session.send("Performance.getMetrics")["metrics"]
    return {metric["name"]: metric["value"] for metric in values}


def main() -> int:
    args = parse_args()
    output = Path(args.output).resolve()
    output.parent.mkdir(parents=True, exist_ok=True)

    with sync_playwright() as playwright:
        browser = playwright.chromium.launch(channel=args.browser, headless=True)
        context = browser.new_context(
            viewport={"width": 1920, "height": 1080},
            device_scale_factor=1,
            reduced_motion="reduce",
        )
        page = context.new_page()
        page.goto(
            f"{args.base_url}/?surface=overlay&state=search-results",
            wait_until="networkidle",
        )
        rows = page.locator(".overlay-result-row")
        rows.first.wait_for()
        page.evaluate(
            """() => {
              window.__shiyongPerf = { longTasks: [], layoutShift: 0 };
              new PerformanceObserver((entries) => {
                for (const entry of entries.getEntries()) {
                  window.__shiyongPerf.longTasks.push(entry.duration);
                }
              }).observe({ type: 'longtask', buffered: true });
              new PerformanceObserver((entries) => {
                for (const entry of entries.getEntries()) {
                  if (!entry.hadRecentInput) window.__shiyongPerf.layoutShift += entry.value;
                }
              }).observe({ type: 'layout-shift', buffered: true });
            }"""
        )

        session = context.new_cdp_session(page)
        session.send("Performance.enable")
        before = cdp_metrics(session)
        row_count = rows.count()
        visits = 0
        for _ in range(5):
            for index in range(row_count):
                box = rows.nth(index).bounding_box()
                if not box:
                    continue
                page.mouse.move(box["x"] + 12, box["y"] + box["height"] / 2)
                page.wait_for_timeout(18)
                visits += 1
        page.wait_for_timeout(180)
        after = cdp_metrics(session)
        observed = page.evaluate("() => window.__shiyongPerf")
        surface = page.locator(".overlay-surface").bounding_box()
        context.close()
        browser.close()

    result = {
        "rowCount": row_count,
        "pointerVisits": visits,
        "surface": surface,
        "longTasks": observed["longTasks"],
        "layoutShift": observed["layoutShift"],
        "metrics": {
            name: after.get(name, 0) - before.get(name, 0)
            for name in (
                "TaskDuration",
                "ScriptDuration",
                "LayoutDuration",
                "RecalcStyleDuration",
                "JSHeapUsedSize",
            )
        },
    }
    output.write_text(json.dumps(result, ensure_ascii=False, indent=2), encoding="utf-8")
    print(json.dumps(result, ensure_ascii=False, indent=2))

    failed = bool(
        observed["longTasks"]
        or observed["layoutShift"] > 0.02
        or result["metrics"]["TaskDuration"] > 0.35
        or result["metrics"]["JSHeapUsedSize"] > 4 * 1024 * 1024
    )
    return 1 if args.strict and failed else 0


if __name__ == "__main__":
    raise SystemExit(main())

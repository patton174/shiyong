from __future__ import annotations

import argparse
import json
from pathlib import Path
from typing import Any, Callable

from PIL import Image, ImageDraw, ImageFont
from playwright.sync_api import Page, TimeoutError as PlaywrightTimeoutError, sync_playwright


TOAST_HIDE_TIMEOUT_MS = 3_000


def parse_args() -> argparse.Namespace:
    parser = argparse.ArgumentParser(
        description="Capture Shiyong management states and build a visual QA board."
    )
    parser.add_argument("--base-url", default="http://127.0.0.1:1421")
    parser.add_argument("--output", default="work/ui-qa/management-current")
    parser.add_argument("--browser", choices=("msedge", "chrome"), default="msedge")
    parser.add_argument("--theme", choices=("light", "dark"), default="light")
    parser.add_argument("--width", type=int, default=1440)
    parser.add_argument("--height", type=int, default=900)
    parser.add_argument(
        "--plan-only",
        action="store_true",
        help="Capture only the knowledge structure and graph states for rapid visual iteration.",
    )
    parser.add_argument("--strict", action="store_true")
    return parser.parse_args()


def reset_preview(page: Page, base_url: str) -> None:
    page.goto(base_url, wait_until="domcontentloaded")
    page.evaluate(
        """() => {
          localStorage.removeItem('shiyong.preview.notes.v2');
          localStorage.removeItem('shiyong.capture.draft.v1');
          localStorage.removeItem('shiyong.preview.general-settings.v1');
          localStorage.removeItem('shiyong.appearance.v1');
        }"""
    )
    page.reload(wait_until="networkidle")
    page.locator(".app-layout").wait_for()


def page_metrics(page: Page, state: str) -> dict[str, Any]:
    return page.evaluate(
        """(state) => {
          const root = document.documentElement;
          const workspace = document.querySelector('.workspace-pane');
          const mainContentSelectors = {
            'library-detail': '.detail-content-grid',
            'content-editor': '.content-editor',
            'ai-edit-preview': '.content-editor',
            'knowledge-plan': '.plan-workbench',
            'knowledge-graph': '.graph-canvas',
            'knowledge-graph-detail': '.graph-canvas',
            'settings-general': '.settings-center-layout',
            'settings-general-menu': '.settings-center-layout',
            'settings-appearance': '.settings-center-layout',
            'settings-theme-dark': '.settings-center-layout',
            'settings-capture': '.settings-center-layout',
            'settings-ai': '.settings-center-layout',
            'settings-data': '.settings-center-layout',
            'settings-about': '.settings-center-layout',
          };
          const mainContentSelector = mainContentSelectors[state] || null;
          const mainContent = mainContentSelector
            ? document.querySelector(mainContentSelector)
            : null;
          const centerY = (node) => {
            if (!node) return null;
            const rect = node.getBoundingClientRect();
            return rect.top + rect.height / 2;
          };
          const alignmentGroup = (selectors) => {
            const centers = Object.fromEntries(
              Object.entries(selectors)
                .map(([key, selector]) => [key, centerY(document.querySelector(selector))])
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
          const leftEdgeGroup = (selector) => {
            const nodes = [...document.querySelectorAll(selector)];
            const values = nodes.map((node) => node.getBoundingClientRect().left);
            return values.length > 1 ? {
              centers: Object.fromEntries(
                values.map((value, index) => [index, Math.round(value * 10) / 10]),
              ),
              centerDelta: Math.round((Math.max(...values) - Math.min(...values)) * 10) / 10,
            } : null;
          };
          const rightEdgeGroup = (selector) => {
            const nodes = [...document.querySelectorAll(selector)];
            const values = nodes.map((node) => node.getBoundingClientRect().right);
            return values.length > 1 ? {
              centers: Object.fromEntries(
                values.map((value, index) => [index, Math.round(value * 10) / 10]),
              ),
              centerDelta: Math.round((Math.max(...values) - Math.min(...values)) * 10) / 10,
            } : null;
          };
          const topEdgeGroup = (selector) => {
            const nodes = [...document.querySelectorAll(selector)];
            const values = nodes.map((node) => node.getBoundingClientRect().top);
            return values.length > 1 ? {
              centers: Object.fromEntries(
                values.map((value, index) => [index, Math.round(value * 10) / 10]),
              ),
              centerDelta: Math.round((Math.max(...values) - Math.min(...values)) * 10) / 10,
            } : null;
          };

          const elementMetrics = (node) => {
            if (!node) return null;
            const rect = node.getBoundingClientRect();
            const workspaceRect = workspace?.getBoundingClientRect();
            const visibleTop = Math.max(rect.top, 0, workspaceRect?.top ?? 0);
            const visibleBottom = Math.min(
              rect.bottom,
              innerHeight,
              workspaceRect?.bottom ?? innerHeight,
            );
            const visibleHeight = Math.max(0, visibleBottom - visibleTop);
            return {
              top: Math.round(rect.top),
              bottom: Math.round(rect.bottom),
              width: Math.round(rect.width),
              height: Math.round(rect.height),
              visibleHeight: Math.round(visibleHeight),
              visibleRatio: rect.height > 0
                ? Number((visibleHeight / rect.height).toFixed(3))
                : 0,
            };
          };
          const backgroundColor = (selector) => {
            const node = document.querySelector(selector);
            return node ? getComputedStyle(node).backgroundColor : null;
          };

          const visible = [...document.querySelectorAll('button, input, textarea, select, summary')]
            .filter((node) => {
              const rect = node.getBoundingClientRect();
              const style = getComputedStyle(node);
              return rect.width > 0 && rect.height > 0 && style.visibility !== 'hidden';
            });
          const clippedControls = visible
            .filter((node) => {
              const rect = node.getBoundingClientRect();
              return rect.left < 0 || rect.right > innerWidth;
            })
            .map((node) => ({
              tag: node.tagName,
              label: node.getAttribute('aria-label') || node.textContent?.trim().slice(0, 60) || '',
            }));
          const workspaceMetrics = workspace
            ? {
                ...elementMetrics(workspace),
                clientHeight: workspace.clientHeight,
                scrollHeight: workspace.scrollHeight,
                scrollTop: workspace.scrollTop,
                internalVerticalOverflow: workspace.scrollHeight > workspace.clientHeight + 1,
              }
            : null;
          const mainContentMetrics = elementMetrics(mainContent);
          const detailPane = document.querySelector('.workspace-pane-detail');
          const detailTitle = detailPane?.querySelector('.detail-title-block h1');
          const detailPaneStyle = detailPane
            ? getComputedStyle(detailPane, '::before')
            : null;
          const detailDividerY = detailPane && detailPaneStyle
            ? Math.round((detailPane.getBoundingClientRect().top + Number.parseFloat(detailPaneStyle.top || '0')) * 10) / 10
            : null;
          const detailTitleTop = detailTitle
            ? Math.round(detailTitle.getBoundingClientRect().top * 10) / 10
            : null;
          const graphMinimumVisibleHeight = state === 'knowledge-graph'
            ? Math.round(Math.max(220, Math.min(320, innerHeight * 0.4)))
            : null;
          const graphFirstViewportInsufficient = graphMinimumVisibleHeight !== null
            && (mainContentMetrics?.visibleHeight ?? 0) < graphMinimumVisibleHeight;
          return {
            state,
            viewport: { width: innerWidth, height: innerHeight },
            document: { width: root.scrollWidth, height: root.scrollHeight },
            horizontalOverflow: root.scrollWidth > innerWidth + 1,
            verticalOverflow: root.scrollHeight > innerHeight + 1,
            clippedControls,
            workspace: workspaceMetrics,
            mainContent: mainContentMetrics
              ? { selector: mainContentSelector, ...mainContentMetrics }
              : null,
            graphMinimumVisibleHeight,
            graphFirstViewportInsufficient,
            detailDividerY,
            detailTitleTop,
            detailTitleBelowDivider: state !== 'library-detail'
              || (detailDividerY !== null && detailTitleTop !== null && detailTitleTop > detailDividerY),
            colorContinuity: {
              settings: !state.startsWith('settings-') || new Set([
                backgroundColor('.settings-category-nav'),
                backgroundColor('.settings-category-content'),
                backgroundColor('.settings-pane'),
              ].filter(Boolean)).size === 1,
              detail: state !== 'library-detail' || new Set([
                backgroundColor('.workspace-pane-detail'),
                backgroundColor('.workspace-pane-detail .detail-header'),
                backgroundColor('.workspace-pane-detail .detail-content-grid'),
              ].filter(Boolean)).size === 1,
            },
            alignment: {
              brand: alignmentGroup({
                mark: '.brand-mark',
                copy: '.brand-copy',
              }),
              pageHeader: alignmentGroup({
                title: '.workspace-header h1',
                action: '.workspace-header .settings-save-state',
              }),
              noteActions: alignmentGroup({
                row: '.note-row-shell',
                actions: '.note-row-actions',
              }),
              planOverview: alignmentGroup({
                row: '.plan-overview-bar',
                metrics: '.plan-overview-bar .management-metrics',
                actions: '.plan-overview-bar .plan-header-actions',
              }),
              settingRow: alignmentGroup({
                icon: '.settings-section .setting-row .setting-row-icon',
                copy: '.settings-section .setting-row .setting-row-copy',
                control: '.settings-section .setting-row .switch-field, .settings-section .setting-row .select-menu',
              }),
              settingIconColumn: leftEdgeGroup(
                '.settings-section:first-of-type .setting-row-icon',
              ),
              detailTitleRow: alignmentGroup({
                title: '.workspace-pane-detail .detail-title-heading h1',
                state: '.workspace-pane-detail .detail-title-heading .ai-state',
                actions: '.workspace-pane-detail .detail-title-heading .detail-actions',
              }),
              detailContentLeftEdge: leftEdgeGroup(
                '.workspace-pane-detail .detail-primary-column > .content-section .section-heading, .workspace-pane-detail .detail-original-reference summary',
              ),
              detailContentRightEdge: rightEdgeGroup(
                '.workspace-pane-detail .detail-primary-column > .content-section .section-heading, .workspace-pane-detail .detail-original-reference summary',
              ),
              editorColumnHeaderTop: topEdgeGroup(
                '.capture-view .edit-purpose-field .field-heading, .capture-view .working-copy-section .editor-section-heading',
              ),
              editorControlTop: topEdgeGroup(
                '.capture-view .edit-purpose-field textarea, .capture-view .working-copy-section .content-editor',
              ),
            },
            editorNodeTypes: [...document.querySelectorAll('.content-editor .bn-block-content')]
              .map((node) => node.getAttribute('data-content-type') || node.tagName.toLowerCase()),
          };
        }""",
        state,
    )


def wait_for_transient_ui(page: Page) -> None:
    toast = page.locator(".toast")
    if toast.count() == 0:
        return
    try:
        toast.first.wait_for(state="hidden", timeout=TOAST_HIDE_TIMEOUT_MS)
    except PlaywrightTimeoutError:
        # QA screenshots should capture the underlying layout, not a stale transient layer.
        toast.evaluate_all("nodes => nodes.forEach((node) => node.remove())")


def reopen_editor_from_seed(page: Page, base_url: str) -> None:
    reset_preview(page, base_url)
    page.locator(".detail-actions").get_by_role(
        "button", name="AI 编辑", exact=True
    ).click()
    page.locator(".content-editor").wait_for()


def verify_select_keyboard(page: Page) -> None:
    trigger = page.get_by_role("combobox", name="关闭主窗口时", exact=True)
    trigger.focus()
    page.keyboard.press("Enter")
    if trigger.get_attribute("aria-expanded") != "true":
        raise RuntimeError("Custom select did not open with Enter")
    page.keyboard.press("ArrowDown")
    page.keyboard.press("Enter")
    if trigger.text_content().strip() != "退出拾用":
        raise RuntimeError("Custom select did not commit the keyboard selection")
    page.keyboard.press("Enter")
    page.keyboard.press("Escape")
    if trigger.get_attribute("aria-expanded") != "false":
        raise RuntimeError("Custom select did not close with Escape")


def capture(
    page: Page,
    output: Path,
    metrics: list[dict[str, Any]],
    state: str,
    prepare: Callable[[Page], None] | None = None,
) -> None:
    if prepare is not None:
        prepare(page)
    page.wait_for_timeout(250)
    wait_for_transient_ui(page)
    page.screenshot(path=output / f"{state}.png", full_page=False)
    metrics.append(page_metrics(page, state))


def make_board(output: Path, metrics: list[dict[str, Any]]) -> Path:
    tile_size = (720, 450)
    label_height = 38
    columns = 2
    rows = (len(metrics) + columns - 1) // columns
    board = Image.new(
        "RGB",
        (tile_size[0] * columns, (tile_size[1] + label_height) * rows),
        "#111815",
    )
    draw = ImageDraw.Draw(board)
    font = ImageFont.load_default()
    for index, metric in enumerate(metrics):
        row, column = divmod(index, columns)
        x = column * tile_size[0]
        y = row * (tile_size[1] + label_height)
        screenshot = Image.open(output / f"{metric['state']}.png").convert("RGB")
        screenshot.thumbnail(tile_size, Image.Resampling.LANCZOS)
        board.paste(screenshot, (x, y))
        overflow = "overflow" if metric["horizontalOverflow"] else "fits"
        visible_height = (metric.get("mainContent") or {}).get("visibleHeight", 0)
        label = (
            f"{metric['state']}  {metric['viewport']['width']}x{metric['viewport']['height']}  "
            f"{overflow}  main:{visible_height}px"
        )
        draw.text((x + 14, y + tile_size[1] + 12), label, fill="#E8F1ED", font=font)
    board_path = output / "management-contact-sheet.png"
    board.save(board_path, optimize=True)
    return board_path


def main() -> int:
    args = parse_args()
    output = Path(args.output).resolve()
    output.mkdir(parents=True, exist_ok=True)
    metrics: list[dict[str, Any]] = []

    with sync_playwright() as playwright:
        browser = playwright.chromium.launch(channel=args.browser, headless=True)
        context = browser.new_context(
            viewport={"width": args.width, "height": args.height},
            device_scale_factor=1,
            color_scheme=args.theme,
            reduced_motion="reduce",
        )
        page = context.new_page()
        reset_preview(page, args.base_url)
        page.evaluate(
            """(theme) => localStorage.setItem(
              'shiyong.appearance.v1',
              JSON.stringify({ theme, overlay_effect: 'frosted', reduce_motion: false }),
            )""",
            args.theme,
        )
        page.reload(wait_until="networkidle")
        page.locator(".app-layout").wait_for()

        if args.plan_only:
            capture(
                page,
                output,
                metrics,
                "knowledge-plan",
                lambda current: current.get_by_role(
                    "button", name="知识规划", exact=True
                ).click(),
            )
            capture(
                page,
                output,
                metrics,
                "knowledge-graph",
                lambda current: (
                    current.get_by_role("button", name="图谱", exact=True).click(),
                    current.locator(".knowledge-graph").wait_for(),
                ),
            )
            capture(
                page,
                output,
                metrics,
                "knowledge-graph-detail",
                lambda current: (
                    current.locator(".semantic-node-card.is-record").first.focus(),
                    current.keyboard.press("Enter"),
                    current.locator(".graph-inspector").wait_for(),
                ),
            )
            context.close()
            browser.close()
        else:

            capture(page, output, metrics, "library-detail")
            capture(
            page,
            output,
            metrics,
            "content-editor",
            lambda current: (
                current.locator(".detail-actions").get_by_role(
                    "button", name="AI 编辑", exact=True
                ).click(),
                current.locator(".content-editor").wait_for(),
            ),
        )
            capture(
            page,
            output,
            metrics,
            "ai-edit-preview",
            lambda current: (
                current.get_by_role(
                    "button", name="整理成步骤", exact=True
                ).click(),
                current.get_by_text(
                    "AI 编辑预览已生成，请确认后保存", exact=True
                ).wait_for(),
            ),
        )
            capture(
            page,
            output,
            metrics,
            "ai-edit-table-preview",
            lambda current: (
                reopen_editor_from_seed(current, args.base_url),
                current.locator("#ai-edit-instruction").fill("提取成表格"),
                current.get_by_role(
                    "button", name="生成预览", exact=True
                ).click(),
                current.get_by_text(
                    "AI 编辑预览已生成，请确认后保存", exact=True
                ).wait_for(),
            ),
        )
            capture(
            page,
            output,
            metrics,
            "ai-edit-code-preview",
            lambda current: (
                reopen_editor_from_seed(current, args.base_url),
                current.locator("#ai-edit-instruction").fill("整理为代码块"),
                current.get_by_role(
                    "button", name="生成预览", exact=True
                ).click(),
                current.get_by_text(
                    "AI 编辑预览已生成，请确认后保存", exact=True
                ).wait_for(),
            ),
        )
            capture(
            page,
            output,
            metrics,
            "knowledge-plan",
            lambda current: current.get_by_role(
                "button", name="知识规划", exact=True
            ).click(),
        )
            capture(
            page,
            output,
            metrics,
            "knowledge-graph",
            lambda current: (
                current.get_by_role("button", name="图谱", exact=True).click(),
                current.locator(".knowledge-graph").wait_for(),
            ),
        )
            capture(
            page,
            output,
            metrics,
            "knowledge-graph-detail",
            lambda current: (
                current.locator(".semantic-node-card.is-record").first.focus(),
                current.keyboard.press("Enter"),
                current.locator(".graph-inspector").wait_for(),
            ),
        )
            capture(
            page,
            output,
            metrics,
            "settings-general",
            lambda current: current.get_by_role(
                "button", name="设置", exact=True
            ).click(),
        )
            capture(
            page,
            output,
            metrics,
            "settings-general-menu",
            lambda current: current.get_by_role(
                "combobox", name="关闭主窗口时", exact=True
            ).click(),
        )
            page.keyboard.press("Escape")
            verify_select_keyboard(page)
            settings_nav = page.locator(".settings-category-nav")
            capture(
            page,
            output,
            metrics,
            "settings-appearance",
            lambda current: settings_nav.get_by_role(
                "button", name="外观", exact=True
            ).click(),
        )
            capture(
            page,
            output,
            metrics,
            "settings-theme-dark",
            lambda current: current.locator(".theme-choice").get_by_text(
                "深色", exact=True
            ).click(),
        )
            page.locator(".theme-choice").get_by_text("跟随系统", exact=True).click()
            capture(
            page,
            output,
            metrics,
            "settings-capture",
            lambda current: settings_nav.get_by_role(
                "button", name="捕捉与快捷键", exact=True
            ).click(),
        )
            capture(
            page,
            output,
            metrics,
            "settings-ai",
            lambda current: settings_nav.get_by_role(
                "button", name="AI 服务", exact=True
            ).click(),
        )
            capture(
            page,
            output,
            metrics,
            "settings-data",
            lambda current: settings_nav.get_by_role(
                "button", name="数据与隐私", exact=True
            ).click(),
        )
            capture(
            page,
            output,
            metrics,
            "settings-about",
            lambda current: settings_nav.get_by_role(
                "button", name="关于", exact=True
            ).click(),
        )
            context.close()
            browser.close()

    metrics_path = output / "metrics.json"
    metrics_path.write_text(
        json.dumps(metrics, ensure_ascii=False, indent=2), encoding="utf-8"
    )
    board_path = make_board(output, metrics)
    print(f"Captured {len(metrics)} management states to {output}")
    print(f"Contact sheet: {board_path}")

    failures = [
        metric
        for metric in metrics
        if metric["horizontalOverflow"]
        or metric["verticalOverflow"]
        or metric["clippedControls"]
        or metric["graphFirstViewportInsufficient"]
        or not metric["detailTitleBelowDivider"]
        or not all(metric["colorContinuity"].values())
    ]
    alignment_failures = [
        metric
        for metric in metrics
        if any(
            group and group["centerDelta"] > 2
            for group in (metric.get("alignment") or {}).values()
        )
    ]
    if alignment_failures:
        print("Alignment failures:")
        for metric in alignment_failures:
            groups = {
                name: value["centerDelta"]
                for name, value in (metric.get("alignment") or {}).items()
                if value
            }
            print(f"  {metric['state']}: {groups}")
        failures.extend(alignment_failures)
    if failures:
        print("Layout failures:")
        for metric in failures:
            print(
                f"  {metric['state']}: horizontalOverflow={metric['horizontalOverflow']} "
                f"verticalOverflow={metric['verticalOverflow']} "
                f"clippedControls={len(metric['clippedControls'])} "
                f"graphFirstViewportInsufficient={metric['graphFirstViewportInsufficient']}"
            )
        if args.strict:
            return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())

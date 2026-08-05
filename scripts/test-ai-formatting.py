import argparse
import json
from pathlib import Path

from playwright.sync_api import sync_playwright


SOURCE_TEXT = '=SUMIFS(销售表[金额], 销售表[产品线], A2, 销售表[订单状态], "已完成", 销售表[月份], $B$1)'


def reset_editor(page, base_url: str) -> None:
    page.goto(base_url, wait_until="networkidle")
    page.evaluate("() => localStorage.removeItem('shiyong.preview.notes.v2')")
    page.reload(wait_until="networkidle")
    page.locator(".app-layout").wait_for()
    page.locator(".detail-actions").get_by_role(
        "button", name="AI 编辑", exact=True
    ).click()
    page.locator(".content-editor").wait_for()


def preview(page, instruction: str) -> dict:
    page.locator("#ai-edit-instruction").fill(instruction)
    page.get_by_role("button", name="生成预览", exact=True).click()
    page.get_by_text("AI 编辑预览已生成，请确认后保存", exact=True).wait_for()
    types = page.locator(".content-editor .bn-block-content").evaluate_all(
        "nodes => nodes.map(node => node.getAttribute('data-content-type'))"
    )
    table = page.locator(".content-editor table")
    table_shape = None
    if table.count() > 0:
        table_shape = table.evaluate(
            "node => ({ rows: node.rows.length, columns: node.rows[0]?.cells.length ?? 0 })"
        )
    return {"instruction": instruction, "node_types": types, "table": table_shape}


def main() -> int:
    parser = argparse.ArgumentParser(description="Verify AI structured formatting and persistence in browser preview")
    parser.add_argument("--base-url", default="http://127.0.0.1:1428")
    parser.add_argument("--output", default="work/ai-qa/formatting-contract.json")
    args = parser.parse_args()

    result = {"base_url": args.base_url, "source_text_preserved": False, "cases": [], "errors": []}
    with sync_playwright() as playwright:
        browser = playwright.chromium.launch(channel="msedge", headless=True)
        context = browser.new_context(viewport={"width": 1440, "height": 900}, reduced_motion="reduce")
        page = context.new_page()
        page.set_default_timeout(8000)

        for instruction, expected in (
            ("", "codeBlock"),
            ("整理成步骤", "numberedListItem"),
            ("提取成表格", "table"),
            ("整理为代码块", "codeBlock"),
        ):
            reset_editor(page, args.base_url)
            case = preview(page, instruction)
            case["expected_node_type"] = expected
            case["passed"] = expected in case["node_types"]
            result["cases"].append(case)
            if not case["passed"]:
                result["errors"].append(
                    f"{instruction}: expected {expected}, got {case['node_types']}"
                )

        reset_editor(page, args.base_url)
        persisted_preview = preview(page, "提取成表格")
        page.get_by_role("button", name="保存到资料库", exact=True).click()
        page.get_by_text("修改已保存", exact=True).wait_for()
        page.locator('.note-row-action[aria-label^="编辑内容"]').first.click()
        page.locator(".content-editor").wait_for()
        persisted_types = page.locator(".content-editor .bn-block-content").evaluate_all(
            "nodes => nodes.map(node => node.getAttribute('data-content-type'))"
        )
        page.locator(".original-reference summary").click()
        original_text = page.locator(".original-reference pre").inner_text()
        result["persistence"] = {
            "preview": persisted_preview,
            "reopened_node_types": persisted_types,
            "reopened_contains_table": "table" in persisted_types,
            "original_text": original_text,
        }
        result["source_text_preserved"] = original_text == SOURCE_TEXT
        if "table" not in persisted_types:
            result["errors"].append(f"保存后重开未恢复 table 节点: {persisted_types}")
        if not result["source_text_preserved"]:
            result["errors"].append("保存后原始捕获内容发生变化")

        context.close()
        browser.close()

    result["passed"] = not result["errors"] and all(case["passed"] for case in result["cases"])
    output = Path(args.output).resolve()
    output.parent.mkdir(parents=True, exist_ok=True)
    output.write_text(json.dumps(result, ensure_ascii=False, indent=2), encoding="utf-8")
    print(json.dumps(result, ensure_ascii=False, indent=2))
    return 0 if result["passed"] else 1


if __name__ == "__main__":
    raise SystemExit(main())

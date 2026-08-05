"""Capture an isolated Shiyong window for visual QA on Windows.

The script launches the production executable with private APPDATA directories,
seeds only synthetic notes, brings the Shiyong window to the foreground, and
captures exactly that window rectangle. It never captures the full desktop.
"""

from __future__ import annotations

import argparse
import ctypes
import json
import os
import shutil
import sqlite3
import subprocess
import sys
import tempfile
import time
import uuid
from ctypes import wintypes
from pathlib import Path

from PIL import Image, ImageGrab


USER32 = ctypes.windll.user32
KERNEL32 = ctypes.windll.kernel32
DWMAPI = ctypes.windll.dwmapi
GDI32 = ctypes.windll.gdi32

DWMWA_EXTENDED_FRAME_BOUNDS = 9
SW_RESTORE = 9
MOUSEEVENTF_LEFTDOWN = 0x0002
MOUSEEVENTF_LEFTUP = 0x0004
PW_RENDERFULLCONTENT = 0x00000002
DIB_RGB_COLORS = 0

USER32.GetWindowDC.argtypes = [wintypes.HWND]
USER32.GetWindowDC.restype = wintypes.HDC
USER32.GetDpiForWindow.argtypes = [wintypes.HWND]
USER32.GetDpiForWindow.restype = wintypes.UINT
USER32.ReleaseDC.argtypes = [wintypes.HWND, wintypes.HDC]
USER32.ReleaseDC.restype = ctypes.c_int
USER32.PrintWindow.argtypes = [wintypes.HWND, wintypes.HDC, wintypes.UINT]
USER32.PrintWindow.restype = wintypes.BOOL
GDI32.CreateCompatibleDC.argtypes = [wintypes.HDC]
GDI32.CreateCompatibleDC.restype = wintypes.HDC
GDI32.CreateCompatibleBitmap.argtypes = [wintypes.HDC, ctypes.c_int, ctypes.c_int]
GDI32.CreateCompatibleBitmap.restype = wintypes.HBITMAP
GDI32.SelectObject.argtypes = [wintypes.HDC, wintypes.HGDIOBJ]
GDI32.SelectObject.restype = wintypes.HGDIOBJ
GDI32.DeleteObject.argtypes = [wintypes.HGDIOBJ]
GDI32.DeleteObject.restype = wintypes.BOOL
GDI32.DeleteDC.argtypes = [wintypes.HDC]
GDI32.DeleteDC.restype = wintypes.BOOL
GDI32.GetDIBits.argtypes = [
    wintypes.HDC,
    wintypes.HBITMAP,
    wintypes.UINT,
    wintypes.UINT,
    ctypes.c_void_p,
    ctypes.c_void_p,
    wintypes.UINT,
]
GDI32.GetDIBits.restype = ctypes.c_int


class BitmapInfoHeader(ctypes.Structure):
    _fields_ = [
        ("size", wintypes.DWORD),
        ("width", wintypes.LONG),
        ("height", wintypes.LONG),
        ("planes", wintypes.WORD),
        ("bit_count", wintypes.WORD),
        ("compression", wintypes.DWORD),
        ("size_image", wintypes.DWORD),
        ("x_pels_per_meter", wintypes.LONG),
        ("y_pels_per_meter", wintypes.LONG),
        ("colors_used", wintypes.DWORD),
        ("colors_important", wintypes.DWORD),
    ]


class BitmapInfo(ctypes.Structure):
    _fields_ = [("header", BitmapInfoHeader), ("colors", wintypes.DWORD * 3)]


class Rect(ctypes.Structure):
    _fields_ = [
        ("left", wintypes.LONG),
        ("top", wintypes.LONG),
        ("right", wintypes.LONG),
        ("bottom", wintypes.LONG),
    ]


def parse_args() -> argparse.Namespace:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--exe", type=Path, required=True, help="Production Shiyong executable")
    parser.add_argument("--output", type=Path, required=True, help="PNG output path")
    parser.add_argument(
        "--view",
        choices=("capture", "library", "plan", "graph", "settings"),
        default="library",
    )
    parser.add_argument("--title", default="拾用")
    parser.add_argument("--wait-seconds", type=float, default=12.0)
    parser.add_argument("--width", type=int, help="Optional QA window width")
    parser.add_argument("--height", type=int, help="Optional QA window height")
    parser.add_argument(
        "--keep-open",
        action="store_true",
        help="Leave the isolated test process open after the screenshot",
    )
    return parser.parse_args()


def enable_dpi_awareness() -> None:
    try:
        ctypes.windll.shcore.SetProcessDpiAwareness(2)
    except (AttributeError, OSError):
        USER32.SetProcessDPIAware()


def window_text(hwnd: int) -> str:
    length = USER32.GetWindowTextLengthW(hwnd)
    if length <= 0:
        return ""
    buffer = ctypes.create_unicode_buffer(length + 1)
    USER32.GetWindowTextW(hwnd, buffer, len(buffer))
    return buffer.value


def window_process_id(hwnd: int) -> int:
    process_id = wintypes.DWORD()
    USER32.GetWindowThreadProcessId(hwnd, ctypes.byref(process_id))
    return int(process_id.value)


def window_rect(hwnd: int) -> Rect:
    rect = Rect()
    result = DWMAPI.DwmGetWindowAttribute(
        hwnd,
        DWMWA_EXTENDED_FRAME_BOUNDS,
        ctypes.byref(rect),
        ctypes.sizeof(rect),
    )
    if result != 0 and not USER32.GetWindowRect(hwnd, ctypes.byref(rect)):
        raise RuntimeError("Could not read the Shiyong window bounds")
    return rect


def window_scale(hwnd: int) -> float:
    dpi = USER32.GetDpiForWindow(hwnd)
    return max(1.0, float(dpi or 96) / 96.0)


def find_window(title: str, process_id: int, deadline: float) -> int:
    enum_callback = ctypes.WINFUNCTYPE(wintypes.BOOL, wintypes.HWND, wintypes.LPARAM)

    while time.monotonic() < deadline:
        candidates: list[tuple[int, int]] = []

        @enum_callback
        def collect(hwnd: int, _lparam: int) -> bool:
            if not USER32.IsWindowVisible(hwnd):
                return True
            if window_process_id(hwnd) != process_id or window_text(hwnd) != title:
                return True
            rect = window_rect(hwnd)
            area = max(0, rect.right - rect.left) * max(0, rect.bottom - rect.top)
            candidates.append((area, hwnd))
            return True

        USER32.EnumWindows(collect, 0)
        if candidates:
            return max(candidates)[1]
        time.sleep(0.1)
    raise TimeoutError(f"Timed out waiting for the {title!r} window")


def bring_to_foreground(hwnd: int) -> None:
    USER32.ShowWindow(hwnd, SW_RESTORE)
    foreground = USER32.GetForegroundWindow()
    current_thread = KERNEL32.GetCurrentThreadId()
    foreground_thread = USER32.GetWindowThreadProcessId(foreground, None) if foreground else 0
    attached = bool(
        foreground_thread
        and foreground_thread != current_thread
        and USER32.AttachThreadInput(current_thread, foreground_thread, True)
    )
    try:
        USER32.BringWindowToTop(hwnd)
        USER32.SetForegroundWindow(hwnd)
        USER32.SetActiveWindow(hwnd)
    finally:
        if attached:
            USER32.AttachThreadInput(current_thread, foreground_thread, False)


def resize_window(hwnd: int, width: int | None, height: int | None) -> None:
    if width is None and height is None:
        return
    rect = window_rect(hwnd)
    target_width = width or (rect.right - rect.left)
    target_height = height or (rect.bottom - rect.top)
    if target_width < 320 or target_height < 480:
        raise ValueError("Visual QA window dimensions are too small")
    if not USER32.MoveWindow(
        hwnd,
        rect.left,
        rect.top,
        target_width,
        target_height,
        True,
    ):
        raise RuntimeError("Could not resize the Shiyong visual QA window")
    time.sleep(0.4)


def click_window_point(rect: Rect, target: tuple[int, int]) -> None:
    previous = wintypes.POINT()
    USER32.GetCursorPos(ctypes.byref(previous))
    try:
        USER32.SetCursorPos(rect.left + target[0], rect.top + target[1])
        USER32.mouse_event(MOUSEEVENTF_LEFTDOWN, 0, 0, 0, 0)
        USER32.mouse_event(MOUSEEVENTF_LEFTUP, 0, 0, 0, 0)
    finally:
        USER32.SetCursorPos(previous.x, previous.y)


def open_view(hwnd: int, rect: Rect, view: str) -> None:
    # The visual-QA build always starts in Library. Click stable sidebar
    # targets for the other views so custom window controls do not affect the
    # keyboard tab order used by this isolated screenshot helper.
    scale = window_scale(hwnd)
    logical_width = (rect.right - rect.left) / scale
    compact_sidebar = logical_width <= 900
    targets = (
        {
            "capture": (45, 103),
            "plan": (45, 213),
            "graph": (45, 213),
            "settings": (45, 256),
        }
        if compact_sidebar
        else {
            "capture": (100, 102),
            "plan": (100, 234),
            "graph": (100, 234),
            "settings": (100, 278),
        }
    )
    target = targets.get(view)
    if target is None:
        return
    click_window_point(
        rect,
        (round(target[0] * scale), round(target[1] * scale)),
    )
    if view == "graph":
        time.sleep(0.8)
        graph_target = (
            int((rect.right - rect.left) * 0.74)
            if compact_sidebar
            else round(345 * scale),
            round(286 * scale),
        )
        click_window_point(rect, graph_target)


def clear_keyboard_focus(rect: Rect) -> None:
    previous = wintypes.POINT()
    USER32.GetCursorPos(ctypes.byref(previous))
    try:
        x = rect.left + int((rect.right - rect.left) * 0.82)
        y = rect.top + int((rect.bottom - rect.top) * 0.82)
        USER32.SetCursorPos(x, y)
        USER32.mouse_event(MOUSEEVENTF_LEFTDOWN, 0, 0, 0, 0)
        USER32.mouse_event(MOUSEEVENTF_LEFTUP, 0, 0, 0, 0)
    finally:
        USER32.SetCursorPos(previous.x, previous.y)


def capture_window(hwnd: int, rect: Rect) -> Image.Image:
    width = rect.right - rect.left
    height = rect.bottom - rect.top
    window_dc = USER32.GetWindowDC(hwnd)
    if not window_dc:
        raise RuntimeError("Could not acquire the Shiyong window device context")
    memory_dc = GDI32.CreateCompatibleDC(window_dc)
    bitmap = GDI32.CreateCompatibleBitmap(window_dc, width, height)
    previous = GDI32.SelectObject(memory_dc, bitmap)
    try:
        rendered = USER32.PrintWindow(hwnd, memory_dc, PW_RENDERFULLCONTENT)
        if not rendered:
            raise RuntimeError("PrintWindow did not render the Shiyong window")
        info = BitmapInfo()
        info.header.size = ctypes.sizeof(BitmapInfoHeader)
        info.header.width = width
        info.header.height = -height
        info.header.planes = 1
        info.header.bit_count = 32
        buffer = ctypes.create_string_buffer(width * height * 4)
        rows = GDI32.GetDIBits(
            memory_dc,
            bitmap,
            0,
            height,
            buffer,
            ctypes.byref(info),
            DIB_RGB_COLORS,
        )
        if rows != height:
            raise RuntimeError("Could not read the rendered Shiyong window pixels")
        image = Image.frombuffer("RGB", (width, height), buffer, "raw", "BGRX", 0, 1).copy()
        low, high = image.convert("L").getextrema()
        if high - low < 8:
            raise RuntimeError("PrintWindow returned a blank image")
        return image
    finally:
        if previous:
            GDI32.SelectObject(memory_dc, previous)
        if bitmap:
            GDI32.DeleteObject(bitmap)
        if memory_dc:
            GDI32.DeleteDC(memory_dc)
        USER32.ReleaseDC(hwnd, window_dc)


def visual_qa_webview_directory() -> Path:
    local_data = Path(os.environ["LOCALAPPDATA"]).resolve()
    root = (local_data / "main").resolve()
    target = (root / "shiyong-visual-qa").resolve()
    if target.parent != root or target.name != "shiyong-visual-qa":
        raise RuntimeError(f"Unsafe visual QA webview directory: {target}")
    return target


def seed_database(app_data: Path) -> tuple[Path, list[str]]:
    app_data.mkdir(parents=True, exist_ok=True)
    database = app_data / "shiyong.db"
    connection = sqlite3.connect(database)
    try:
        connection.executescript(
            """
            CREATE TABLE notes (
                id TEXT PRIMARY KEY NOT NULL,
                original_text TEXT NOT NULL,
                purpose TEXT NOT NULL,
                ai_summary TEXT,
                ai_tags TEXT NOT NULL DEFAULT '[]',
                ai_status TEXT NOT NULL,
                source_app TEXT,
                source_title TEXT,
                source_url TEXT,
                created_at TEXT NOT NULL,
                updated_at TEXT NOT NULL
            );
            CREATE INDEX idx_notes_created_at ON notes(created_at DESC);
            PRAGMA user_version = 1;
            """
        )
        note_ids = [str(uuid.uuid4()) for _ in range(3)]
        fixtures = [
            (
                note_ids[0],
                '=XLOOKUP(A2, 客户表!A:A, 客户表!D:D, "未分类")',
                "给月报补全客户所属行业",
                "通过客户编号从客户表返回行业，未匹配时显示未分类。",
                '["Excel", "月报", "客户"]',
                "completed",
                "Microsoft Excel",
                "月度经营数据.xlsx",
                None,
                "2026-07-26T02:18:00+00:00",
                "2026-07-26T02:18:00+00:00",
            ),
            (
                note_ids[1],
                "SELECT customer_id, SUM(amount) AS revenue\nFROM orders\nWHERE paid_at >= date('now', 'start of month')\nGROUP BY customer_id;",
                "查询本月已支付订单的客户收入",
                None,
                '["SQL", "收入"]',
                "not_configured",
                "DataGrip",
                "monthly-revenue.sql",
                None,
                "2026-07-25T07:42:00+00:00",
                "2026-07-25T07:42:00+00:00",
            ),
            (
                note_ids[2],
                "退款申请需要在订单完成后的 30 个自然日内提交，并附上付款凭证。",
                "回复客户关于退款时限的问题",
                "退款窗口为订单完成后 30 个自然日，申请时需要付款凭证。",
                '["退款", "客服"]',
                "completed",
                "Microsoft Edge",
                "售后服务规范",
                None,
                "2026-07-23T03:26:00+00:00",
                "2026-07-23T03:26:00+00:00",
            ),
        ]
        connection.executemany(
            """
            INSERT INTO notes (
                id, original_text, purpose, ai_summary, ai_tags, ai_status,
                source_app, source_title, source_url, created_at, updated_at
            ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
            """,
            fixtures,
        )
        connection.commit()
    finally:
        connection.close()
    return database, note_ids


def seed_knowledge_plan(database: Path, note_ids: list[str], deadline: float) -> None:
    analysis_id = str(uuid.uuid4())
    spreadsheet_id = str(uuid.uuid4())
    formula_id = str(uuid.uuid4())
    database_id = str(uuid.uuid4())
    query_id = str(uuid.uuid4())
    operations_id = str(uuid.uuid4())
    aftersales_id = str(uuid.uuid4())
    refund_id = str(uuid.uuid4())
    record_ids = [str(uuid.uuid4()) for _ in range(4)]
    plan = {
        "schema_version": 1,
        "roots": [
            {
                "id": analysis_id,
                "title": "数据分析",
                "description": "数据整理、查询与报表分析知识。",
                "record_ids": [],
                "children": [
                    {
                        "id": spreadsheet_id,
                        "title": "表格处理",
                        "description": "电子表格清洗、计算与查找。",
                        "record_ids": [],
                        "children": [
                            {
                                "id": formula_id,
                                "title": "函数公式",
                                "description": "可复用的表格函数与公式。",
                                "record_ids": [record_ids[0]],
                                "children": [],
                            }
                        ],
                    },
                    {
                        "id": database_id,
                        "title": "数据库",
                        "description": "数据库查询与数据提取。",
                        "record_ids": [],
                        "children": [
                            {
                                "id": query_id,
                                "title": "聚合查询",
                                "description": "统计口径与聚合查询语句。",
                                "record_ids": [record_ids[1]],
                                "children": [],
                            }
                        ],
                    },
                ],
            },
            {
                "id": operations_id,
                "title": "客户运营",
                "description": "客户服务流程与业务规范。",
                "record_ids": [],
                "children": [
                    {
                        "id": aftersales_id,
                        "title": "售后服务",
                        "description": "售后咨询与申请处理。",
                        "record_ids": [],
                        "children": [
                            {
                                "id": refund_id,
                                "title": "退款规则",
                                "description": "退款时限、材料与办理规则。",
                                "record_ids": record_ids[2:],
                                "children": [],
                            }
                        ],
                    }
                ],
            },
        ],
    }
    placements = [
        {
            "path": [analysis_id, spreadsheet_id, formula_id],
            "node_id": formula_id,
            "reason": "表格查找公式",
        },
        {
            "path": [analysis_id, database_id, query_id],
            "node_id": query_id,
            "reason": "收入聚合查询",
        },
        {
            "path": [operations_id, aftersales_id, refund_id],
            "node_id": refund_id,
            "reason": "退款申请时限",
        },
        {
            "path": [operations_id, aftersales_id, refund_id],
            "node_id": refund_id,
            "reason": "退款申请材料",
        },
    ]
    structured_records = [
        (
            record_ids[0],
            note_ids[0],
            "XLOOKUP 客户行业映射",
            "按客户编号查找所属行业，未匹配时返回“未分类”。",
            "formula",
            {"function": "XLOOKUP", "fallback": "未分类", "lookup_key": "客户编号"},
            ["Excel", "XLOOKUP", "客户行业"],
            placements[0],
        ),
        (
            record_ids[1],
            note_ids[1],
            "本月客户收入聚合",
            "筛选本月已支付订单，并按客户汇总收入。",
            "query",
            {
                "table": "orders",
                "group_by": ["customer_id"],
                "metric": {"name": "revenue", "expression": "SUM(amount)"},
            },
            ["SQL", "收入", "月度统计"],
            placements[1],
        ),
        (
            record_ids[2],
            note_ids[2],
            "退款申请时限",
            "退款申请需要在订单完成后的 30 个自然日内提交。",
            "policy",
            {"deadline": {"value": 30, "unit": "自然日", "starts_from": "订单完成"}},
            ["退款", "时限", "售后"],
            placements[2],
        ),
        (
            record_ids[3],
            note_ids[2],
            "退款所需材料",
            "提交退款申请时需要附上付款凭证。",
            "requirement",
            {"required_documents": ["付款凭证"]},
            ["退款", "申请材料", "付款凭证"],
            placements[3],
        ),
    ]

    while time.monotonic() < deadline:
        try:
            connection = sqlite3.connect(database, timeout=1)
            try:
                version = connection.execute("PRAGMA user_version").fetchone()[0]
                if version < 4:
                    raise sqlite3.OperationalError("waiting for schema migration")
                connection.execute(
                    """
                    INSERT INTO knowledge_plans (plan_key, plan_json, updated_at)
                    VALUES ('default', ?, ?)
                    ON CONFLICT(plan_key) DO UPDATE SET plan_json = excluded.plan_json,
                        updated_at = excluded.updated_at
                    """,
                    (json.dumps(plan, ensure_ascii=False), "2026-07-27T02:00:00+00:00"),
                )
                connection.executemany(
                    """
                    INSERT INTO knowledge_records (
                        id, source_note_id, title, content, record_type,
                        fields_json, tags_json, placement_json, created_at, updated_at
                    ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
                    """,
                    [
                        (
                            record_id,
                            source_note_id,
                            title,
                            content,
                            record_type,
                            json.dumps(fields, ensure_ascii=False),
                            json.dumps(tags, ensure_ascii=False),
                            json.dumps(placement, ensure_ascii=False),
                            "2026-07-27T02:00:00+00:00",
                            "2026-07-27T02:00:00+00:00",
                        )
                        for (
                            record_id,
                            source_note_id,
                            title,
                            content,
                            record_type,
                            fields,
                            tags,
                            placement,
                        ) in structured_records
                    ],
                )
                connection.execute("UPDATE notes SET placement_json = NULL")
                connection.commit()
                return
            finally:
                connection.close()
        except sqlite3.OperationalError:
            time.sleep(0.1)
    raise TimeoutError("Timed out waiting to seed the visual-QA knowledge plan")


def main() -> int:
    args = parse_args()
    executable = args.exe.resolve(strict=True)
    output = args.output.resolve()
    output.parent.mkdir(parents=True, exist_ok=True)

    qa_root = output.parent / ".visual-qa-data"
    qa_root.mkdir(parents=True, exist_ok=True)
    session = Path(tempfile.mkdtemp(prefix="session-", dir=qa_root))
    roaming = session / "Roaming"
    local = session / "Local"
    roaming.mkdir(parents=True)
    local.mkdir(parents=True)
    database, note_ids = seed_database(roaming / "com.shiyong.desktop")
    webview_data = visual_qa_webview_directory()
    shutil.rmtree(webview_data, ignore_errors=True)

    environment = os.environ.copy()
    environment["APPDATA"] = str(roaming)
    environment["LOCALAPPDATA"] = str(local)
    environment["SHIYONG_VISUAL_QA"] = "1"
    environment["SHIYONG_VISUAL_QA_DATA_DIR"] = str(roaming / "com.shiyong.desktop")
    process = subprocess.Popen([str(executable)], env=environment)

    try:
        deadline = time.monotonic() + args.wait_seconds
        hwnd = find_window(args.title, process.pid, deadline)
        bring_to_foreground(hwnd)
        resize_window(hwnd, args.width, args.height)
        time.sleep(1.5)
        if args.view in {"plan", "graph"}:
            seed_knowledge_plan(database, note_ids, deadline)
        if args.view != "library":
            open_view(hwnd, window_rect(hwnd), args.view)
            time.sleep(0.8)
            bring_to_foreground(hwnd)
            clear_keyboard_focus(window_rect(hwnd))
            time.sleep(0.2)

        rect = window_rect(hwnd)
        bbox = (rect.left, rect.top, rect.right, rect.bottom)
        if rect.right <= rect.left or rect.bottom <= rect.top:
            raise RuntimeError(f"Invalid window bounds: {bbox}")
        try:
            image = capture_window(hwnd, rect)
            capture_method = "print_window"
        except RuntimeError:
            image = ImageGrab.grab(bbox=bbox, all_screens=True)
            capture_method = "screen_fallback"
        image.save(output, format="PNG")
        print(
            json.dumps(
                {
                    "output": str(output),
                    "view": args.view,
                    "process_id": process.pid,
                    "window": bbox,
                    "size": image.size,
                    "capture_method": capture_method,
                    "isolated_data": str(session),
                },
                ensure_ascii=False,
            )
        )
        return 0
    finally:
        if not args.keep_open and process.poll() is None:
            process.terminate()
            try:
                process.wait(timeout=5)
            except subprocess.TimeoutExpired:
                process.kill()
                process.wait(timeout=5)
        shutil.rmtree(webview_data, ignore_errors=True)


if __name__ == "__main__":
    if sys.platform != "win32":
        raise SystemExit("This visual QA helper only supports Windows")
    enable_dpi_awareness()
    raise SystemExit(main())

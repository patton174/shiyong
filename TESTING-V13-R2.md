# Shiyong V13-R2 Test Guide

## Build

Run `target\\V13-R2\\shiyong-desktop.exe`.

The folder intentionally contains both executables:

- `shiyong-desktop.exe`: the Tauri desktop application.
- `shiyong-ia2-helper.exe`: the isolated Windows accessibility helper.

The desktop executable also has an embedded helper fallback, so the capture
path remains available if a portable copy is moved without the second file.

## Enterprise WeChat capture

1. Open a normal text conversation or document in Enterprise WeChat.
2. Drag across a non-sensitive text fragment.
3. Release the mouse and wait for the Shiyong capture overlay.
4. Confirm the source row shows the green Enterprise WeChat icon and `企业微信`.
5. Save the note, then use `Ctrl+Shift+Space` to search for it.

The capture order is UI Automation, IA2/OCR, then the controlled-copy
compatibility fallback. Clipboard access is not used unless the accessibility
providers cannot return text.

## Diagnostics

Logs are written to:

`%APPDATA%\\com.shiyong.desktop\\logs\\shiyong.log`

For a successful Enterprise WeChat capture, look for `capture_selection` and a
method of `uia`, `ia2`, `ocr`, or `controlled_copy`. If accessibility and the
compatibility fallback are both attempted, the failure diagnostic backend is
`mixed` rather than `ia2_helper_unavailable`.

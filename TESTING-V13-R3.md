# Shiyong V13-R3 Test Guide

Run `target\\V13-R3\\shiyong-desktop.exe`.

V13-R3 resolves the source application's real Windows icon from the selected
window process executable. The icon is encoded as a small PNG and cached
locally in:

`%APPDATA%\\com.shiyong.desktop\\source-icons.json`

The cache is keyed by the normalized executable path and invalidated when the
executable size or modified time changes. The executable path is used only by
the local icon service; it is not sent to AI, saved in note text, or written to
diagnostic logs.

## Enterprise WeChat

1. Open a text conversation or document in Enterprise WeChat.
2. Select text and release the mouse.
3. Open the Shiyong capture overlay.
4. Confirm the source row shows the native Enterprise WeChat icon.
5. Capture another selection from Enterprise WeChat and confirm the icon
   appears immediately from the local cache.
6. Open search with `Ctrl+Shift+Space`; recent results and detail preview
   should reuse the cached native icon.

If Windows does not expose an icon for a process, Shiyong uses the familiar
generic application glyph as a visible fallback.

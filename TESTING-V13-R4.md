# Shiyong V13-R4 Test Guide

V13-R4 fixes native icon extraction for Enterprise WeChat packages that do not
return an icon through the first Windows Shell query. It now falls back to
`ExtractIconExW` before showing the generic glyph.

Start `target\\V13-R4\\shiyong-desktop.exe` after closing any older Shiyong
process. Select text in Enterprise WeChat and open the capture overlay. The
source row should show the native Enterprise WeChat icon. The icon is cached in
`%APPDATA%\\com.shiyong.desktop\\source-icons.json` and reused by subsequent
captures and search results.

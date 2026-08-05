# Shiyong V13 Overlay Test Guide

## Before testing

1. Exit every older Shiyong process from the system tray or Task Manager.
2. Start `target\V13-R1\shiyong-desktop.exe`.
3. Keep at least one work application open behind Shiyong, such as Notepad,
   WeCom, a browser, or Excel.

## Search overlay

1. Press `Ctrl+Shift+Space`. The overlay should cover only the monitor under
   the pointer; the management window must not be brought to the foreground.
2. Type a query, use Up/Down to change the selected result, and press Enter to
   open the full detail view.
3. Press Escape once to return from detail to results, then Escape again to
   dismiss the overlay.
4. Press `Ctrl+Tab` to switch between search and capture without opening the
   management window.

## Capture overlay

1. Select text in a supported application and click the Shiyong selection
   chip, or press `Ctrl+Alt+Space`.
2. Confirm that the exact selected text and source application are shown.
3. Enter its future use and press `Ctrl+Enter`. The overlay should close after
   the local save succeeds; AI enrichment continues in the background.
4. In an unsupported control, trigger capture again. The same overlay should
   allow manual paste/input instead of redirecting to the management window.
5. Toggle privacy mode and verify that its state remains after reopening.

## Window and accessibility checks

- Repeat search on each monitor, including monitors positioned left of the
  primary display or using a different DPI scale.
- Check `1366x768`, `1920x1080`, and `2560x1440` where available.
- Verify keyboard focus is always visible and Windows high contrast remains
  readable.
- Alt+F4, Escape, and backdrop click must hide the overlay rather than exit the
  background application.

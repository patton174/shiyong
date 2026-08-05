# 拾用 V9-R1 测试说明

## 启动

1. 先从旧版拾用左下角退出按钮完全退出旧进程。
2. 保持 `shiyong-desktop.exe` 与 `shiyong-ia2-helper.exe` 在同一目录。
3. 双击 `shiyong-desktop.exe`。

## 本轮重点

- 新建记录页不再显示资料列表，默认窗口高度下无需滚动即可保存。
- 资料库保留“导航、记录列表、详情”三层结构，并优化搜索、选中态、归纳和标签排版。
- 企业微信受控复制会等待 24ms 稳定窗口后再恢复原剪贴板，减少分阶段写入导致的偶发失败。
- 日志将剪贴板恢复问题细分为：`copy_restore_busy`、`copy_restore_superseded`、`copy_restore_write_failed`。

## 建议验证

1. 在记事本连续划词 10 次，确认标签出现速度、文本准确性和界面响应。
2. 在企业微信连续划词 10 次，确认捕获文本准确，并检查操作前后的剪贴板内容没有变化。
3. 使用 `Ctrl+Shift+Space` 唤起资料库，搜索用途、原文和标签。
4. 新建一条记录，关闭再打开拾用，确认记录和未保存草稿都正常。

## 文件校验

- `shiyong-desktop.exe`
  - SHA-256: `8E089C5F0CECAD5219F96D8903791009A392D9DF1DD0EB478CA9B916D96E425F`
- `shiyong-ia2-helper.exe`
  - SHA-256: `3864D04AD1EDCF5418454B4B6E9CB2F76F01427FE47EE45DFC4D101C432DDE1E`

## 360 提示

本次本地 `cargo test` 生成的 `target/debug/deps/shiyong_capture_windows-*.exe` 被 360 启发式识别为 `Trojan.Generic` 并拦截。该测试程序组合使用了全局鼠标 Hook、UI Automation、`SendInput` 和剪贴板恢复等底层能力，容易触发启发式规则。不要给调试测试文件添加信任。

如果 360 对交付目录中的正式 `shiyong-desktop.exe` 或 `shiyong-ia2-helper.exe` 也告警，请先不要运行或添加信任，保留告警截图并核对上面的 SHA-256。

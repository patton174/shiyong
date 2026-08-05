# 拾用 V11-R1 测试说明

## 启动

1. 从旧版左下角退出按钮完全退出旧进程。
2. 保持 `shiyong-desktop.exe` 与 `shiyong-ia2-helper.exe` 在同一目录。
3. 双击 `shiyong-desktop.exe`。

## 本轮修复

- 文本模型与 Embedding 已完全解耦。
- 只有文本模型时，不再要求填写 Embedding 模型和维度，也不会调用 `/embeddings`。
- 无 Embedding 时，AI 仍会完成摘要、标签和多层知识规划；召回自动使用 SQLite FTS5 与既有标题树。
- Embedding 变成独立可选服务，可配置不同地址、模型、维度和独立 DPAPI 加密密钥。
- 旧版把 Embedding 写在文本模型配置中的 JSON 会自动兼容，并在下次保存时转换为新结构。
- “测试连接”会先验证文本模型；仅在开启 Embedding 时才额外验证 Embedding 服务。
- 更换服务地址但没有输入新密钥时会清除旧密钥，避免凭据被发送到新的服务地址。

## 文本模型模式验证

1. 打开“AI 设置”，填写文本模型地址、模型名称和 API Key。
2. 保持“语义召回”关闭。
3. 点击“测试连接”，应提示：文本模型可用，未配置 Embedding，将使用 FTS5 召回。
4. 保存配置并启用 AI。
5. 新建一条测试资料，确认资料先立即保存到本地，随后完成归纳和知识规划。
6. 检查模型服务日志：该流程只能出现文本生成请求，不应出现 `/embeddings` 请求。
7. 打开“知识规划”，确认资料进入现有标题或创建合理的新层级。

## 可选 Embedding 模式验证

1. 打开“语义召回”开关。
2. 填写独立 Embedding 服务地址、模型和实际维度。
3. 两个服务地址相同时可复用文本模型密钥；不同地址需要填写独立密钥，或使用本地免密服务。
4. 点击“测试连接”，应分别验证文本模型和 Embedding 服务。
5. 保存后到“知识规划”执行“重建语义索引”。

## 已完成的自动验证

- `cargo fmt --all --check`
- `cargo check --workspace`
- `cargo clippy --workspace --all-targets -- -D warnings`
- `npm run typecheck`
- `npm run build`
- `npm run tauri -- build --no-bundle -v`
- 隔离 APPDATA、合成资料、生产 EXE 启动、SQLite v1 → v2 迁移及无边框窗口截图

当前没有用户的真实模型地址和凭据，因此没有声称真实模型请求已通过；请使用设置页的“测试连接”验证。

## 文件校验

- `shiyong-desktop.exe`
  - SHA-256: `7EAB989BE85252E19C1702F49583BE2D55184BEC623C5E3A8744BC4E4B138A0A`
- `shiyong-ia2-helper.exe`
  - SHA-256: `909EEE253A3471362E3CEAC3A2F78CC0B639C7CF463216ACD9DB13E8D40A22BA`

## 360 提示

不要为了运行未签名的调试测试程序而添加信任。本轮没有运行会生成捕获测试 EXE 的
`cargo test`。若正式 EXE 告警，请先核对上述 SHA-256 并保留告警截图，不要直接放行。

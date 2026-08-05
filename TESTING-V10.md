# 拾用 V10 测试说明

## 启动

1. 从旧版左下角退出按钮完全退出旧进程。
2. 保持 `shiyong-desktop.exe` 与 `shiyong-ia2-helper.exe` 在同一目录。
3. 双击 `shiyong-desktop.exe`。

## 本轮重点

- 移除原生 Windows 标题栏；拖动区域及最小化、最大化、关闭按钮已整合到页面顶部。
- 默认进入资料库管理页，快速记录仍从左侧主按钮进入。
- 新增知识规划页：递归知识树、一个标题多条资料、JSON 预览、本地语义索引重建。
- 新增 AI 设置页：OpenAI-compatible 地址、生成/Embedding 模型、维度、召回参数和连接测试。
- API Key 不进入普通配置 JSON；桌面端使用当前 Windows 用户的 DPAPI 加密后保存。
- 资料先保存到本地，再异步归纳；AI 或网络失败不会删除原文。
- FTS5 与静态链接的 sqlite-vec 0.1.9 进行混合召回，减少重复或近似标题。

## 建议验证

1. 检查窗口顶部：不应再出现原生应用图标和标题栏；页面内三个窗口按钮应可用。
2. 拖动页面顶部空白区移动窗口；双击该区域最大化或还原。
3. 在资料库搜索原文、用途和标签，并编辑一条现有记录。
4. 打开 AI 设置，先用测试服务验证连接。启用远程服务前请确认测试资料允许发送到该服务。
5. 保存 API Key 后重新打开 AI 设置，页面只应显示“已保存密钥”，不能回显原值。
6. 启用 AI 后新建资料，确认资料立即出现在本地，并依次显示等待、处理中和完成或失败状态。
7. 打开知识规划，确认资料可归到现有多层标题；近似标题应优先复用而不是重复创建。
8. 修改 Embedding 模型或维度后，按页面提示重建语义索引。
9. 继续按 V9 方案验证记事本和企业微信划词捕获，不应因管理台改版而退化。

## 已完成的自动验证

- `cargo fmt --all --check`
- `cargo check --workspace`
- `cargo clippy --workspace --all-targets -- -D warnings`
- `npm run typecheck`
- `npm run build`
- `npm run tauri -- build --no-bundle -v`
- 隔离 APPDATA、合成资料、生产 EXE 启动、v1 → v2 迁移、sqlite-vec 加载及窗口级截图

未配置真实模型凭据，因此本轮没有声称真实第三方 AI 请求已通过；请先用“测试连接”验证你的服务。

## 文件校验

- `shiyong-desktop.exe`
  - SHA-256: `07DD44A80E527D4D55FBC32A59FFA9A8A336B986628040CA1FF82C031604FF71`
- `shiyong-ia2-helper.exe`
  - SHA-256: `D337B80DB03779A34F2F1ED1700CCF84BC51ED298A1AB283E91FB5B3736943F6`

## 360 提示

不要为了运行未签名的调试测试程序而添加信任。本轮没有运行会生成捕获测试 EXE 的
`cargo test`；正式交付文件仍请先核对上述 SHA-256。若 360 对正式 EXE 告警，先保留
截图并停止运行，不要直接放行。

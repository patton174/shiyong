# GitHub 发布与升级方案

## 当前阶段

关于页已经支持以下入口：

- 读取公开 GitHub Releases 元数据，比较当前版本和最新稳定版本。
- 打开项目主页、发布说明与下载页、GitHub Wiki 帮助中心、Issues 问题反馈。
- 未配置仓库时明确显示“等待 CI 配置”，不会请求未知地址，也不会上传本地资料。

构建时通过 `VITE_SHIYONG_GITHUB_REPOSITORY` 注入仓库坐标，例如
`owner/shiyong`。该变量不包含密钥，适合由 GitHub Actions 从
`GITHUB_REPOSITORY` 传入。

## 正式自动升级

正式安装升级采用 Tauri 官方 updater，而不是直接下载并替换 DLL：

1. 生成并长期保管 Tauri updater 私钥；公钥只写入应用配置，私钥只放在 GitHub Actions Secret。
2. Windows Release 同时生成 MSI、`.sig` 和静态 `latest.json`。
3. 将 `latest.json`、MSI 更新包和签名文件作为同一个 GitHub Release 的资产发布。
4. 应用通过固定的 GitHub Release endpoint 检查更新，下载前校验签名，安装完成后再重启。
5. ZIP 便携版不做进程内覆盖，继续使用“打开下载页”方式，避免运行中的 launcher/runtime DLL 被替换。

Tauri updater 要求更新资产带签名，静态 JSON 至少包含版本、平台 URL 和签名。当前项目的分层 launcher/runtime 包需要先在 CI 中验证 MSI 更新后仍能正确加载 DLL，再开启自动安装开关。

## CI 改造项

- 增加 `TAURI_SIGNING_PRIVATE_KEY` 与可选密码 Secret。
- 给发布 Job 保持 `contents: write`，使用版本标签 `vMAJOR.MINOR.PATCH`。
- 生成 `latest.json` 时只引用签名的 Windows x64 资产。
- 发布前继续执行 MSI 安装/卸载冒烟测试，并增加“升级旧版本到新版本”的回归测试。
- Release 使用 draft -> 上传资产 -> 发布的顺序，避免用户看到缺少签名文件的半成品。

## 安全边界

- 版本检查只发送仓库坐标和标准 GitHub 请求头，不发送笔记、剪贴板、AI 配置或路径。
- 外链出口只允许 `https://github.com/`，由 Rust 调用系统默认浏览器。
- 不把 GitHub Token 放入客户端；公开 Releases 不需要客户端 Token。

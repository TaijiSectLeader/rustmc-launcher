# MC Weather Launcher 0.9.8

## 微软正版登录改为系统公共浏览器

- 默认登录不再打开启动器内嵌 WebView，改为系统默认浏览器 + 一次性设备码：
  - 启动器显示 `microsoft.com/link` 和一次性代码，并自动复制代码；
  - 在浏览器输入代码并完成微软授权后，启动器自动轮询并保存账号。
- 默认使用微软官方 Minecraft 公共客户端的 v1 Live Connect 设备码接口，授权页显示 “Minecraft”，不显示 HMCL 等第三方启动器名称。
- 修复 v1 设备码登录的 Xbox Live `RpsTicket`：官方 v1 令牌必须使用原始值，不能加 `d=` 前缀，否则会返回 401。
- 设备码轮询对 v1 使用短 `grant_type=device_code`，对自定义 Azure 应用使用标准 URN。
- 自定义 Azure Client ID 仍使用系统浏览器 + 本机回调自动返回，不会回退到内嵌窗口。
- 令牌续期按账号保存的 Client ID 选择 v1 Live Connect 或 v2 Azure AD 端点，旧 HMCL 账号仍可继续续期。

## 验证

- `cargo clippy --all-targets -- -D warnings` 通过。
- `cargo test -- --skip e2e`：127 passed / 0 failed / 7 ignored。
- `node --check frontend/js/app.js` 通过。
- Linux 实机确认：微软正版页点击登录后显示 `microsoft.com/link` 与一次性代码，系统默认浏览器自动打开微软代码页，未打开内嵌窗口。

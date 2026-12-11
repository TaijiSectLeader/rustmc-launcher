# MC Weather Launcher v0.9.1

本次是微软正版登录的修复版本。

## 修复

- 修复登录微软账号时，授权完成后在「兑换微软令牌」阶段报
  `server_error：The request could not be completed` 的问题。
- 官方 Minecraft 登录请求已对齐微软官方启动器：授权入口改为消费者 v2
  入口 `login.microsoftonline.com/consumers/oauth2/v2.0/authorize`（再转到
  Live Connect），加入 PKCE（`code_challenge` / `code_verifier`）以及 Live
  Connect 兼容参数，并在授权码兑换请求中补上 `scope`。
- 兑换失败时，错误提示会附带 HTTP 状态码和微软 `correlation_id`，
  方便区分账号/参数问题与微软服务端临时异常。

## 说明

- 本次没有改动服务器、下载、实例管理等其他功能。
- Windows / macOS 产物仍未签名；没有可用证书，SmartScreen /
  Gatekeeper 会提示。

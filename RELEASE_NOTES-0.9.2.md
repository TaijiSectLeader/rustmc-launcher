# MC Weather Launcher v0.9.2

本次修复 v0.9.1 引入的微软登录 PKCE 参数不匹配问题。

## 修复

- 修复兑换微软令牌时报
  `invalid_grant：The provided 'code_verifier' input value does not match the original 'code_challenge'`。
- 原因：微软官方 Minecraft 公共客户端（`00000000402b5328`）是旧版
  Live Connect 应用，服务端不接受 PKCE；v0.9.1 在授权 URL 里发了
  `code_challenge`，兑换时又发了另一个校验值，被微软判定不匹配。
- v0.9.2 对官方 Minecraft 登录链路移除 `code_challenge` / `code_verifier`，
  保留 `state` 校验，并在授权码兑换时继续携带 `scope`。
- 自定义 Azure Client ID 的登录仍使用 PKCE，不受影响。

## 说明

- 本次没有改动服务器、下载、实例管理等其他功能。
- Windows / macOS 产物仍未签名；没有可用证书，SmartScreen /
  Gatekeeper 会提示。

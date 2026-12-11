# MC Weather Launcher v0.8.3

本次更新补齐微软正版账号的皮肤与披风管理。

## 新增与修复

- 账号管理里的微软账号新增「皮肤/披风」按钮。
- 皮肤页支持上传 64×64 或 64×32 的 PNG，选择 Classic / Slim 模型，预览当前皮肤，或恢复默认皮肤。
- 披风页读取账号已拥有的披风，可装备、切换或卸下；当前披风会标记为「当前装备」。
- 上传皮肤或恢复默认后立即清理本地头像缓存，账号列表和启动页头像马上刷新。
- 第三方外置登录与离线账号不会调用官方接口：外置登录提示到认证服务器管理，离线账号保持默认头像。
- macOS 已在实机完成启动与基础操作验证；没有 Apple 开发者证书，dmg 保持未签名 / 未公证。

## 验证

- `cargo test -- --skip e2e`：113 passed / 0 failed / 7 ignored。
- `cargo clippy --all-targets -- -D warnings`：通过。
- `node --check frontend/js/app.js`：通过。
- 新增 5 个单元测试：PNG 尺寸校验、非 PNG 拒绝、Data URL 解码、Classic/Slim 归一化、档案中活动皮肤与披风解析。

## 仍然未做

- Fabric / Quilt + OptiFine 的 OptiFabric 兼容层接入。
- 服务器一键开服与 `server.properties` 可视化编辑。
- 子进程日志实时转发。
- Windows / macOS 产物签名：当前没有可用证书，SmartScreen 与 Gatekeeper 会提示。

# v0.2.4 实测证据

测试对象：`dist/MC Weather Launcher_0.2.4_amd64.AppImage`（Linux x86_64，release 构建）
测试环境：Linux VM + Xvnc（AppImage 使用 `--appimage-extract-and-run`）

## 实例内容管理

1. `00-v0.2.4启动页.png`：标题栏版本为 v0.2.4，本地整合包实例在列表首位。
2. `01-实例管理-内容日志设置.png`：每个实例行都有「管理内容 / 日志 / 实例设置」，外部实例也可进入。
3. `02-内容管理-六个页签.png`：模组、资源包、光影、存档、日志、崩溃报告六个页签。
4. `03-日志列表.png`：1.20.1 Forge 实例读取到 `debug.log`、`latest.log` 与多个 `.log.gz`，时间按本地格式显示。
5. `04-日志阅读器.png`：点击「查看」可阅读完整日志，等宽字体、保留换行、可滚动。

## 本地整合包

6. `05-本地整合包-系统文件选择器.png`：点「安装本地整合包」打开系统文件选择器，过滤 `.mrpack` / `.zip`。
7. `06-本地整合包-安装完成并刷新列表.png`：安装完成 679.8 MB / 679.8 MB，新实例立即出现在启动页并自动选中。

## 微软登录品牌

8. `07-微软登录-官方客户端ID说明.png`：默认使用微软官方 Minecraft 公共客户端，界面说明授权页显示 Minecraft；设备码入口不再显示。
9. `08-微软登录页-显示Minecraft.png`：内嵌授权页显示 “Sign in to continue to Minecraft.” 与 MINECRAFT 标志，不再出现 HMCL。
10. `09-关闭登录窗口-立即返回.png`：点登录窗口右上角关闭后，启动器立即提示「登录窗口已关闭，请重新发起」，约 1 秒内返回，不再等待 15 分钟超时。

## 自动化检查

- `cargo test`：67 passed / 0 failed / 13 ignored
- `cargo clippy --all-targets -- -D warnings`：通过
- `node --check frontend/js/app.js`：通过
- release 构建：`tauri build --bundles deb appimage`，deb 14.50 MiB，AppImage 88.76 MiB

## 已知限制

- 微软登录全链路需要真实正版账号完成一次授权；本轮已验证到官方授权页品牌与关闭窗口回收，未使用真实账号完成 code → token → Xbox → Minecraft。
- 本地整合包支持 Modrinth `.mrpack` 与 CurseForge `.zip`；HMCL 自建整合包格式仍会明确拒绝。

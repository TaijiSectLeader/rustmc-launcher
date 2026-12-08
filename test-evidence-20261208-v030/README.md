# v0.3.0 界面与功能证据

测试环境：Linux 云主机（Xvnc 1920x1080），应用窗口 980x660，版本 0.3.0。

## 截图

- `00-v0.3.0启动页.png`：启动页标题为 v0.3.0；未弹出更新提示（当前最新 Release 仍是 v0.2.5，版本更高时不打扰）。
- `01-实例设置-Java内存.png`：实例设置新增“实例 Java 路径”“实例内存”，按物理内存显示推荐区间（本机约 4GB，建议 512–1536MB），并提供“使用推荐”。
- `02-启动前模组预检.png`：在 Forge 实例放入两个伪造 Fabric 模组后启动，预检列出 3 个错误：Sodium 重复安装、两个 jar 为 Fabric 模组装入 Forge 实例；文件列表定位正确。
- `03-启动失败诊断.png`：写入包含 `UnsupportedClassVersionError` 的 `latest.log` 后点击“诊断最近日志”，弹出“Java 版本不匹配：该版本需要 Java 17”，并展示日志证据。
- `04-更新提示-v0.3.0.png`：用 v0.2.4 启动 AppImage，启动后自动检查 GitHub Release，提示发现 v0.3.0；点击“更新并重启”后，目标 AppImage 被替换为 GitHub 最新资产（文件大小/时间戳变化），验证下载与替换链路。
- `05-AppImage运行-无更新提示.png`：发布后用 v0.3.0 的 GitHub Release AppImage 启动，标题为 v0.3.0，且已是最新版时不再弹出更新提示。

> 本机测试环境没有可用的 FUSE，更新脚本替换文件后直接重启 AppImage 会失败；日常桌面 Linux 有 FUSE 时不受影响。

## 自动化验证

```bash
cargo test --manifest-path src-tauri/Cargo.toml -- --skip e2e
# 81 passed; 0 failed; 7 ignored

cargo clippy --manifest-path src-tauri/Cargo.toml --all-targets -- -D warnings
# 通过

node --check frontend/js/app.js
# 通过
```

## 说明

- 预检只提示，不强制阻止启动；用户可选择“取消”或“仍然启动”。
- 诊断在游戏异常退出（非 0）后自动弹出；正常退出不打扰。
- 镜像下载默认优先 BMCLAPI，缺失或校验不一致自动回退官方源；BMCLAPI 的 `/assets/indexes/<id>.json` 当前返回 404，因此资源索引会走官方地址。

# v0.2.3 实测证据

日期：2026-12-07（Asia/Shanghai）

## 验证环境

- Linux VM（Ubuntu 22.04），Xvnc :99.0 1920x1080
- 构建：`cargo build --release --features custom-protocol`
- AppImage：`/tmp/mc-weather-launcher-0.2.3.AppImage`（0.2.3 本地包）
- 已有测试实例：26.4-rc-1 Fabric/Vanilla、26.3 Fabric、1.20.1 Forge、1.21.11 Quilt 等

## 截图与结论

1. `01-下载页-HMCL分类.png`：分类为游戏/整合包/模组/资源包/光影/世界，不再有独立加载器分类。
2. `02-游戏安装弹窗-原版.png`：游戏条目进入安装向导，默认原版。
3. `03-游戏安装弹窗-Fabric.png`：选择 Fabric 后列出 255 个版本，默认 0.20.1（稳定），可选测试版。
4. `04-模组搜索-默认实例版本.png`：选中 1.20.1 Forge 实例后，内容搜索的游戏版本自动为 1.20.1，结果只显示该版本可用的模组。
5. `05-模组搜索-清空版本.png`：清空游戏版本后显示全部版本结果（Sodium 等）。
6. `06-模组版本-通道与前置.png`：JEI 版本列表显示正式/测试通道、匹配当前实例、前置 MezzConfig，以及“下载到本地/安装到实例”双入口。
7. `07-加载器安装-完整资源进度.png`：加载器安装阶段正在补齐 assets（5256/5404，616.2/624.9 MB），不是等到首次启动。
8. `08-加载器安装完成.png`：安装完成，任务栏显示 624.9/624.9 MB，实例已加入启动页。
9. `09-AppImage-0.2.3启动.png`：v0.2.3 AppImage 实际启动，标题栏显示 v0.2.3。

## 额外校验

- 安装完成后实例目录存在 `.provisioned`：
  `/home/user/.config/mcweather-launcher/versions/26.4-rc-1-fabric-0.20.1/.provisioned`
- `node --check frontend/js/app.js` 通过。
- `cargo test --release` 通过（66 passed）。
- `cargo clippy --all-targets --release -- -D warnings` 通过。

## 启动器自更新实测

- 用 v0.2.2 AppImage 配 `MC_WEATHER_CURRENT_VERSION=0.2.2` 启动，GitHub latest 为 v0.2.3，弹窗正确显示更新说明（`10-v0.2.2启动-发现v0.2.3更新.png`）。
- 点击「更新并重启」后，v0.2.2 AppImage 被覆盖为 v0.2.3；文件 SHA-256 从 `96df6378...` 变为 `dc3f4402...`，与新包一致；进程重启后标题栏为 v0.2.3。
- 正常启动 v0.2.3（不注入旧版本环境变量）不弹更新提示（`11-v0.2.3启动-无更新提示.png`）。

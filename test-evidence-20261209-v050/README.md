# v0.5.0 背景系统测试证据（2026-12-09）

## 测试范围

- 44 张背景图全部转换为 1280×720 WebP，目录 `frontend/assets/bg`，共 3.6MB。
- 11 类天气：晴天、阴天、雨天、雪天、沙尘暴、霜冻、雷暴、暴风雪、冰雹、大风、大雾。
- 4 个时段：早上、中午、下午、晚上。
- 后端天气分类、降水/风速纠错与前端手动选择、自动天气、保存设置链路。

## 自动检查

| 检查 | 结果 |
| --- | --- |
| `cargo test -- --skip e2e` | 87 passed / 0 failed / 7 ignored |
| `cargo clippy --all-targets -- -D warnings` | 通过 |
| `node --check frontend/js/app.js` | 通过 |
| 44 个 WebP 尺寸检查 | 全部 1280×720，无缺失 |

## 界面实测

测试环境：Xvnc `:99.0` + Tauri debug 0.5.0，`WEBKIT_DISABLE_COMPOSITING_MODE=1`。

1. `01-晴天中午-启动页.png`：把天气手动设为晴天，系统时间调为中午，启动页背景为 `sunny_noon.webp`，标题为 `MC 天气启动器 v0.5.0`。
2. `02-晴天中午-设置页11类天气.png`：设置页显示 11 类天气下拉；说明文字为“共 11 类天气 × 早上/中午/下午/晚上 4 个时段”。
3. `03-手动选雪天-保存成功.png`：把天气下拉改为“雪天”并点击“保存设置”，背景立即从晴天中午切换为 `snowy_noon.webp`，出现“设置已保存”提示。
4. `04-阴天早上-启动页.png` ~ `06-阴天晚上-启动页.png`：自动天气返回 `cloudy` 时，分别用 `TZ` 模拟早上、下午、晚上，启动页依次加载 `cloudy_morning/afternoon/night.webp`。
5. `bg-contact-sheet.png`：44 张背景全量接触表，按 11 类 × 4 时段排列，用于逐张核对题材与时段。
6. `07-正式AppImage无FUSE运行.png`：下载 GitHub Actions 正式发布的 v0.5.0 AppImage，在无 FUSE 环境以 `APPIMAGE_EXTRACT_AND_RUN=1` 启动，标题栏为 v0.5.0，界面与背景正常。
7. `08-v0.4检测到v0.5更新.png`：运行 v0.4.0 AppImage，自动检查 GitHub Releases 后弹出“发现新版本 v0.5.0”，弹窗内显示 v0.5.0 更新说明，证明旧版自更新入口能识别新版本。

## 说明

- 自动天气实测返回 `Beijing · 阴`，后端 kind 为 `cloudy`。
- 手动选择晴天/雪天均能立即换图，保存后重启仍保持；测试结束后已把配置恢复为 `auto`。
- 原生 `<select>` 弹出层在 Xvnc/WebKit 无合成模式下渲染为黑块，但键盘 Home/方向键/Enter 选择有效，不影响实际逻辑；这是测试环境的显示限制。

# v0.4.0 验证证据

测试环境：Linux x86_64（Xvnc 1920x1080，无 FUSE），构建产物为 `MC.Weather.Launcher_0.4.0_amd64.AppImage` 与本地 release 二进制。

## 截图

- `00-v0.4.0启动页.png`：标题栏显示 v0.4.0，启动页与实例列表正常。
- `01-导出整合包弹窗.png`：实例「1.20.1 forge 47.4.5」的导出弹窗，说明 `.mrpack`、默认打包内容和可选的 saves。
- `02-导出完成.png`：真实点击“选择位置并导出”，通过系统保存对话框写入 `/tmp/mc-test-exports/ui-export-final.mrpack`，任务栏提示 6 个文件、2 KB。
- `03-AppImage无FUSE运行.png`：以 `APPIMAGE_EXTRACT_AND_RUN=1` 启动 AppImage，标题栏 v0.4.0，证明无 FUSE 环境可运行新版。
- `04-实例管理导出入口.png`：实例管理每行均有「导出整合包」按钮。

## 导出包检查

`ui-export-final.mrpack` 共 6 个文件：

```text
modrinth.index.json
overrides/config/export-test.toml
overrides/config/fml.toml
overrides/config/forge-client.toml
overrides/mods/export-test.jar
overrides/options.txt
```

清单关键字段：

```json
{
  "formatVersion": 1,
  "game": "minecraft",
  "versionId": "1.0.0",
  "name": "1.20.1 forge 47.4.5",
  "files": [],
  "dependencies": {
    "minecraft": "1.20.1",
    "forge": "47.4.5"
  }
}
```

默认不包含 `saves`、`logs`、崩溃报告和截图；勾选“同时包含存档 saves”后会加入 `overrides/saves/...`。HMCL 3.17.3 的 jar 内包含 `org.jackhuang.hmcl.modpack.modrinth.ModrinthModpackProvider` 与 `ModrinthModpackExportTask`，使用同一个 `modrinth.index.json` 入口；本次按该结构导出，未在 HMCL 图形界面完成实际导入点击（HMCL 首次启动自动进入了下载向导）。

## 自动检查

```text
cargo test -- --skip e2e
test result: ok. 85 passed; 0 failed; 7 ignored

cargo clippy --all-targets -- -D warnings
Finished `dev` profile ... (无 warning)

node --check frontend/js/app.js
通过
```

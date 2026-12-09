# MC 天气启动器 v0.4.0

这次更新补齐实例的“导出”方向，并修复 Linux AppImage 自更新在无 FUSE 环境中的重启问题。

## 整合包导出

- 实例管理和启动页新增「导出整合包」，直接导出为 Modrinth `.mrpack`。
- 清单写入 Minecraft 版本与 Forge / Fabric / Quilt / NeoForge 加载器版本，导入方会自动安装对应环境。
- 模组、`config`、`defaultconfigs`、KubeJS、脚本、资源包、光影和 `options.txt` 放入 `overrides/`，不依赖平台的 project/file ID。
- 默认不包含日志、崩溃报告、截图和存档；勾选“同时包含存档”后才会把 `saves` 打进包内。
- 导出包可被 HMCL、Prism Launcher、Modrinth App 等支持 `.mrpack` 的启动器导入。

## 自更新

- 启动器每次打开都会从 GitHub Releases 检查最新版本：有新版才弹出更新说明，已是最新版不提示。
- 点击“更新并重启”会下载对应平台安装包，替换当前文件后自动重启。
- Linux AppImage 更新脚本在替换文件后统一使用 `APPIMAGE_EXTRACT_AND_RUN=1` 重新启动。
- 没有 FUSE 的 Linux（容器、部分 Kali 精简环境）更新后不会出现“文件已替换但窗口不再出现”的情况；有 FUSE 时只是多解压一次，功能不变。

## 验证

- `cargo test -- --skip e2e`：85 passed / 0 failed / 7 ignored。
- `cargo clippy --all-targets -- -D warnings`：通过。
- 新增导出清单与 zip 内容单测，覆盖 Forge/Fabric 依赖映射、默认排除存档与日志、勾选存档后的打包结果。

## 兼容性

- 版本号：0.4.0
- 平台：Windows x64、Linux x86_64、macOS Apple Silicon / Intel
- 升级方式：启动器启动时自动检查 GitHub Releases；有新版才提示，可直接下载并替换安装。

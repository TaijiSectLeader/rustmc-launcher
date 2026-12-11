# MC Weather Launcher v0.8.2

本次更新补齐 MultiMC / PrismLauncher 与 HMCL 整合包里的 OptiFine 组合安装。

## 新增与修复

- **Forge + OptiFine 整合包**：先按包内声明的 Forge 版本建立实例，解压完 `mods`、`config` 等覆盖文件后，再把 OptiFine 补丁 jar 放进 `mods`。这样包内自带的 OptiFine 不会和安装器生成的版本重复加载。
- **原版 + OptiFine 整合包**：走 OptiFine 自己的 `launchwrapper` profile，实例加载器显示为 OptiFine，可直接启动。
- **版本号归一化**：`1.20.1_HD_U_I6`、`1.20.1-HD_U_I6` 会统一成 `HD_U_I6`，与 BMCLAPI 的下载路径一致。
- **HMCL patches 识别**：Forge 放在 `libraries`、OptiFine 放在 `patches` 的包也能正确读出组合，不再只扫描 `libraries`。
- **明确拒绝不支持的组合**：Fabric / Quilt + OptiFine 会提示需要 OptiFabric；NeoForge + OptiFine 会说明没有可用组合，不会装出一个启动必崩的实例。

## 验证

- `cargo test -- --skip e2e`：108 passed / 0 failed / 7 ignored。
- `cargo clippy --all-targets -- -D warnings`：通过。
- 新增 4 个解析测试：Forge + OptiFine 接受、纯 OptiFine 接受、Fabric + OptiFine 拒绝、版本前缀归一化。
- 真实启动验证：Forge 47.2.19 + OptiFine HD U I6 实例运行 75 秒未退出，日志出现 `OptiFineTransformationService` 与 `OptiFine ZIP file: .../mods/OptiFine-1.20.1_HD_U_I6.jar`，确认 Forge 从 `mods` 加载了补丁 jar。

## 仍然未做

- Fabric / Quilt + OptiFine 的 OptiFabric 兼容层接入（未确认可用的 Modrinth 项目）。
- macOS 实机验证与签名；Windows / macOS 产物仍未签名。
- 皮肤与披风、服务器一键开服、`server.properties` 可视化、子进程日志实时转发。

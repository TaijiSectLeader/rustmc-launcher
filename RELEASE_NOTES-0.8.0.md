# MC Weather Launcher v0.8.0

这一版补上了加载器矩阵里最后缺的 OptiFine，并清理了 README 中已经过时的加载器说明。

## 主要更新

- **OptiFine 查询与安装**：安装向导和加载器页都加入了 OptiFine；选择 Minecraft 版本后，会自动列出 BMCLAPI 提供的稳定版与预览版。
- **与官方安装器同一条链路**：下载 OptiFine 安装器后，调用它自带的 `optifine.Patcher`，用原版客户端 jar 生成补丁库；再提取安装器内的 `launchwrapper-of`，写入 `launchwrapper + --tweakClass optifine.OptiFineTweaker` 的实例 profile。
- **装完即可启动**：安装阶段一次补齐依赖库、资源和本地补丁库，首次启动不再临时下载；OptiFine 实例会正常出现在启动页与实例列表。
- **BMCLAPI 限流处理**：OptiFine 安装器改为单线程下载；遇到 429 自动退避重试，避免短时并发把安装卡死。
- **文档清理**：删除 README 中“Forge / NeoForge / LiteLoader 安装器尚未接入”的过时说明；这三者从 0.2.0 起就已支持。Windows 实机验证结果也补进了文档。

## 验证

- `cargo test -- --skip e2e` 通过；新增 `optifine_version_parts_split_stable_and_preview`。
- 新增并实际运行 `e2e_install_optifine`：查询 1.20.1 的 OptiFine 版本 → 下载安装器 → 打补丁 → 依赖供给 → classpath 校验通过。
- 新增并实际运行 `e2e_launch_optifine`：1.20.1 + OptiFine HD U I6 启动 60 秒仍在运行，日志确认 `OptiFineTweaker` 接管并输出 `OptiFine ZIP file: .../OptiFine-1.20.1_HD_U_I6.jar`，没有 classpath 缺失错误。
- `cargo clippy --all-targets -- -D warnings` 与 `node --check frontend/js/app.js` 通过。
- Linux GUI 实测：安装向导选择 OptiFine，正确列出 14 个版本并默认稳定版 HD U I6；安装任务完成 735.6 MB，实例出现在启动页；点击启动后 Java 进程正常拉起，日志确认 `OptiFineTweaker` 注入并进入 Minecraft 客户端主类。

## 已知限制

- 只支持单独安装 OptiFine；整合包里“Forge/Fabric + OptiFine”的组合安装仍未合并处理，这类包会明确提示暂不支持。
- OptiFine 预览版也能查询和安装，但预览版本身可能不稳定；默认选稳定版。
- Windows 已做启动、登录与基础操作验证；macOS 仍只有 CI 构建结果，未在真机点过。
- Windows / macOS 产物仍未签名，SmartScreen 和 Gatekeeper 会提示。

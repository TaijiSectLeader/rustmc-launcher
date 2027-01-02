# MC Weather Launcher v0.15.9 更新说明

## 服务器支持导入并管理外部已有目录

1. 打开「服务器」页，点击左侧「导入」（没有服务器时也可以点中间的「导入已有服务器目录」），选择 HMCL、手动搭建或其它启动器已经在用的 Minecraft 服务器目录。
2. 启动器会扫描目录并弹出导入预览，自动识别并允许手动修改：
   - 服务端类型：原版 / Paper（含 Spigot、Purpur 等）/ Fabric / Forge / NeoForge / Quilt / 自定义 jar；
   - Minecraft 版本、加载器版本、端口、最大玩家数、正版验证；
   - 目录根部的候选服务端 jar（优先识别启动脚本 `start.sh` / `start.bat` 里引用的 jar），Forge / NeoForge 检测到 `libraries` 里的 `unix_args.txt` / `win_args.txt` 时按加载器参数文件启动；
   - `eula.txt` 是否已同意；若尚未同意，可在导入弹窗里直接勾选同意（写入该目录的 `eula.txt`），也可以稍后在「服务器设置」里同意。
3. 导入采用**原地管理**：不复制文件、不覆盖 `world` / `mods` / `plugins` / `server.properties`，之后在启动器里启动、停止、看控制台、改设置、管理模组/插件与玩家、做备份、播放全服音乐都直接作用于这个原目录。
4. 启动器自己的 `server.json` 与备份保存在启动器数据目录 `servers/<id>/` 下，不会往外部服务器目录写入 `server.json` 或创建 `backups/`；备份自动排除根目录的服务端 jar、日志和启动器生成目录。
5. 外部服务器在列表中显示「外部」标记，详情页显示「外部目录 · 原地管理」，删除按钮变为「移出」：确认后只移除启动器里的登记信息和本机备份，**不会删除外部目录中的任何文件**，之后可以重新导入。
6. 同一外部目录不会被重复登记；如果外部目录里有现成的 Forge / NeoForge 老版本（没有 `libraries` 参数文件）或任意服务端 jar，也能退回直接 `-jar` 启动。

## 兼容性与细节

- `ServerInstance` 新增可选 `external_dir` 字段，旧版 `server.json` 没有该字段时仍按原来的 `servers/<id>/` 管理。
- 服务器数据目录与元数据目录拆分：`server_meta_dir(id)` 始终指向启动器数据目录，`server_dir(id)` 对外部实例解析到原目录；所有现有服务器命令（启停、日志、配置、玩家、文件、备份、全服音乐、AI 修复）自动适配。
- 修复外部目录服务端 jar 名称不是 `server.jar` 时备份把大 jar 一起打包的问题：根目录下所有 `.jar` 均不进入备份。
- 新增单元测试覆盖 Paper 目录识别、Forge 参数文件识别、脚本引用 jar 优先、版本号提取。

## 验证

- `cargo test`：234 通过，0 失败；`cargo clippy --all-targets -- -D warnings` 通过；`node --check frontend/js/app.js` 通过。
- Xvfb 实机验证：导入测试 Paper 目录 → 列表显示「外部」和「原地管理」→ 启动服务器（工作目录和参数均指向外部目录、日志写到外部 `logs/latest.log`）→ 创建备份（备份保存在启动器目录且不包含服务端 jar）→ 点击「移出」并确认，外部目录所有文件保持完整、登记记录已移除。

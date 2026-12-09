# MC 天气启动器 v0.6.0

这次更新补齐内容管理的两块核心短板：**本地模组/资源包批量导入**，以及 **MultiMC / PrismLauncher、HMCL 自建整合包** 的解析和拖拽安装。

## 内容管理

- 模组页支持把本地 `.jar` 直接拖进内容管理窗口，支持一次拖入多个文件。
- 资源包 / 光影页支持拖入 `.zip`，同样支持多文件。
- 新增「导入文件」按钮，走系统文件选择器多选；选择器不可用时回退为手动输入绝对路径。
- 导入前校验扩展名、同名文件、源目录；单个文件失败不会中断整批，结果逐条提示。
- 同名文件不会静默覆盖；目标目录已有 `name` 或 `name.disabled` 时返回「同名文件已存在」。
- 模组列表新增 checkbox、全选 / 取消全选、批量启用、批量禁用、批量删除；每行仍保留单个操作按钮。
- 资源包 / 光影 / 存档支持多选批量删除；日志和崩溃报告不提供本地导入。

## 整合包

- 本地整合包支持拖拽安装：把 `.mrpack`、CurseForge `.zip`、MultiMC / PrismLauncher `.zip`、HMCL 自建整合包 `.zip` 拖到启动页、实例管理窗口或内容管理窗口即可开始安装。
- 新增 MultiMC / PrismLauncher 解析：
  - 读取 `mmc-pack.json` 的 `net.minecraft` 组件确定 MC 版本；
  - 识别 Forge、NeoForge、Fabric、Quilt、LiteLoader；
  - 从 `instance.cfg` 的 `name=` 读取实例名；
  - 把 `.minecraft/`（没有则 `minecraft/`）作为内容目录复制。
- 新增 HMCL 自建整合包解析：
  - 读取 `modpack.json` 的 `name` / `version` / `gameVersion`；
  - 读取 `minecraft/pack.json` 的 `jar` / `inheritsFrom` / `id` / `assetIndex.id` 兜底 MC 版本；
  - 从 `libraries[].name` 和 `patches[]` 识别 Forge、NeoForge、Fabric、Quilt、LiteLoader；
  - 复制 `minecraft/` 下的 mods、config、saves 等内容，跳过 `pack.json`，避免覆盖启动器生成的版本清单。
- 安装前会检查 Java，并复用启动器已有的 Java / 加载器下载逻辑。
- 失败会删除刚创建的半成品实例，不在启动页留下无法启动的条目。

## 限制

- 包含 OptiFine 组件的 MultiMC / HMCL 包会明确提示暂不支持，不会装出一个缺少 OptiFine 的“假成功”实例。
- 同时声明多个加载器的包会提示组合安装暂不支持，避免生成无法启动的实例。
- 本次不包含 OptiFine 独立安装、皮肤/披风、服务器一键开服、在线崩溃规则库等第三层功能。

## 验证

- `cargo test -- --skip e2e`：92 passed / 0 failed / 7 ignored。
- `cargo clippy --all-targets -- -D warnings`：通过。
- `node --check frontend/js/app.js`：通过。
- Linux GUI 实测：0.6.0 标题、内容管理工具栏、checkbox、批量禁用 / 批量启用均正常；测试用 dummy 模组已清理。
- MultiMC / HMCL 使用合成包完成解析、加载器识别、内容复制和 `pack.json` 跳过测试；尚未用真实大型整合包做完整安装。
- 原生文件拖放走 Tauri 的 `onDragDropEvent` / `tauri://drag-*` 事件，Xvfb 环境无法完成真实文件管理器拖拽，建议首次使用时在桌面环境确认一次。

## 兼容性

- 版本号：0.6.0
- 平台：Windows x64、Linux x86_64、macOS Apple Silicon / Intel
- 升级方式：启动器启动时自动检查 GitHub Releases；有新版才提示，可直接下载并替换安装。

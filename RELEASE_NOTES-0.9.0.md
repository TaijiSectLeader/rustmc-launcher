# MC Weather Launcher v0.9.0

本次更新加入独立服务器页：不打开游戏，也能在启动器里创建、启动和管理 Minecraft 服务端。

## 新增

- 顶部新增「服务器」入口，服务器与游戏实例完全分开，不会污染存档或模组目录。
- 一键创建服务端：原版 Vanilla、Paper、Fabric，或选择本地 `server.jar`（Forge / NeoForge / Quilt 等服务端核心用这个入口）。
- 原版服务端从版本清单读取 `downloads.server`，优先 BMCLAPI 镜像，失败自动回退官方；Paper 使用新的 Fill v3 接口；Fabric 自动查询加载器与 installer，下载官方 server jar。
- 首次启动自动检测 Java：缺少对应大版本时自动下载 JRE（8 / 17 / 21 等），装完继续启动，不用手动配 Java 路径。
- 创建时即可设置端口、正版验证、最大玩家数、最小 / 最大内存、JVM 参数和 EULA；EULA 未同意时启动会被拦下。
- 服务器控制台：实时滚动日志、发送 `list` / `say` / `op` 等命令、清空显示；状态每 2 秒刷新，就绪时提示「可以进入游戏了」。
- `server.properties` 可视化：MOTD、端口、最大玩家、正版验证、难度、游戏模式、世界名、视距、模拟距离、PvP、允许飞行、白名单、命令方块、出生点保护、挂机踢出；保存时保留注释和键顺序。
- 模组 / 插件页：分别管理 `mods/` 与 `plugins/`，支持导入本地 `.jar`、启用 / 禁用（`.jar` ↔ `.jar.disabled`）、删除、打开目录。
- 停止服务器先发送 `stop`，最多等 10 秒让世界正常保存；超时才强制结束。启动前会检查端口占用，给出可读提示。
- 运行设置可改名称、端口、内存、JVM 参数和实例级 Java 路径；端口会同步写回 `server.properties`。

## 验证

- `cargo test -- --skip e2e`：118 passed / 0 failed / 7 ignored。
- `cargo clippy --all-targets -- -D warnings`：通过。
- `node --check frontend/js/app.js`：通过。
- 真实原版 1.16.5 服务端实测：创建（自定义 jar）→ 启动 → 自动补装 Java 8 → 控制台实时日志 → `Done (34.009s)!` 就绪 → 发送 `list` 命令 → 停止并保存世界。
- Paper 1.21.4 实测：UI 创建 build 232 成功，启动自动选中 Java 21，Paperclip 打补丁后 `Done (46.349s)!` 就绪；旧 `api.papermc.io/v2` 已返回 410，代码已改用 `fill.papermc.io/v3`。
- Fabric 1.21.4 实测：UI 创建成功，自动选中 loader 0.20.1 并下载官方 server jar；首次启动会由 Fabric 安装器下载 Minecraft server 与依赖，视网络可能需要等待。
- 服务器设置页实测修改 `spawn-protection` 并保存成功，文件保留原键顺序；服务器列表状态点会随启动 / 停止实时更新。

## 仍然未做

- Forge / NeoForge / Quilt 服务端不做自动安装，请先用官方 installer 装好，再选「自定义 server.jar」导入。
- 服务器模组 / 插件只支持本地 jar 导入，暂未接入 Modrinth / CurseForge 在线安装。
- Paper 首次启动会由 Paperclip 下载原版 server.jar（约 50MB），Fabric 首次启动也会下载 Minecraft server；国内网络可能较慢，第二次启动会复用缓存。
- 暂未做端口自动递增、防火墙规则提示和 RCON 管理。
- Windows / macOS 产物仍未签名：没有可用证书，SmartScreen 与 Gatekeeper 会提示。

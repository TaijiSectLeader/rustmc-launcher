# MC Weather Launcher v0.10.1

本版是普通版修复与性能更新。Pro 版不随本次发布，普通版安装包不会出现“启动器 / 工作室”外壳。

## 加载器安装提速

- Forge / NeoForge 安装不再完全依赖官方 installer 串行下载依赖。
- 启动器先解析 installer 内的 `install_profile.json` 与内置 `maven/`，把 libraries 通过 BMCLAPI 镜像并发预取到 `libraries/`，再交给官方 installer 执行 processors。
- 新增 Forge / NeoForge Maven 到 BMCLAPI `/maven/` 的映射；镜像失败会回退官方源。
- 本机同环境实测 Forge `1.20.1-47.4.29` 加载器链路：`134.25s → 63.07s`；剩余时间主要是 Forge 自身的反混淆与二进制补丁处理。

## 下载与更新修复

- JRE 下载增加国内镜像回退，并在镜像返回大小不一致时自动换源；解压改为流式，降低大包内存占用。
- 修复下载临时目录并发竞态。
- 修复自动更新误选 `blockmap` 等辅助资产的问题。
- 更新下载增加超时保护；搜索取消不再弹出“界面错误：搜索已取消”。
- JRE 页面补 Java 25 入口，下载进度统计改为递归统计子任务。

## 普通版界面

- 普通版恢复顶部功能横条，不包含 Pro 的顶部模式栏、左侧 Pro 功能列表和工作室入口。
- 版本号同步为 `0.10.1`。
- Pro 外壳仍保留在源码中，仅 Pro 二进制显示；Pro 构建需显式使用 `src-tauri/tauri.pro.linux.conf.json`，不会影响普通版安装包。

## 验证

- `cargo clippy --all-targets -- -D warnings` 通过。
- `cargo test -- --skip e2e`：136 passed，0 failed。
- Linux 普通版 deb 与 AppImage 本地构建通过，普通版界面已实机截图确认无 Pro 外壳。

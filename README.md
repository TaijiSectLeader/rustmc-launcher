# MC 天气启动器

基于 **Tauri 2 + Rust 后端 + 原生 Web 前端** 的 Minecraft 第三方启动器。界面按手绘草图实现，按本地时段与天气切换动态背景。

## 下载安装

在 [Releases](https://github.com/TaijiSectLeader/rustmc-launcher/releases) 页面按平台下载：

| 平台 | 安装包 |
| --- | --- |
| Windows | `.msi` / `.exe`（NSIS） |
| Linux | `.deb` / `.AppImage` |
| macOS | `.dmg`（Apple Silicon / Intel） |

首次使用需自备 Java（或在启动器「Java 下载」页一键下载 Temurin JRE）。对应关系：≤1.16.5 → Java 8；1.17 → Java 16；1.18–1.20.4 → Java 17；1.20.5+ → Java 21。

## 功能

- **原版下载与启动**：拉取 Mojang 版本清单，下载客户端 jar、全部依赖库、资源索引与 objects、解压原生库，组装完整 classpath 与官方参数后启动；支持断点续传与 SHA-1 校验。
- **Java 自动匹配**：优先读版本 JSON 的 `javaVersion`，回退到版本规则表；跨平台检测（Linux / Windows / macOS），探测带超时。
- **Fabric / Quilt 安装**：拉取官方 profile JSON（`inheritsFrom` 继承原版），合并版本描述并补齐加载器依赖，可直接启动。
- **账号**：离线账号增删与切换，生成合法离线 UUID。
- **内容检索**：Modrinth 与 CurseForge（MCIM 免 key 镜像）双来源，模组 / 整合包 / 光影 / 资源包 / 世界分类；条目带图标，直连失败时由后端代取并缓存。
- **实例设置**：每个实例可单独选游戏语言（16 种），并可跳过首次启动的旁白 / 无障碍选项页；设置直接写入 `options.txt`（`lang`、`onboardAccessibility`、`tutorialStep`、`skipMultiplayerWarning`），启动前自动兜底，玩家在游戏内改过的语言不会被强行覆盖。
- **下载加速**：线程数可设 1–256；单文件自动按 `Range` 分片多线程（≥1MB 才切，片下限 256KB），服务器不支持分片时自动退回单连接；全程流式落盘不占内存，SHA-1 校验后原子改名。
- **设置**：下载线程、内存、JVM 参数、背景天气。
- **AI 助手**：可配置 OpenAI 兼容接口。

## 技术栈

- 后端：Rust 2024 edition，`tauri 2` / `reqwest`(rustls) / `tokio` / `zip` / `tar` / `flate2`
- 前端：原生 HTML + CSS + JS（无打包器），经 Tauri 自定义协议加载

## 目录结构

```
rustmc-launcher-v2/
├── frontend/                  # Web 前端静态资源
│   ├── index.html
│   ├── css/style.css
│   ├── js/app.js
│   └── assets/bg/             # 时段 × 天气 8 张背景
├── src-tauri/
│   ├── src/
│   │   ├── main.rs            # 入口与命令注册
│   │   ├── paths.rs           # 数据目录解析
│   │   ├── model.rs           # DTO
│   │   ├── config.rs          # 全局配置
│   │   ├── accounts.rs        # 账号管理
│   │   ├── versions.rs        # 版本清单 / 实例 / 下载
│   │   ├── provision.rs       # 依赖供给：库 / 资产 / 原生库 / classpath / 参数
│   │   ├── launch.rs          # 启动命令组装与进程拉起
│   │   ├── java.rs            # Java 检测与便携 JRE 下载
│   │   ├── loaders.rs         # 加载器版本查询与 Fabric/Quilt 安装
│   │   ├── content.rs         # Modrinth / CurseForge 检索
│   │   └── ai.rs              # AI 对话
│   └── tauri.conf.json        # 含 tauri.{windows,linux,macos}.conf.json 平台覆盖
└── .github/workflows/release.yml  # 三平台矩阵构建与 Release 发布
```

## 本地构建

```bash
# Linux 需先安装依赖
sudo apt-get install -y libgtk-3-dev libwebkit2gtk-4.1-dev libsoup-3.0-dev \
  libjavascriptcoregtk-4.1-dev librsvg2-dev patchelf

cd src-tauri
cargo tauri build          # 本平台安装包
cargo test                 # 单元测试
cargo test e2e_provision -- --ignored   # 真实下载完整版本依赖（联网）
```

## 数据目录

`~/.config/mcweather-launcher/`（Windows 为 `%APPDATA%\mcweather-launcher`，macOS 为 `~/Library/Application Support/mcweather-launcher`）：`versions/`、`libraries/`、`assets/`、`jre/`、`logs/`、`launcher.json`、`accounts.json`。

## 尚未接入

- 微软正版设备码登录（当前仅离线账号）
- Forge / NeoForge / LiteLoader 安装器（依赖安装器处理器链）
- CurseForge 条目版本文件下载（搜索已可用）
- 子进程日志实时转发与退出码收集

# 第三方组件与许可声明

## 掏挖联机内核：Terracotta | 陶瓦联机

「掏挖联机」的 P2P 联机能力由开源项目 **Terracotta | 陶瓦联机** 提供。本项目将其作为**未修改的独立进程**调用，不静态或动态链接到该作品。

- 项目：https://github.com/BurningTNT/Terracotta
- 版本：v0.4.2
- 作者：Burning_TNT 及贡献者
- 许可：GNU Affero General Public License v3.0 or later（AGPL-3.0-or-later）
- 完整许可文本：`src-tauri/resources/terracotta/LICENSE`
- 依赖：EasyTier（https://github.com/EasyTier/EasyTier），版本 v2.5.0-terracotta.2

上游 README 中的 AGPL 例外条款原文：

> **AGPL 的例外情况:**
> 作为特例，如果您的程序通过以下方式利用本作品，则相应的行为不会导致您的作品被 AGPL 协议涵盖。
> 1. 您的程序通过打包的方式包含本作品未经修改的二进制形式，而没有静态或动态地链接到本作品；或
> 2. 您的程序通过本作品提供的进程间通信接口（如 HTTP API）与未经修改的本作品应用程序进行交互，且在您的程序用户界面明显处标识了本作品的版权信息。

本启动器的集成方式：

1. 默认从上游固定版本 v0.4.2 的官方发行包下载内核，校验 SHA-256 后以独立进程启动；
2. 启动器与内核之间只通过 `127.0.0.1` 上的本地 HTTP API 通信；
3. 在「掏挖联机」页面底部标识了 Terracotta | 陶瓦联机、版本、许可与项目入口。

游戏流量由 EasyTier 在房主与房客之间点对点传输，不经过本启动器或中转服务器。公共节点仅用于节点发现、握手与 NAT 穿透辅助。

## 固定发行包校验值（v0.4.2）

| 平台 | 文件 | SHA-256 |
| --- | --- | --- |
| Linux x86_64 | `terracotta-0.4.2-linux-x86_64-pkg.tar.gz` | `675c4fd6c74d49ed8165151ba2be5b6582e0af20fb6d912074543c2484b1e10a` |
| Linux arm64 | `terracotta-0.4.2-linux-arm64-pkg.tar.gz` | `845285ff264ac5fbc16db1a1605ad190e7fa64196516068cc309de5a1d2bf66d` |
| Windows x86_64 | `terracotta-0.4.2-windows-x86_64-pkg.tar.gz` | `07ebe139e3ca5f74576e58b1a96efe59abdfbe148d3f1a49bfdca8b6f70745f0` |
| Windows arm64 | `terracotta-0.4.2-windows-arm64-pkg.tar.gz` | `acfab0a87a02dedc6dab7c05303186c8907f56f815548b693fb3324358da7d14` |
| macOS x86_64 | `terracotta-0.4.2-macos-x86_64-pkg.tar.gz` | `16306157d89423ce79fa901cdb75a6386ec1a9b1bd43a5d47c2c47cf01a16b86` |
| macOS arm64 | `terracotta-0.4.2-macos-arm64-pkg.tar.gz` | `13de7f9ce8733971b23493fabbe7e16d480f1e0d16a6265b4861f5a01bbecb60` |

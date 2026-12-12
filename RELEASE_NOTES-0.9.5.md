# MC Weather Launcher v0.9.5

## 联机页：服务器管理

- 联机页新增「服务器管理」卡片，列出所有独立服务端的 MC 版本、加载器、端口和运行状态。
- 可以直接启动 / 停止服务端，或点「管理」进入完整控制台；不需要在联机与服务器两个页面之间来回找。
- P2P 联机（Terracotta / EasyTier）与独立开服互不影响。

## 模组下载：可以直接装到服务器

- 模组版本列表新增「装到服务器：<服务器名>」按钮，只对 Fabric / Forge / NeoForge / Quilt 服务端显示。
- 服务端按钮始终显示；MC 版本或加载器不匹配时按钮置灰并写明需要哪个版本，不会把客户端模组装进不兼容的服务端。
- 安装前仍然先解析主文件、必需前置和冲突，确认后再下载到服务器 `mods/`；不会写入游戏实例目录。

## macOS：修复启动卡在资源下载

- 原因：默认下载并发 256，资源文件大多只有几十 KB，macOS 上大量并发连接会直接触发 `error sending request for url`，启动停在资源下载阶段。
- 修复：资源 / 依赖下载最多 16 个文件并发，单文件最多 8 片；仍优先 BMCLAPI，失败回退 Mojang 官方源。
- 已在 macOS 实机把配置降到相同并发复测，资源下载从卡死恢复为持续推进。

## 微软正版登录：公共浏览器兼容模式

- 内嵌 WebView 打不开、报 TLS / WebKit 错误时，可点「公共浏览器登录（兼容模式）」：启动器打开系统浏览器并显示设备码。
- 设备码轮询会带回发起时使用的 Client ID，修复 `invalid_grant：code_verifier` 和 `unauthorized_client` 一类问题。
- 兼容模式可能让微软授权页显示社区启动器名称，但登录的是同一个微软账号。

## 验证

- `cargo test -- --skip e2e`：126 passed / 0 failed / 7 ignored。
- `cargo clippy --all-targets -- -D warnings` 通过。
- `node --check frontend/js/app.js` 通过。
- Linux deb / AppImage 构建通过。

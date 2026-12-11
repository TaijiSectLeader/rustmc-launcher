# MC Weather Launcher v0.9.3

本版把独立服务器扩展到 Forge、NeoForge、Quilt，并包含 0.9.2 的微软登录修复。

## 服务器

- 新建服务器支持 `Forge`、`NeoForge`、`Quilt`，与原版 / Paper / Fabric 一样选中后自动下载并安装。
- Forge：从 BMCL 下载安装器，自动选择该 Minecraft 版本的推荐版；安装前用 BMCL 镜像预置
  `install_profile.json` 中的依赖，然后执行 `--installServer`。
- NeoForge：从 BMCL maven 获取安装器与版本列表，同样预置依赖后安装；解决官方
  `maven.neoforged.net` 在国内不可达时安装失败的问题。
- Quilt：从 Quilt 官方 meta 获取 loader 与安装器版本，执行
  `install server <mc> <loader> --create-scripts --download-server`。
- 启动方式：
  - Forge / NeoForge 使用安装器生成的 `user_jvm_args.txt` + `unix_args.txt` / `win_args.txt`；
    启动器会重写 `user_jvm_args.txt`，内存和 JVM 参数仍然生效。
  - Quilt 使用 `quilt-server-launch.jar`。
- 服务器 `mods/` 页支持 Fabric / Forge / NeoForge / Quilt；Paper 继续用 `plugins/`。

## 微软登录

- 包含 0.9.2 修复：官方 Minecraft 公共客户端是旧版 Live Connect 应用，服务端不接受 PKCE。
  0.9.3 不再发送 `code_challenge` / `code_verifier`，避免
  `invalid_grant: The provided 'code_verifier' input value does not match the original 'code_challenge'`。
- 自定义 Azure Client ID 登录仍保留 PKCE。

## 说明

- Forge / NeoForge 安装过程需要下载较多依赖，首次创建可能需要几分钟，进度会显示在创建弹窗。
- Windows / macOS 产物仍未签名；没有可用证书，SmartScreen / Gatekeeper 会提示。

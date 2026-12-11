# 隐私政策（Privacy Policy）

MC Weather Launcher（仓库名 `rustmc-launcher`）是一款本地运行的开源第三方 Minecraft 启动器。本文件说明程序在使用过程中会向哪些外部服务发送哪些信息、数据如何在本地保存，以及程序**不会**做的事情。

## 1. 总体原则

- 程序不架设、不运营面向用户的遥测、统计或分析服务器；除下面列出的公开游戏服务与公开下载源外，不主动向开发者服务器上传你的个人信息。
- 账号令牌、实例配置、下载队列等信息只保存在你自己的设备上，不会被打包上传到开发者或第三方服务器。
- 本启动器不内置广告、行为画像或第三方广告追踪。

## 2. 会对外发送的信息

### 2.1 天气与定位（动态背景）
为了按本地时段和实时天气切换背景，程序会向下列服务请求近似位置与天气数据：

- 地理编码与天气：`geocoding-api.open-meteo.com`、`api.open-meteo.com`（Open-Meteo）
- IP 定位：`ipwho.is`、`ipapi.co`

请求中只包含用于查询城市/天气所需的近似位置或公网 IP，不包含账号信息。你可以在设置中关闭自动天气，改为手动选择天气类型。

### 2.2 账号与登录
- 微软正版账号登录走微软官方授权链路：`login.live.com`、`login.microsoftonline.com`、`user.auth.xboxlive.com`、`xsts.auth.xboxlive.com`、`api.minecraftservices.com`。
- 外置登录（authlib-injector）使用你自行配置的认证服务器，例如 `authlib-injector.yushi.moe`、`littleskin.cn`；登录凭证由该认证服务器处理。
- 离线账号不向任何认证服务器提交身份信息。
- 登录成功后得到的令牌/刷新令牌仅存储在本机，用于后续自动续期；程序不将其上传给开发者。

### 2.3 版本、依赖与模组/整合包下载
程序为安装游戏、加载器和内容，会向下列公开来源请求清单、依赖与文件：

- Mojang 官方：`launchermeta.mojang.com`、`libraries.minecraft.net`、`resources.download.minecraft.net`、`textures.minecraft.net`
- 国内镜像：`bmclapi2.bangbang93.com`（BMCLAPI）、`mod.mcimirror.top`
- Modrinth：`api.modrinth.com`、`cdn.modrinth.com`
- CurseForge：`mediafilez.forgecdn.net`、`neoforged.forgecdn.net`
- 加载器与 Maven：`meta.fabricmc.net`、`maven.fabricmc.net`、`meta.quiltmc.org`、`maven.minecraftforge.net`、`dl.liteloader.com`、`repo1.maven.org`
- 皮肤/头像：`mc-heads.net`、`textures.minecraft.net`

这些请求只包含下载/检索所需的版本号、模组 ID 等公开信息，不包含账号身份。

### 2.4 版本更新检查
程序打开时会向 GitHub Releases 检查更新：`api.github.com/repos/TaijiSectLeader/rustmc-launcher/releases/latest`，仅获取最新版本号与更新说明。

### 2.5 可选的 AI 端点（默认不启用）
设置页预留了自定义 AI 接口地址（占位默认值为 `https://api.openai.com/v1`）。只有你主动填写并启用后，程序才会向该端点发送相应内容；默认状态下不会调用。

## 3. 本地存储内容

- 账号列表与登录令牌（微软 / 外置 / 离线）
- 实例配置、Java 路径、内存设置
- 下载队列与已安装内容记录
- 界面与天气偏好设置

上述数据位于本启动器自己的实例/配置目录内；删除启动器目录即一并移除。

## 4. 我们不会做的事情

- 不会收集你的聊天记录、游戏世界存档或个人文件并上传；
- 不会把账号令牌出售或共享给第三方；
- 不会在未告知的情况下引入第三方广告或行为追踪；
- 不会在程序之外追踪你的浏览行为。

## 5. 第三方服务条款

连接上述 Mojang、微软、Modrinth、CurseForge、BMCLAPI、Open-Meteo 等服务时，你同时受这些服务自身的隐私政策与条款约束。

## 6. 联系与问题

如对本政策或数据处理有疑问，请在本仓库提交 Issue：
https://github.com/TaijiSectLeader/rustmc-launcher/issues

最后更新：2026 年 12 月。

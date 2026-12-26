# MC Weather Launcher

## 0.14.2 更新（音乐列表显示封面图标）

- 本地音乐列表的每一首歌都会显示专辑封面缩略图：只给当前滚动可见的歌曲按需读取封面（并发 3 个、带 120 首缓存），几千首歌的音乐库也不会卡顿。
- 没有内嵌封面的歌曲显示统一的音符图标；当前播放的歌曲在封面上叠加播放 / 暂停状态（播放时显示跳动音柱，暂停时显示播放图标）。
- 在线搜歌结果列表统一使用音符图标作为无封面占位，封面加载失败（CDN 异常 / 防盗链）时自动回退成图标，不再出现裂图。
- 切歌时优先复用列表已经缓存的封面，避免重复解包。详见 `RELEASE_NOTES-0.14.2.md`。

## 0.14.1 更新（启动报错简明化）

- 启动失败时直接弹出「问题在哪」诊断：用一句人话给出结论，例如 Java 版本不匹配（带当前 / 需要版本）、内存参数不合理、缺少模组前置（带缺失 mod id 与请求方）、重复模组、Mixin 注入失败、模组加载失败、游戏文件 / 资源缺失、图形环境失败、登录失效、Windows 常见崩溃退出码等。
- 启动器在拉起游戏前返回的错误（找不到 Java、内存设置错误、自动装 Java 失败、下载 / 校验失败、实例不完整）也会翻译成同一种简明诊断弹窗，不再在屏幕上刷一大段原始错误。
- 弹窗只展示「诊断结论 + 可以这样解决 + 一个对应的修复入口按钮（去下载 / 选择 Java、打开实例设置、打开模组管理、去下载页修复、打开账号管理）」，原始日志依据默认折叠，点开才看。
- 启动前模组预检弹窗精简为最关键 4 条，其余折叠；并新增「打开模组管理」按钮。详见 `RELEASE_NOTES-0.14.1.md`。

## 0.14.0 更新（服务器 AI 修复与在线音乐播放）

- 服务器页新增「AI 修复」：复用启动器全局 AI 配置，自动读取服务器运行状态、`server.properties`、模组/插件列表、最新日志尾部与崩溃报告，还可附加最多 4 个外部日志 / 崩溃报告（支持 `.gz`）；AI 给出可执行修复动作，确认后自动备份并按需停服 → 修改 → 重启。详见 `RELEASE_NOTES-0.14.0.md`。
- 在线搜歌支持无需下载直接播放（本机代理流，可拖动进度、切歌与同步在线歌词），展示歌曲封面；支持扫码登录网易云音乐账号并加密保存登录状态。
- 修复网易云接口风控拦截与封面裂图问题。

## 0.13.0 更新（在线搜歌与地图管理）

- 音乐页新增「本地音乐 / 在线搜歌」切换，在线搜歌可选网易云音乐 / 酷我音乐 / 酷狗音乐；搜索后直接下载到当前音乐文件夹，并自动匹配同名 `.lrc` 歌词。
- 实例管理新增「地图管理」：列出 `saves/` 地图及版本、模式、大小与最近游玩时间，支持导入 zip / mcworld / 世界文件夹、导出 zip、重命名和删除，也支持拖拽导入。详见 `RELEASE_NOTES-0.13.0.md`。

## 0.12.1 更新（在线歌词匹配）

- 音乐页读歌词时，如果歌曲同目录没有同名 `.lrc`、音频标签里也没有内嵌歌词，会自动联网到 LRCLIB 公开歌词库按「曲名 + 歌手 + 专辑 + 时长」匹配在线歌词。
- 优先选用带时间轴的同步歌词（LRC），没有同步歌词时使用纯文本歌词；匹配结果会缓存到启动器数据目录 `music_lyrics/`，同一首歌之后离线也能直接显示。
- 歌词来源徽章新增「在线歌词」；读取中与未匹配到歌词时的提示同步更新。详见 `RELEASE_NOTES-0.12.1.md`。

## 0.12.0 更新（音乐播放器）

- 顶部导航新增「音乐」页：默认读取系统音乐文件夹（Linux 的 `~/Music` 或 XDG 音乐目录），也可选择其他文件夹并记住选择。
- 左侧音乐库列出本机歌曲（MP3 / FLAC / WAV / OGG / M4A / AAC / OPUS），支持搜索、重新扫描、一键恢复系统音乐文件夹；扫描最多 3000 首、6 层目录。
- 右侧播放器显示封面、标题、歌手、专辑，支持随机 / 上一首 / 播放暂停 / 下一首 / 列表或单曲循环、拖动进度、音量记忆。
- 歌词优先读取同目录同名 `.lrc`（支持 UTF-8 / UTF-16 / GBK 编码、多时间戳、`offset` 校准、增强型逐字标签、原文+翻译合并），没有 `.lrc` 时读取音频内嵌歌词，均无则按纯文本显示；当前行自动居中高亮，点击歌词可跳转。
- 切到其他页面时底部显示迷你播放条：封面、上一首 / 播放 / 下一首、标题与进度，点击回到音乐页；重启后记住上次歌曲与音量（不自动播放）。

## 0.11.1 更新（实例名规则修正）

- 实例名（游戏名）只要求**开头和结尾**是英文字母或数字，中间允许 `.`、`+`、`(`、`)`、`&` 等常见特殊符号（仍限英文，且不能包含文件夹名非法字符 `\ / : * ? " < > |`）。详见 `RELEASE_NOTES-0.11.1.md`。

## 0.11.0 更新（从网址安装整合包）

- 启动页左侧新增「从网址安装整合包」，实例管理窗口也提供同一入口；下载页新增「网址下载」分类，粘贴整合包直链即可。
- 支持 Modrinth `.mrpack`、CurseForge `.zip`、MultiMC / Prism / HMCL 导出的 `.zip` 整合包的 http/https 直链；只写域名时自动补 `https://`，拒绝 `file://`、`javascript:` 等协议。
- 下载过程显示进度与实时速度，支持任务取消；下载完成后先解析清单并弹出确认窗口（名称、版本、MC 版本、加载器、文件数、来源网址），点「确认安装」才创建实例。
- 同一网址再次下载时，如果缓存的大小、zip 头与清单一致就直接复用缓存；下载到的不是 zip（网页、错误页或需要登录的链接）会给出明确提示。

## 0.10.0 更新（性能优化）

- Java 检测缓存：按 Java 路径、文件大小和修改时间复用探测结果，打开 Java 页和启动游戏不再反复执行 `java -version`；「重新检测」可强制刷新。
- 模组预检缓存：实例根目录缓存每个 jar 的元数据，只重解析新增或变化的 jar；安装、删除模组后仍然准确。
- 服务器控制台保持增量渲染；日志从文件末尾回读，`latest.log` 超过 8MB 自动轮转。
- JRE 下载开启 BMCLAPI 时优先走清华 TUNA 镜像，失败回退官方 Adoptium；压缩包改为流式解压，不再整包读入内存。
- 内容搜索增加 5 分钟短缓存；下载页连续改关键词会取消旧请求，旧结果不覆盖新列表。
- 下载队列最多 2 个任务并行，同类型任务仍串行；队列持久化兼容旧格式。
- Release 开启 LTO + strip，减小二进制和安装包。
- 自动更新支持 `.blockmap` 块级差量：复用旧安装包相同块，只下载变化块，失败自动回退整包。
- 实例列表和内容管理超过 80 项时启用虚拟滚动，只渲染可视区附近的行。

## 0.9.9 更新

- 服务器新增「备份」标签：一键把世界、模组、插件和配置打包成 zip，列表显示时间与大小，可恢复或删除；备份不包含日志、依赖库和 `server.jar`。
- 恢复备份前会自动再备份一次当前状态，并清空备份中存在的世界、模组、插件和配置目录再解压；服务器运行中拒绝恢复，避免半写入。
- 服务器新增「玩家」标签：白名单、管理员 OP、封禁名单三栏可视化管理，支持添加 / 移除、封禁原因、白名单总开关。
- 玩家操作在服务器运行中通过控制台命令执行，停止时直接读写 `whitelist.json` / `ops.json` / `banned-players.json`；正版模式查询 Mojang UUID，离线模式使用离线 UUID。
- 服务器运行设置新增「异常退出后自动重启」：非主动停止时最多连续重启 3 次，每次等待 5 秒；界面会提示正在重启第几次，失败或超限时给出原因。
- 控制台改为增量渲染，只追加新日志行，长时间开服不再越用越卡；清空显示仍会完整重绘。
- 读取服务器日志改为从文件末尾回读（最多 2MB），大日志不再整份读入；`latest.log` 超过 8MB 自动轮转为 `logs/archive-*.log`，最多保留 5 份。
- README 同步服务器在线模组、Forge / NeoForge / Quilt 服务端自动安装等已实现能力。

## 0.9.8 更新

- 微软正版登录默认改为「系统公共浏览器 + 一次性设备码」，不再打开启动器内嵌 WebView。默认使用微软官方 Minecraft 公共客户端的 v1 Live Connect 设备码接口，授权页显示 “Minecraft”，不会出现 HMCL 等第三方启动器名称。
- 设备码登录会打开系统默认浏览器到 `microsoft.com/link`，启动器内显示并自动复制代码；授权完成后自动轮询并保存账号。
- 修复 v1 设备码登录的 Xbox Live `RpsTicket`：官方 v1 令牌必须使用原始值，不能加 `d=` 前缀，否则会返回 401。
- 自定义 Azure Client ID 仍使用系统浏览器 + 本机回调自动返回（`http://localhost:29111/auth-response`），不会回退到内嵌窗口。
- 令牌续期按账号保存的 Client ID 选择 v1 Live Connect 或 v2 Azure AD 端点，旧 HMCL 账号仍可继续续期。

## 0.9.7 更新

- 下载页游戏版本筛选改为下拉列表，只显示真实版本号；外部实例的 `mc_version` 写成实例 ID 时不再污染搜索。
- 模组下载增加统一“安装目标”：当前实例、任意服务器或仅下载到本地；装服务器前按 MC 版本 / 加载器校验，不匹配的版本直接禁用。
- 装服务器时可在确认弹窗里选择是否一并安装必需前置，默认勾选。
- 模组版本列表优先展示与当前实例或服务器兼容的版本。
- 服务器页新增“联机”标签：独立服务端可创建 P2P 房间并显示邀请码，也可输入邀请码加入服务器房间，避免和局域网世界联机混在一起。

## 0.9.6 更新

- 修复启动页实例列表的滚动问题：列表现在自己滚动，搜索框和「启动游戏 / 管理内容 / 实例设置」操作条固定在顶部，不再跟着列表一起滚走。
- 修复滚动到列表下方后单击实例、整个列表突然跳回顶部的问题：选中改为原地更新高亮和操作条，不重建页面。
- 去掉单击选中前的 300ms 延迟，单击立即响应；双击仍然直接启动。
- 其余功能与 0.9.5 一致。

## 0.9.5 更新

- 联机页新增「服务器管理」：直接查看已有服务端状态，启动 / 停止，或一键进入完整服务器控制台；P2P 联机与独立开服互不影响。
- 模组下载新增「装到服务器」目标：Fabric / Forge / NeoForge / Quilt 服务端会按 MC 版本与加载器匹配，确认前置与冲突后直接写入服务器 `mods/`，不再只能装到游戏实例。
- 修复 macOS 上启动游戏卡在资源下载、报 `error sending request for url` 的问题：资源文件并发从 256 降到 16、单文件分片降到 8，避免 macOS 网络栈被大量小文件连接打满；保留 BMCLAPI 优先与官方源回退。
- 微软正版登录新增「公共浏览器登录（兼容模式）」：内嵌 WebView 打不开时改用系统浏览器 + 设备码；轮询会带回发起时的 Client ID，避免 `invalid_grant / unauthorized_client`。
- 测试 126 项通过，clippy 与前端语法检查通过；Linux deb / AppImage 已构建。

## 0.9.4 更新

- 启动页把主操作移到右侧实例区：选中实例后直接出现「启动游戏 / 管理内容 / 实例设置」，双击实例也能启动，不用再回到左栏底部找按钮。
- 实例列表新增搜索框与排序（最近使用 / 名称 / 游戏版本），实例多时按名称或 MC 版本快速定位。
- 游戏下载页把「已安装」改成「已有实例」，按钮改成「新建副本」，并提示会在独立目录再装一份、不会覆盖现有实例。
- 启动器 AI 执行下载模组、安装加载器、下载游戏等写盘操作前，会先弹出确认框，列出目标实例与文件，避免自然语言误操作。
- AI 的 API Key 不再明文写入 `launcher.json`：使用 AES-256-GCM 加密，密钥绑定当前机器与用户；页面只显示「是否已保存」，不回传明文。旧版遗留的明文 Key 会在启动时自动迁移。
- 服务器控制台新增暂停 / 继续滚动、WARN 黄色 / ERROR 红色 / 玩家聊天绿色着色，命令输入框支持 ↑↓ 翻历史。
- 后台任务失败后可直接展开完整错误并一键复制，不再只显示一行摘要。
- 测试增至 126 项通过；clippy 与前端语法检查通过。

## 0.9.3 更新

- 服务器创建新增 Forge、NeoForge、Quilt 三种模组服务端，不再要求用户先在外面装好再导入 `server.jar`。
- Forge / NeoForge 安装器与依赖优先走 BMCL 镜像：先按 `install_profile.json` 预置 `libraries/`，再运行安装器，避开官方 maven 在国内不可达的问题。
- Forge / NeoForge 用安装器生成的 `user_jvm_args.txt` + `win_args.txt` / `unix_args.txt` 启动，内存与 JVM 参数仍然生效；Quilt 用 `quilt-server-launch.jar` 启动。
- 服务器 `mods/` 页现在明确覆盖 Fabric / Forge / NeoForge / Quilt；插件页仍只用于 Paper。
- 包含 0.9.2 的微软登录 PKCE 修复：官方 Minecraft 登录不再发送 `code_challenge` / `code_verifier`，避免 `invalid_grant`。
- Forge / NeoForge 自动选择该 Minecraft 版本的推荐或最新稳定版；Quilt 自动选择最新 loader。

## 0.9.2 更新

- 修复 v0.9.1 微软登录在兑换令牌时出现的 `invalid_grant：The provided 'code_verifier' input value does not match the original 'code_challenge'`。
- 微软官方 Minecraft 公共客户端是旧版 Live Connect 应用，服务端不接受 PKCE；0.9.2 对这条登录链路移除 `code_challenge` / `code_verifier`，保留 `state` 校验与授权码兑换时必需的 `scope`。
- 自定义 Azure Client ID 的登录仍保留 PKCE。
- 服务器功能与 0.9.0 / 0.9.1 一致，无行为变化。

## 0.9.1 更新

- 修复微软正版登录在「兑换微软令牌」阶段报 `server_error：The request could not be completed` 的问题：官方 Minecraft 登录改为与官方启动器一致的消费者 v2 授权入口与 PKCE 请求，并在兑换授权码时补上 `scope` 与 `code_verifier`。
- 兑换失败提示现在会带 HTTP 状态码与微软 `correlation_id`，便于判断是账号问题还是微软服务端临时异常。
- 服务器功能与 0.9.0 一致，无其他行为变化。

## 0.9.0 更新

- 新增「服务器」页：独立创建、启动、停止和删除 Minecraft 服务端，与游戏实例目录完全隔离。
- 一键创建原版 / Paper / Fabric 服务端，也可导入任意本地 `server.jar`；Forge / NeoForge / Quilt 用自定义 jar 入口。
- Paper 接口迁移到 Fill v3（旧 `api.papermc.io/v2` 已 410）；Fabric 自动查询 loader / installer 并下载官方 server jar；原版优先 BMCLAPI 镜像并回退官方。
- 启动时自动补 Java（8 / 17 / 21 等），支持实例级 Java 路径、最小 / 最大内存和 JVM 参数；启动前检查端口占用，EULA 未同意会拦下。
- 服务器控制台支持实时日志、命令发送、清空显示；停止时先发 `stop`，最多等 10 秒保存世界。
- `server.properties` 可视化编辑：MOTD、端口、最大玩家、正版验证、难度、游戏模式、世界名、视距、模拟距离、PvP、允许飞行、白名单、命令方块、出生点保护、挂机踢出；保留注释与键顺序。
- `mods/` 与 `plugins/` 分页管理：导入本地 jar、启用 / 禁用、删除、打开目录。
- 限制：Forge / NeoForge / Quilt 服务端不自动安装；服务器内容暂只支持本地 jar，不接在线源；未做端口自动递增与 RCON。
- 原版 1.16.5 已跑通创建、Java 8 自动补装、实时日志、`Done` 就绪和优雅停服；Paper 1.21.4 已跑通创建、Java 21 选择与 `Done` 就绪；Fabric 1.21.4 已完成创建与 Java 21 选择，首次启动需下载 Minecraft server 与依赖。
- Paper / Fabric 首次启动会下载原版 server.jar 或运行时依赖，国内网络可能较慢，后续启动复用缓存。

## 0.8.3 更新

- 微软正版账号新增「皮肤/披风」入口：账号管理里点开后可预览当前皮肤，上传 64×64 或 64×32 的 PNG，选择 Classic / Slim 模型，或恢复默认皮肤。
- 披风页会读取账号已拥有的披风列表，可一键装备、切换或卸下；当前装备的披风会在列表里标记出来。
- 上传皮肤后会同步清理本地头像缓存，账号列表和启动页头像立即更新，不再等 7 天缓存过期。
- 第三方外置登录与离线账号不冒充官方接口：外置登录提示到认证服务器管理，离线账号保持默认头像。
- macOS 已在实机完成启动与基础操作验证；由于没有 Apple 开发者证书，dmg 仍未签名 / 公证，Gatekeeper 会提示“无法验证开发者”，需要右键打开。

## 0.8.2 更新

- MultiMC / PrismLauncher 与 HMCL 整合包里的 **Forge + OptiFine** 组合不再直接拒绝：先按整合包声明的 Forge 版本建实例，解压完包内覆盖文件后，再把 OptiFine 补丁 jar 放进 `mods`，避免包内自带的 OptiFine 与安装器生成的版本重复加载。
- HMCL 整合包里的 **原版 + OptiFine** 组合会走 OptiFine 自己的 `launchwrapper` profile，实例加载器显示为 OptiFine，可直接启动。
- OptiFine 组件版本会从 `1.20.1_HD_U_I6` / `1.20.1-HD_U_I6` 统一成 BMCLAPI 需要的 `HD_U_I6`；HMCL 把 Forge 放 `libraries`、OptiFine 放 `patches` 的包也能正确识别。
- **Fabric / Quilt + OptiFine** 仍会明确拒绝并提示需要 OptiFabric；**NeoForge + OptiFine** 没有可用组合，同样拒绝，不生成启动必崩的实例。
- 新增 4 个解析测试：Forge + OptiFine 接受、纯 OptiFine 接受、Fabric + OptiFine 拒绝、版本前缀归一化；另加一个真实启动验证：Forge 47.2.19 + OptiFine HD U I6 的日志出现 `OptiFineTransformationService`，确认 Forge 从 `mods` 加载了补丁 jar。

## 0.8.1 更新

- 修复 Forge `mods.toml` 行内注释被当成 mod id 的问题：`modId="jei" #mandatory` 现在正确识别为 `jei`，不再把已安装的 JEI、Placebo、Cupboard 等前置误报为缺失。
- 启动前预检会递归读取 Forge `META-INF/jarjar` 和 Fabric `META-INF/jars` 里的内置依赖；Create 自带的 Flywheel、Artifacts 自带的 Expandability 不再被误报为没有安装。
- 支持一个 jar 声明多个 `[[mods]]`（例如 Embeddium 同时提供 `rubidium` 兼容 id），并识别 Fabric 的 `provides` 字段。
- 前置判断按 mod id 匹配，不要求版本号完全一致；同一个前置的不同版本不会因此被当成未安装。
- 用真实 106 个模组的 Create 整合包回归：预检问题从 11 条降到 3 条，剩下的是 2 个 Fabric 模组装进 Forge 实例和 Iris 缺少 Sodium，都是真实的加载器/前置问题。

## 0.8.0 更新

- 加载器列表正式接入 **OptiFine**：安装向导与加载器页都能查询当前 Minecraft 版本可用的 OptiFine 版本，区分稳定版与预览版。
- OptiFine 安装走官方安装器同一条链路：从 BMCLAPI 下载安装器，调用安装器自带的 `optifine.Patcher` 把原版客户端打成补丁库，再提取 `launchwrapper-of`，最后写入 `launchwrapper + --tweakClass optifine.OptiFineTweaker` 的实例 profile。
- 安装阶段一次性补齐依赖库与资源，装完即可启动；`OptiFine` 实例会显示在启动页与实例列表中，可直接安装光影。
- 修正 BMCLAPI 对 OptiFine 下载的短时并发限流：安装器改为单线程下载，遇到 429 自动退避重试，不再因为分片并发把安装卡死。
- 清理 README 里“Forge / NeoForge / LiteLoader 安装器尚未接入”的过时说明；这三个加载器在 0.2.0 就已接入，其他未做项统一列在文末「尚未接入」。
- Windows 实机已完成启动、登录与基础操作验证；macOS 也已在实机完成启动与基础操作验证，但没有 Apple 开发者证书，dmg 未签名 / 公证，Gatekeeper 会提示。

## 0.7.2 更新

- 内容管理新增「全选可更新」「更新选中」「一键更新全部」三个手动入口：先检查更新，再自行决定更新哪几个，不做任何后台自动更新。
- 「更新选中」和「一键更新全部」都会弹出应用内二次确认，列出待更新项和版本差异；取消不会创建任务。原生 `window.confirm` 在 WebKitGTK 下会立即返回 true，已替换为真正等待点击的应用内确认框。
- 更新列表直接显示「当前版本 → 新版本 · 发布时间 · 发布通道」，每条可打开「说明」查看平台提供的更新日志。
- 只把发布日期比当前版本更晚的版本列为可更新，避免把旧版本误判成新版本；平台列表里找不到当前版本时不提示更新，宁可不更新也不降级。
- 批量更新逐条入队，下载成功后才删除旧版本；失败或取消会保留旧文件，不影响其他模组。

## 0.7.1 更新

- 下载页搜索结果支持多选：可勾选多个模组 / 资源包 / 光影 / 世界 / 整合包，全选本页后一次入队；安装前统一解析版本、前置、体积与冲突，相同前置只下载一次。
- 运行中的下载任务可以取消：下载内核在每个分片、每个数据块和合并落盘前检查取消标记，取消后清理 `.part` 临时文件；内容安装会删除刚下载的主文件，整合包安装会删除未完成的半成品实例。
- 下载队列持久化：排队任务写入本地存储，关闭再打开启动器会恢复排队；上次退出时正在执行的任务标记为“已中断”，保留重试入口，不会假装成功。
- 任务页对排队中 / 进行中的任务分别显示「取消排队」「取消」；已取消的任务可重试。

## 0.7.0 更新

- 下载搜索升级：Modrinth / CurseForge 结果卡片直接显示下载量、作者、更新时间、支持的 Minecraft 版本与加载器；不匹配当前实例时标「可能不兼容」。新增加载器筛选与相关度 / 下载量 / 最新发布 / 最近更新排序，搜索框支持中文别名（小地图、背包、机械动力、钠、苹果皮等）。
- 下载任务改为可排队队列：连续点击多个模组、整合包或版本不再互相拒绝，任务按顺序执行；支持取消尚未开始的任务、失败重试，运行中的任务会继续完成。
- 安装前预览：模组 / 资源包 / 光影会先解析主文件、必需前置、文件大小、目标目录与已存在文件；发现硬冲突时禁止安装。本地 `.mrpack` / `.zip` 拖入后先显示整合包名称、版本、MC 版本、加载器、文件数与体积，确认后才开始安装。
- 已安装内容更新追踪：安装时记录项目 ID、版本 ID 与来源到 `.mcweather-content.json`；内容管理页新增「检查更新」，发现新版本后行内出现「可更新」标记与更新按钮，先下载新文件成功再删除旧文件，失败不会破坏旧版本。
- 整合包导出支持两种格式：Modrinth `.mrpack` 与 CurseForge `.zip`（`manifest.json` + `overrides/`）；可勾选模组、配置与脚本、资源包、光影、options.txt / servers.dat、存档等要打包的内容。
- 默认窗口调整为 1240×780，下载页筛选控件在较窄窗口下可换行，避免搜索按钮被裁掉。

## 0.6.0 更新

- 内容管理补齐本地导入：模组页可拖入一个或多个 `.jar`，资源包 / 光影页可拖入 `.zip`；新增「导入文件」按钮，支持一次选多个文件。导入前校验扩展名、同名文件和源目录，单个失败不会中断整批。
- 模组支持多选和批量操作：全选 / 取消全选、批量启用、批量禁用、批量删除；每行仍保留单个启用 / 禁用 / 删除按钮。
- 本地整合包支持拖拽安装：把 `.mrpack`、CurseForge `.zip`、MultiMC / PrismLauncher 导出的 `.zip`、HMCL 自建整合包 `.zip` 拖到启动页或实例管理窗口即可开始安装，不再只依赖文件选择框。
- 新增 MultiMC / PrismLauncher 整合包解析：读取 `mmc-pack.json` 的 `net.minecraft` 与 Forge / NeoForge / Fabric / Quilt / LiteLoader 组件，把 `.minecraft/` 作为 overrides 复制到新实例。
- 新增 HMCL 自建整合包解析：读取 `modpack.json` 的整合包名 / 版本 / 游戏版本，读取 `minecraft/pack.json` 的 libraries 识别加载器；复制 `minecraft/` 下的 mods、config 等内容，跳过 `pack.json`，不让它覆盖本启动器生成的版本清单。
- 限制说明：0.8.2 已支持 Forge / 原版 + OptiFine 的组合整合包；Fabric / Quilt + OptiFine 需要 OptiFabric，NeoForge + OptiFine 没有可用组合，遇到这两类仍会明确拒绝。同时声明多个加载器的 MultiMC / HMCL 包也会提示组合安装暂不支持。

## 0.5.0 更新

- 背景图集扩充为 **11 类天气 × 早上 / 中午 / 下午 / 晚上 4 个时段，共 44 张**：晴天、阴天、雨天、雪天、沙尘暴、霜冻、雷暴、暴风雪、冰雹、大风、大雾。新图统一转成 1280×720 WebP，总体积约 3.6MB，比旧版 8 张 PNG 的 8.2MB 还小，窗口缩放时仍按 cover 铺满。
- 设置页天气从「晴 / 雨 / 自动」扩展为 11 类手动选择 + 自动；自动模式按设备定位 > 城市 > 公网 IP 取 Open-Meteo 实时天气，按 WMO 代码、降水量和风速综合分类。
- 后端天气分类细化：沙尘（30–35）、吹雪/暴风雪（36–39）、雾（45/48）、雨（51–55、61–65、80–82）、冻雨/霜冻（56/57、66/67）、雪（71–74、77、85/86）、大雪（75）、雷暴（95）、冰雹（96/99）、多云/阴（2/3）；无降水但风速 ≥10 m/s 时用大风图，降水实测值可纠正滞后的天气代码。
- 修正新图文件名笔误「晴天中文」为中午图；44 张图全部按 `weather_slot.webp` 命名，前端路径与后端 kind 一一对应，缺失或未知天气回退晴天。

## 0.4.0 更新

- 新增「导出整合包」：实例管理或启动页可直接把实例导出为 Modrinth `.mrpack`，写入 Minecraft 与 Forge/Fabric/Quilt/NeoForge 依赖，模组、配置、资源包、光影、脚本和 options.txt 放进 overrides；可选是否带上存档 saves，导出包可被 HMCL、Prism、Modrinth App 等启动器导入。
- 修复 Linux AppImage 自更新在无 FUSE 环境下替换后无法自动重启的问题：更新脚本改用 `APPIMAGE_EXTRACT_AND_RUN=1` 重新拉起，容器、精简 Kali 等环境也能继续打开新版。
- 导出默认不包含日志、崩溃报告、截图和存档，避免整合包意外变大或泄露个人世界。

基于 **Tauri 2 + Rust 后端 + 原生 Web 前端** 的 Minecraft 第三方启动器。界面按手绘草图实现，按本地时段与天气切换动态背景。

## 0.3.0 更新

- 下载接入 BMCLAPI 国内镜像：版本清单、版本 JSON、客户端 jar、依赖库、资源索引与资源对象优先走镜像，镜像缺文件、返回错误或 SHA-1 不一致时自动回退 Mojang 官方源；设置页可关闭镜像优先。
- 启动时自动补 Java：实例没指定 Java、全局也没指定、系统里又找不到匹配版本时，按游戏版本自动下载并安装 JRE（8 / 11 / 16 / 17 / 21 / 25），装完继续启动，不再只弹一句“未找到 Java”。
- 实例设置新增实例级 Java 路径和最小/最大内存，优先于全局设置；设置页显示按物理内存计算的推荐区间（8GB → 2–4GB、16GB → 3–6GB、32GB → 4–8GB），可一键填入推荐值。
- 启动失败可读化诊断：后台等待游戏进程退出，非 0 退出时读取 `latest.log` 尾部，识别 Java 版本不匹配、内存不足、缺失前置、重复模组、加载器错配、图形初始化失败和登录失效，弹窗给出结论、日志证据和下一步建议。
- 安装模组时自动补全 `required` 前置：按当前实例的 MC 版本与加载器递归解析并安装必需前置（最多 4 层），单个前置失败只提示警告，不阻断主文件。
- 启动前模组预检：扫描 mods 目录里的 `fabric.mod.json` / `quilt.mod.json` / `META-INF/mods.toml`，检查重复 mod、必需前置缺失、Fabric/Forge 混装和声明的不兼容；有问题的弹窗列出文件和原因，可选择修复或“仍然启动”。

## 0.2.5 更新

- 修复实例内容管理读错目录：外部实例优先读取自己的 `versions/<版本 id>` 隔离目录，模组、资源包、光影、存档、日志和崩溃报告不再误读 `.minecraft` 根目录的公共内容。
- 外部实例默认开启版本隔离，可在「实例设置」里关闭后回到公共目录；Prism / MultiMC 实例根目录本身就是独立的，不会重复套一层 `versions`。
- 内容管理顶部显示当前实际读取的目录，外部实例会标明「版本隔离目录 / 共享游戏目录」，不再出现“看起来有内容但不知道读的是哪”的情况。
- 修复从实例管理进入内容管理、日志或实例设置时弹窗叠层的问题。

## 0.2.4 更新

- 实例管理补齐 HMCL 同级的六类内容：模组、资源包、光影、存档、日志、崩溃报告；每个实例行都有「管理内容 / 日志 / 实例设置」，外部实例也能直接管理。
- 启动页实例详情新增「管理内容」「查看日志」；「导出游戏日志」改为打开当前实例的日志页。日志按修改时间倒序，支持 `.log` 与 `.log.gz` 解压阅读、删除和打开所在目录。
- 新增「安装本地整合包」：直接选择或拖入本地 `.mrpack`（Modrinth）、CurseForge `.zip`、MultiMC / PrismLauncher 导出的 `.zip`、HMCL 自建整合包 `.zip` 导入，自动创建实例、安装对应加载器、下载清单内文件并解压 overrides；安装进度进入右下角任务栏。
- 微软登录默认改用微软官方 Minecraft 公共客户端 ID（授权页显示 “Minecraft”，不再是 HMCL），走启动器内嵌登录窗口并自动截获回调；设置里仍可填自己的 Azure Client ID，改用本地 `localhost:29111` 回调。
- 旧版微软账号继续使用原 Client ID 续期，不会因为换默认值导致 refresh_token 失效。

## 0.2.3 更新

- 下载页对齐 HMCL：游戏分类点「下载 / 新建安装」先进入安装向导，在同一弹窗里选原版、Fabric、Quilt、Forge、NeoForge 或 LiteLoader；确认后一次完成原版、加载器、依赖库和资源的安装，装完即可启动。
- 加载器不再单独占一个下载分类；加载器版本按所选游戏版本列出，默认选最新稳定版，也可手动选测试版。
- 安装加载器时不再只准备原版 jar，而会在安装阶段补齐 libraries / assets 并写入完成标记；失败会直接报错，不会等到第一次启动才暴露缺文件。
- 模组 / 资源包 / 光影 / 世界 / 整合包搜索新增「游戏版本」筛选，默认带出当前实例的 MC 版本，清空后显示全部；结果和版本列表继续标注与当前实例的兼容性。
- 内容版本弹窗保留「安装到实例」与「下载到本地」两种入口；前置依赖仍可点击查看。

## 0.2.2 更新

- 模组版本列表对齐 HMCL：每个版本标注「正式版 / 测试版 / 预览版」，并显示前置、可选、内置依赖（不兼容依赖会标红）；点击依赖名称可直接查看该前置自己的版本列表，方便先把前置下下来。
- 依赖名称与图标由 Modrinth / CurseForge 批量补全；接口失败时保留项目 ID，不影响版本列表和下载。
- 启动器自更新：每次打开静默检查 GitHub Releases 最新版，只有发现新版本才弹窗，显示当前/最新版本、更新说明和更新包大小；确认后下载并替换重启，没有新版不提示。Release 的 Markdown 说明会自动转成简洁文本，不显示 `#`、`**` 等原始符号。
- Linux AppImage / 裸二进制直接替换原文件并重启；deb 安装版退出后调用 `pkexec dpkg -i`；Windows 运行 setup.exe / MSI；macOS 打开 dmg。设置页新增「检查更新」，可手动触发。
- GitHub API 匿名限流时自动回退解析 `releases/latest` 与资产列表 HTML，不把 API 当唯一入口。

## 0.2.1 更新

- 模组、光影、资源包、世界、整合包新增「下载到本地」：不要求先选实例，文件直接保存到本地下载目录，也可安装到实例；整合包保留原始 `.mrpack/.zip`，世界保留原始压缩包。
- 设置页新增「外部资源下载目录」，留空默认使用系统下载目录下的 `MC Weather Launcher`，支持 `~/Downloads/MC`、相对路径和「打开目录」。
- 本地下载同样进入右下角任务栏，显示百分比、当前文件、已下载/总量和速度；同名文件自动追加 `(1)`、`(2)`，不覆盖旧文件。
- AI 助手支持「下载模组 钠到本地」这类指令。

## 0.2.0 更新

- 游戏、整合包、模组、光影、资源包、世界、加载器、Java 的下载全部进入统一任务队列：右下角常驻任务栏显示进度、速度、已下载/总量和当前文件，下载时不强制跳离当前页面；完成后留在原页面刷新状态，任务页可查看历史并清空已完成。
- 加载器安装改为下拉选择游戏版本，不再手填 MC 版本；只下载加载器自身必要文件，不重复下载完整原版。
- 正式接入 Fabric / Quilt / Forge / NeoForge / LiteLoader，安装器进度按阶段推进。
- 启动游戏显示启动进度条，资源下载阶段显示资源逻辑名而不是 SHA-1。
- 实例管理支持管理该实例的模组、光影、资源包、存档，可启用/禁用/删除；模组页支持拖拽 / 多选导入 `.jar`，并支持全选、批量启用、批量禁用、批量删除。
- 版本隔离强制开启：每个实例使用独立的 `versions/<id>` 游戏目录，互不共享 mods 与存档。
- 下载页左侧分类固定，右侧列表独立滚动。
- 背景每分钟刷新一次；天气按设备定位 > 设置城市 > 公网 IP 的顺序读取，降水为 0 时不会误判成雨天。
- AI 助手可直接执行安装加载器、下载模组、启动游戏、列出实例等启动器操作。

## 下载安装

在 [Releases](https://github.com/TaijiSectLeader/rustmc-launcher/releases) 页面按平台下载：

| 平台 | 安装包 |
| --- | --- |
| Windows | `.msi` / `.exe`（NSIS） |
| Linux | `.deb` / `.AppImage` |
| macOS | `.dmg`（Apple Silicon / Intel） |

首次使用可不装 Java：启动时缺少匹配版本会自动下载 Temurin JRE；也可在「Java 运行时」页手动安装。对应关系：≤1.16.5 → Java 8；1.17 → Java 16；1.18–1.20.4 → Java 17；1.20.5+ → Java 21。

## 功能

- **原版下载与启动**：拉取 Mojang 版本清单，下载客户端 jar、全部依赖库、资源索引与 objects、解压原生库，组装完整 classpath 与官方参数后启动；支持断点续传与 SHA-1 校验。
- **Java 自动匹配与补装**：优先读版本 JSON 的 `javaVersion`，回退到版本规则表；跨平台检测（Linux / Windows / macOS），探测带超时；实例可单独指定 Java 和内存，缺 Java 时自动下载安装。
- **Fabric / Quilt 安装**：拉取官方 profile JSON（`inheritsFrom` 继承原版），合并版本描述并补齐加载器依赖；安装向导在安装阶段一并下载 libraries / assets，完成后可直接启动。
- **账号（三种登录方式，均永久保存）**：
  - **离线登录**：输入玩家名即可，按 Java 规范生成离线 UUID；重启后仍在。
  - **第三方外置登录**：填认证服务器地址（authlib-injector / Yggdrasil 协议，如 `https://littleskin.cn/api/yggdrasil`）、邮箱与密码登录，自动取角色 UUID 与 accessToken；密码不落盘。启动时自动下载并挂载 authlib-injector（官方分发站 + SHA-256 校验），可直接进外置服务器。
  - **微软正版**：默认使用微软官方 Minecraft 公共客户端 ID，登录走系统默认浏览器 + 一次性设备码（`microsoft.com/link`），不会打开启动器内嵌窗口，授权页显示 “Minecraft”，不显示 HMCL。设置里可填自己注册的 Azure Client ID，此时改用系统浏览器 + 本地 `localhost:29111`–`29115` 回调并启用 PKCE。两条流程最终都走 Xbox Live → XSTS → Minecraft Services，并调用 `entitlements/mcstore` 校验是否拥有 Java 版；accessToken 两小时过期，启动前按账号记录的 Client ID 用 refresh_token 自动续期。
  - 账号按 UUID 去重，令牌 / UUID / 认证服务器全部写入 `accounts.json`（Linux/macOS 下自动 `chmod 0600`），重启启动器后账号与登录态都还在。
  - **主界面账号管理**：账号列下方点「账号管理」可切换当前账号、续期微软令牌、强制刷新头像、删除账号（两步确认）；页面脚本只能拿到 `AccountView`，拿不到 accessToken / refreshToken。
- **玩家头像**：优先读取微软 `/minecraft/profile` 或外置登录 `sessionserver` 返回的官方皮肤纹理，本地裁出 8×8 脸层与帽子层，按 UUID 缓存 7 天；拿不到官方纹理时才回落到 MCHeads。离线账号使用内置 Steve/Alex，不发网络请求。
- **皮肤与披风**：微软账号可上传 64×64 / 64×32 PNG 皮肤（Classic / Slim），恢复默认皮肤，读取已拥有披风并装备 / 卸下；上传后立即清理头像缓存。
- **设置 → 微软登录**：微软登录 Client ID 可选。留空使用微软官方 Minecraft 公共客户端（授权页显示 “Minecraft”，不是 HMCL），登录走系统浏览器 + 一次性设备码；如果微软限制或你想显示自己的应用名，填入「个人 Microsoft 账户 + 允许公共客户端 + 本机回调」类型的 Azure Client ID，即可改用系统浏览器 + 本机回调自动返回。
- **内容检索与下载**：Modrinth 与 CurseForge（MCIM 免 key 镜像）双来源，模组 / 整合包 / 光影 / 资源包 / 世界分类；搜索支持按游戏版本过滤（默认当前实例的 MC 版本，可清空），条目带图标，直连失败时由后端代取并缓存。点条目「下载」会先选版本并按当前实例标记兼容性；有实例时可安装到该实例的 `mods` / `shaderpacks` / `resourcepacks` / `saves`，世界压缩包自动解压到 `saves`；也可不选实例，直接「下载到本地」保存原始文件。下载带 SHA-1 校验与断线重试。
- **读取其他启动器的游戏**：实例管理打开后自动扫描一次，也可手动添加目录。扫描会从候选根目录**向下最多 4 层**查找 `versions`，因此可以直接填 `.minecraft`、HMCL/PCL2 的便携文件夹（如 `HMCL-3.17.3`，内部再套 `.minecraft`）、Prism/MultiMC 的单个实例目录或 `instances` 总目录，甚至直接粘 `.../versions`；带引号路径和 `~/` 也会自动展开。扫描会跳过 `libraries`、`assets`、`mods`、`saves` 等大目录，并返回诊断信息：检查了哪些根目录、每个根目录有几个版本目录。缺客户端 jar 的版本也会列出并标「缺少 jar」，但禁用登记/导入，避免导入后才在启动时报错。支持两种接入方式：**原地登记**直接读对方目录（存档、mods、依赖、资源都不复制），**复制导入**把版本目录复制进本启动器（依赖在首次启动时按版本 JSON 补齐）；父版本继承链（Fabric / Quilt / Forge）会自动识别。
- **实例设置**：每个实例可单独选游戏语言（16 种），并可跳过首次启动的旁白 / 无障碍选项页；设置直接写入 `options.txt`（`lang`、`onboardAccessibility`、`tutorialStep`、`skipMultiplayerWarning`），启动前自动兜底，玩家在游戏内改过的语言不会被强行覆盖。
- **下载加速（双线程分开设置）**：单文件分片线程控制一个文件内部按 HTTP `Range` 切多少片（≥1MB 才切，片下限 256KB，服务器不支持时自动退回单连接）；多文件并发线程控制依赖库／资源文件同时下多少个。两者独立可调（1–256，默认 4），设置页会实时估算峰值连接数（文件数 × 分片数）。从旧版升级时只有一个 `download_threads`，会按最多 8 分别作为两个初始值，避免旧配置里的 256 变成 256×256 个连接。全程流式落盘不占内存，SHA-1 校验后原子改名。
- **联机（P2P 联机）**：内置开源 **Terracotta | 陶瓦联机** v0.4.2 内核（基于 EasyTier），入口在顶部导航「联机」。房主先进入存档并对局域网开放，点「创建房间」生成邀请码；房客粘贴邀请码加入，成功后游戏多人列表会自动出现房间，也可用页面给出的 `127.0.0.1:端口` 直连。游戏流量走 P2P，不经过中转服务器；公共节点只协助握手和 NAT 穿透。内核以未修改的独立进程运行，只通过本机回环 HTTP API 通信；首次使用自动下载并做 SHA-256 校验，下载失败时可从「内核目录」手动放置。详见 `THIRD_PARTY_NOTICES.md`。
- **设置**：单文件分片线程、多文件并发线程、内存、JVM 参数、BMCLAPI 镜像优先、背景天气、微软登录 Client ID、额外扫描的其他启动器游戏目录（每行一个）。
- **启动诊断与模组预检**：非 0 退出自动分析日志并给出可读结论；启动前检查重复模组、必需前置缺失、加载器混装和声明冲突。
- **现实天气背景**：天气可选晴 / 阴 / 雨 / 雪 / 沙尘暴 / 霜冻 / 雷暴 / 暴风雪 / 冰雹 / 大风 / 大雾，或自动。自动模式按设备定位 > 城市 > 公网 IP 定位，用 Open-Meteo 取实时天气（WMO 代码 + 降水量 + 风速），结果缓存 60 秒；定位或接口失败会保留上一次结果并最终回落晴天，不影响使用。
- **AI 助手**：可配置 OpenAI 兼容接口。

## 与主流启动器的做法对照

- **微软登录**：HMCL 使用自己的 Azure 应用与 authorization code + PKCE；PCL2 主要走设备码；Prism Launcher 也以 authorization code + 系统浏览器 + 本机回调为主。本启动器默认复用微软官方 Minecraft 公共客户端（授权页显示 Minecraft），走系统浏览器 + v1 Live Connect 设备码，不使用内嵌 WebView；设置里填自己的 Azure Client ID 时，自动切换为系统浏览器 + 本地 `29111`–`29115` 回调 + PKCE。
- **玩家头像**：HMCL（`TexturesLoader.java`）、Prism（`MinecraftAccount.cpp`）和 PCL2（`MySkin.xaml.vb`）都不是直接请求头像 CDN，而是取官方 64×64 皮肤纹理，在本地裁 `(8,8,8,8)` 脸层和 `(40,8,8,8)` 帽子层。本启动器沿用同一做法，只有官方纹理不可用时才用 MCHeads 兜底。
- **下载并发**：Prism 用全局 `NumberOfConcurrentDownloads` 控制同时下载的文件数，单文件主要靠 Range 续传；HMCL 用 `downloadThreads` 控制下载执行器并发，单文件支持 Range 续传。本启动器把「单文件分片」与「多文件并发」拆成两个独立设置，控制更细，同时保留不支持 Range 时自动退回单连接。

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
│   └── assets/bg/             # 11 类天气 × 4 时段，44 张 WebP 背景
├── src-tauri/
│   ├── src/
│   │   ├── main.rs            # 入口与命令注册
│   │   ├── paths.rs           # 数据目录解析
│   │   ├── model.rs           # DTO
│   │   ├── config.rs          # 全局配置
│   │   ├── accounts.rs        # 账号管理（离线 / 第三方 / 微软、令牌续期）
│   │   ├── avatar.rs          # 官方皮肤纹理获取、头像缓存
│   │   ├── profile.rs         # 微软皮肤上传、披风装备与档案读取
│   │   ├── versions.rs        # 版本清单 / 实例 / 下载
│   │   ├── provision.rs       # 依赖供给：库 / 资产 / 原生库 / classpath / 参数
│   │   ├── launch.rs          # 启动命令组装与进程拉起
│   │   ├── java.rs            # Java 检测与便携 JRE 下载
│   │   ├── loaders.rs         # 加载器版本查询与 Fabric/Quilt 安装
│   │   ├── content.rs         # Modrinth / CurseForge 检索、版本选择与内容下载安装
│   │   ├── lan.rs             # 联机：内核下载/启动、本机 HTTP API 封装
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

## 代码签名

发布工作流已内置安装包代码签名，密钥全部走仓库 Secrets，不写进仓库：

| 平台 | Secrets | 说明 |
| --- | --- | --- |
| Windows | `WINDOWS_CERTIFICATE`、`WINDOWS_CERTIFICATE_PASSWORD` | base64 编码的 `.pfx` 代码签名证书；CI 导入证书后用 `signtool` 对 `.exe` / `.msi` 签名并校验 |
| macOS | `APPLE_CERTIFICATE`、`APPLE_CERTIFICATE_PASSWORD`、`APPLE_SIGNING_IDENTITY` | base64 编码的 `.p12` Developer ID Application 证书；Tauri 构建时自动 `codesign` |
| macOS 公证 | `APPLE_ID`、`APPLE_PASSWORD`、`APPLE_TEAM_ID` | App 专用密码；配置后 Tauri 自动提交公证并装订票据 |

未配置对应 Secrets 时构建仍会成功，但该平台产物保持未签名，CI 会输出 `::warning::`。要让 Windows SmartScreen / macOS Gatekeeper 不再拦截，必须使用受信任的代码签名证书；自签名证书无法消除警告。

```bash
# 本地把 pfx 转成 base64（Windows Git Bash / Linux）
base64 -w0 codesign.pfx > codesign.pfx.b64
```

## 数据目录

`~/.config/mcweather-launcher/`（Windows 为 `%APPDATA%\mcweather-launcher`，macOS 为 `~/Library/Application Support/mcweather-launcher`）：`versions/`、`libraries/`、`assets/`、`jre/`、`logs/`、`skins/`、`lan/core/`、`servers/`、`launcher.json`、`accounts.json`。`lan/core/` 存放联机内核，`lan/core.log` 是内核启动日志；`servers/<id>/` 是独立服务端目录，含 `server.jar`、`server.properties`、`eula.txt`、`mods/`、`plugins/`、`logs/`、`backups/` 和世界。

## 尚未接入

- Fabric / Quilt + OptiFine 的组合整合包安装（需要 OptiFabric 兼容层；Forge / 原版 + OptiFine 已在 0.8.2 支持）
- 服务器端口自动递增、防火墙规则提示与 RCON 管理
- 定时备份与备份云同步（当前只支持手动立即备份）
- Windows / macOS 产物签名：没有可用证书，SmartScreen 与 Gatekeeper 会提示

# MC Weather Launcher v0.15.0 更新说明

## 全平台录屏

- 桌面端新增「录屏」页：一键录制整个桌面（包含 Minecraft 游戏窗口），后台独立 ffmpeg 进程录制，切换页面或让游戏窗口置前都不会中断。
- 支持 30 / 60 FPS、高（CRF 18）/ 中（CRF 23）/ 低（CRF 28）画质与原始 / 1080p / 720p / 480p 分辨率。
- 停止后输出 H.264 + yuv420p MP4（`-movflags +faststart`），保存在启动器数据目录 `recordings/`；页面提供录像列表、删除、打开目录。
- 状态栏显示 `● REC mm:ss` 计时；录屏中页面按钮变为「停止录屏并保存」。
- 平台采集方式：
  - Linux / Wayland（XWayland）：`ffmpeg -f x11grab`
  - Windows：`ffmpeg -f gdigrab -i desktop`
  - macOS：`ffmpeg -f avfoundation`，自动探测屏幕设备索引（首次需授予屏幕录制权限）
- 未安装 ffmpeg 时给出各平台安装命令：`sudo apt install ffmpeg` / `winget install Gyan.FFmpeg` / `brew install ffmpeg`。

## 手机版功能补齐（Android / iOS 0.16.0）

Android 与 iOS 启动器主菜单新增「工具箱」入口，共用同一套手机工具箱界面，补齐桌面版已有功能：

- 录屏：Android 使用 MediaProjection + 前台服务（切到游戏后继续录制，输出 H.264 MP4 到工具箱录屏目录）；iOS 使用 ReplayKit 直接写入 MP4，支持在列表里分享/删除。
- 音乐播放器：本地音乐扫描与播放、同名 `.lrc` 滚动歌词；在线搜歌支持网易云与 iTunes，在线流式播放不下载，并自动获取歌词；网易云歌曲可下载到工具箱音乐目录。
- 地图管理：列出存档、导入 zip（支持多地图压缩包与同名自动备份）、导出 zip、重命名、删除。
- 游戏优化：低内存 G1GC 参数、启动线程调优（按 CPU 核心数）、GC 调优开关（写入 JVM 启动参数）；一键优化 `options.txt` 画质；Sodium / Lithium / FerriteCore / EntityCulling 性能模组一键安装（Modrinth）。
- URL 整合包安装：支持直链下载 `.zip` 与 Modrinth `.mrpack`（解析 index 下载文件并解压 overrides），也支持从本地文件导入。
- AI 启动诊断：读取最近一次 `latest.log` 与崩溃报告，本地规则识别内存不足、Java 版本不匹配、缺前置/模组冲突、Mixin 失败、图形驱动错误等，并用中文给出修复建议；可配置 OpenAI 兼容接口进一步分析。

## 验证

- `node --check frontend/js/app.js`
- `cargo test` / `cargo clippy --all-targets -- -D warnings`
- Xvfb 实测：开始录屏 → 停止 → 生成可被 ffprobe 解析的 MP4；录屏页与状态栏 REC 计时显示正常。

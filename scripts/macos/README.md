# macOS 启动脚本使用说明

适用于 **MC Weather Launcher 0.9.x**（Tauri 2 / 未签名未公证的 dmg）。脚本会自动处理 Gatekeeper 隔离，并支持按芯片架构下载安装。

## 一、首次使用

> 用 `git clone` 拉取仓库时，脚本已带可执行位，下面的 `chmod` 可跳过；只有从浏览器单独下载 raw 文件时才需要执行权限。

下载后文件在 `~/Downloads`，先去掉隔离标记（浏览器下载的文件再补一条执行权限）：

```bash
chmod +x ~/Downloads/start-mc-weather-launcher.command   # 仅浏览器单独下载时需要
xattr -d com.apple.quarantine ~/Downloads/start-mc-weather-launcher.command
```

Step 2：双击文件即可运行。以后也可以直接拖进终端回车。

## 二、常用命令

```bash
# 启动（自动清除隔离属性）
./start-mc-weather-launcher.command

# 还没安装：自动下载对应架构 dmg 并装到 ~/Applications
./start-mc-weather-launcher.command --install

# 启动并把输出写入日志（排查闪退用）
./start-mc-weather-launcher.command --log

# 只看 Gatekeeper 状态，不启动
./start-mc-weather-launcher.command --diag

# 只修复隔离属性
./start-mc-weather-launcher.command --fix

# 卸载
./start-mc-weather-launcher.command --uninstall
```

## 三、脚本做了什么

| 环节 | 行为 |
|---|---|
| 架构识别 | 用 `hw.optional.arm64` 判断真实硬件，避免 Rosetta 下误判成 Intel |
| 定位应用 | 依次查脚本同目录、`/Applications`、`~/Applications`、已挂载的 dmg |
| 隔离修复 | `xattr -dr com.apple.quarantine`，权限不足时提示加 `sudo` |
| 签名说明 | 读取 `codesign` 结果，区分未签名 / ad-hoc / 开发者证书 |
| 启动 | `open` 拉起，2 秒后检测进程是否存活 |
| 日志 | `--log` 直接执行 `Contents/MacOS` 内二进制，输出写入 `~/Library/Logs/MCWeatherLauncher/launcher.log` |
| 安装 | 从 GitHub API 取最新 dmg，API 限流时自动改解析 `expanded_assets` 页面 |

## 四、常见问题

**双击提示「无法打开，因为来自身份不明的开发者」**
这是 `.command` 文件自身被隔离，不是启动器的问题。右键 →「打开」，或执行第一节里的 `xattr -d`。

**启动后没有窗口**
用 `--log` 启动，再看 `~/Library/Logs/MCWeatherLauncher/launcher.log` 的末尾；也可以用 `--diag` 确认应用路径与架构是否匹配（Apple 芯片误装 x64 包会明显变慢或异常）。

**下载了错误架构**
CPU 架构与 dmg 必须一致：Apple 芯片选 `aarch64.dmg`，Intel 选 `x64.dmg`。`--install` 会自动选。

**实例数据在哪**
`~/Library/Application Support/com.mcweather.launcher`，卸载时不会删除。

## 五、关于签名

当前 dmg 未签名、未公证，所以脚本用清除隔离属性的方式让应用可运行。这只是本机绕过 Gatekeeper，**不等于代码签名**：其他用户下载后仍会遇到同样的提示。要彻底解决，需要 Apple Developer 账号（Developer ID 证书 + 公证 + stapler 打钉）。

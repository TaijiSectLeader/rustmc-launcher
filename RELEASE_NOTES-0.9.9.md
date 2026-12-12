# MC Weather Launcher 0.9.9

## 服务器备份与还原

- 服务器页新增「备份」标签：一键备份、刷新、恢复、删除。
- 备份为 zip，包含世界、模组、插件和配置；不包含 `logs/`、`libraries/`、`versions/`、`cache/`、`crash-reports/`、`server.jar`，避免备份体积失控。
- 备份文件存放在 `servers/<id>/backups/backup-<millis>.zip`，列表显示时间与大小。
- 恢复前会自动再备份一次当前状态，再清空备份里存在的世界 / 模组 / 插件 / 配置目录并解压，避免残留旧文件。
- 服务器运行中拒绝恢复，防止世界写到一半。

## 玩家管理

- 服务器页新增「玩家」标签：白名单、管理员 OP、封禁名单三栏。
- 支持添加 / 移除白名单、设为 / 取消 OP、封禁 / 解封，封禁可填写原因。
- 服务器运行中通过控制台命令执行，停止时直接读写 `whitelist.json` / `ops.json` / `banned-players.json`。
- 正版模式向 Mojang 查询 UUID，离线模式使用 `OfflinePlayer:<name>` 生成的离线 UUID。
- 白名单总开关直接修改 `server.properties` 的 `white-list`。

## 崩溃自动重启

- 服务器「运行设置」新增「异常退出后自动重启」，默认开启。
- 非主动停止且进程异常退出时，最多连续重启 3 次，每次间隔 5 秒。
- 状态栏与提示会显示正在重启第几次；连续失败或超过上限时提示原因，不再无限重启。

## 控制台与日志

- 控制台改为增量渲染：只追加新日志行，长时间开服不再因反复重绘整块日志而卡顿。
- 日志超过 2000 行时一次裁剪到 1800 行并重建，保留最近内容。
- 「清空显示」仍会完整重绘，不影响日志文件。
- 读取日志改为从文件末尾回读，最多回读 2MB，大日志不再整份读入内存。
- `latest.log` 超过 8MB 自动轮转为 `logs/archive-<millis>.log`，最多保留 5 份。

## 验证

- `cargo check --all-targets` 通过。
- `cargo clippy --all-targets -- -D warnings` 通过。
- `cargo test --bin mc-weather-launcher server::tests`：13 passed / 0 failed。
- `node --check frontend/js/app.js` 通过。
- Linux 实机验证：服务器页 7 个标签正常；备份可创建、列表显示 6.8MB、恢复前自动再备份；玩家页可添加白名单、设 OP、封禁；强制杀死 Paper 服务端后自动重启成功；停止服务器后进程退出。

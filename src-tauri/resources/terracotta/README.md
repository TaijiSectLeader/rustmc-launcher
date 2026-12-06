# 掏挖联机内核说明

「掏挖联机」的 P2P 内核使用开源项目 **Terracotta | 陶瓦联机** v0.4.2，基于 **EasyTier**。

- 上游：https://github.com/BurningTNT/Terracotta
- 版本：v0.4.2
- 许可：GNU Affero General Public License v3.0 or later（见同目录 `LICENSE`），并带有上游 README 中的例外条款。
- 集成方式：启动器以**未修改的独立进程**运行内核，只通过其回环 HTTP API（`127.0.0.1` 随机端口）创建/加入房间，不静态或动态链接到内核。对应 AGPL 例外条款第 1、2 项。

默认不把内核二进制提交进仓库：首次打开「掏挖联机」时，启动器会从固定版本下载发行包并用 SHA-256 校验，放到用户数据目录的 `lan/core/`。如果要在离线环境打包，可把对应平台的官方发行包解压到本目录后再构建；启动器会优先使用这里的内核文件。

# MC Weather Launcher v0.10.2

本版只修普通版的 Java 运行时下载速度，Pro 版继续冻结，不构建、不发布。

## Java 下载慢的根因

- 代码里的清华 TUNA Adoptium 镜像地址写成了 `jre/<系统>/<架构>/`，而镜像站实际是 `jre/<架构>/<系统>/`。
- 镜像目录因此一直 404，启动器静默回退到 `api.adoptium.net`；该接口会重定向到 GitHub Release，国内网络下经常只有几十 KB/s，甚至连接中断。
- Java 下载还使用了单独的 HTTP 客户端，没有统一的连接/读取超时。

## 修复

- 修正 TUNA 镜像路径为 `/Adoptium/<major>/jre/<arch>/<os>/`。
- Java 下载始终优先尝试 TUNA；TUNA 不可用时才回退官方 Adoptium，不再受“优先 BMCLAPI”开关影响。
- 改用下载内核的统一 HTTP 客户端，带连接超时与读取超时。
- 保留多线程分片、流式解压和失败换源逻辑。
- 新增镜像路径单元测试与真实 JRE 下载端到端测试。

## 实测

- 本机通过 TUNA 下载 Java 21 JRE（约 50MB）并完成解压：`2.90s`。
- 下载后的 `java -version` 正常：Temurin `21.0.13.1+2`。
- `cargo test -- --skip e2e`：137 passed，0 failed。
- `cargo clippy --all-targets -- -D warnings`：通过。

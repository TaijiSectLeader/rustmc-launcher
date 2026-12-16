# MC Weather Launcher v0.10.8

本版围绕「把游戏内存占用压低」重做了内存默认值和 JVM 优化参数，做法对照了 HMCL 的源码。

## 为什么以前内存降不下来

- 启动器一直给 Java 传 `-Xms<最小内存>`（旧默认 8GB 机器 2048MB、16GB 机器 3072MB）。堆一旦长到这个下限就不会再还给系统，空闲时任务管理器里也一直占着。
- 旧版「性能优先」默认加 `-XX:+DisableExplicitGC`，模组主动释放内存时会被忽略；旧版「极致帧数」自动开 `AlwaysPreTouch` + ZGC，前者把整个堆都驻留进物理内存，后者本身更吃内存。
- HMCL 默认只传 `-Xmx`，不传 `-Xms`，G1 会按需扩堆、GC 后自动 uncommit，所以同样场景下常驻内存明显更低。

## 内存默认值

- **初始内存默认 0（按需）**：0 表示不传 `-Xms`，堆从很小的初始值按需增长，GC 后自动还给系统。设置页、实例设置都可填 0；最大内存仍然照常限制上限。
- 升级时自动迁移：如果配置里的最小内存还等于旧版推荐值（没被手动改过），启动器会自动改成 0；自己改过的值保持不动。
- 推荐值改为「初始 0 + 原来的最大内存推荐」，说明文字同步更新。

## JVM 优化参数（对照 HMCL）

- G1 参数与 HMCL 默认生成的优化项一致：`G1MixedGCCountTarget=5`、`G1NewSizePercent=20`、`G1ReservePercent=20`、`G1HeapRegionSize=32m`、`MaxGCPauseMillis`，并补齐对应的 `UnlockExperimentalVMOptions` / `UnlockDiagnosticVMOptions`。
- 自动 GC 统一用 G1；ZGC 只在手动选择时启用（提示里注明更占内存）。
- 不再自动打开 `AlwaysPreTouch`，只在手动勾选时添加；并提示它会显著提高内存占用。
- 不再默认加 `DisableExplicitGC`。
- Java 25/26 打开紧凑对象头 `-XX:+UseCompactObjectHeaders`（对象头 12–16 字节压到 8 字节，与 HMCL 一致）。
- **新增「低内存」档位 / 一键卡片**：在 G1 基础上调低 `MaxHeapFreeRatio=40`、`MinHeapFreeRatio=10`，Java 12+ 打开 `G1PeriodicGCInterval=60000`——游戏空闲约 60 秒后触发一次会收缩堆的 GC，把空出来的内存还给系统（Java 8 不传该参数）。

## 实测（本机 JRE 21，2048MB 上限，模拟分配约 1GB 后全部丢弃再 GC）

| 参数组合 | GC 后已提交堆 | 进程常驻内存 RSS |
|---|---|---|
| 旧「性能优先」（`-Xms512M` + `DisableExplicitGC`） | 1542 MB | 656 MB |
| 旧「均衡」（`-Xms512M`） | 512 MB | 465 MB |
| **新「低内存」（不传 `-Xms` + 空闲收缩）** | **128 MB** | **157 MB** |
| 手动 `-Xms512M` + 同样新参数 | 512 MB | 499 MB |

可见「固定初始堆」是内存降不下来的主因，新参数在空闲后还能进一步把已提交堆压到 128MB 左右。

## 其他

- 版本号更新到 0.10.8。
- 新增/更新单元测试覆盖：HMCL 同款 G1 参数、低内存档参数、Java 8 不带 `G1PeriodicGCInterval`、Java 25/26 紧凑对象头、`-Xms` 为 0 时不传 `-Xms`、旧推荐值迁移。
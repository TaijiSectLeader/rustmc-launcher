# v0.2.5 实例隔离目录验证

- 构造一个外部实例：`game_root=/tmp/ext-mc/.minecraft`，公共目录有
  `mods/public-only.jar`，版本隔离目录
  `versions/external-test/mods/isolated-test.jar`。
- 打开「管理内容」后，顶部显示
  `外部实例 · 版本隔离目录：/tmp/ext-mc/.minecraft/versions/external-test`，
  列表只有 `isolated-test.jar`，没有 `public-only.jar`。
- 证明外部实例默认读取自己的版本目录，不再回落到 `.minecraft` 公共 mods。
- 测试完成后已删除临时实例，不影响用户数据。

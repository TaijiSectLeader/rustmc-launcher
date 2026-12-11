# MC Weather Launcher v0.8.1

这一版集中修启动前模组预检的误报：已安装的前置因为元数据解析问题被当成“没有安装”。

## 主要修复

- **Forge 行内注释解析**：`modId="jei" #mandatory` 现在会正确解析为 `jei`，不会把 `#mandatory` 拼进 mod id。此前 JEI、Placebo、Cupboard 等已安装前置会因此被误报缺失。
- **Jar-in-Jar 前置识别**：递归读取 Forge `META-INF/jarjar` 和 Fabric `META-INF/jars` 内置的依赖 jar。Create 内置的 Flywheel、Artifacts 内置的 Expandability 现在都能被识别。
- **一个 jar 多个 mod id**：支持 Forge 的多个 `[[mods]]`，例如 Embeddium 同时声明的 `rubidium` 兼容 id；也支持 Fabric 的 `provides` 别名。
- **版本差异不再等于缺失**：前置按 mod id 匹配，同一个前置的不同版本不会被误判成“没有安装”。
- **依赖重复提示去重**：同一个 jar 的多个 mod 声明同一个前置时只提示一次。

## 验证

- `cargo test -- --skip e2e`：106 passed / 0 failed / 7 ignored。
- `cargo clippy --all-targets -- -D warnings`：通过。
- `node --check frontend/js/app.js`：通过。
- 真实 Create 整合包（106 个 jar、104 个可识别模组）回归：预检问题从 11 条降到 3 条。
  - 已消除的误报：JEI、Placebo、Cupboard、Flywheel、Expandability，以及带行内注释的 `forge` 依赖。
  - 剩下 3 条是真实问题：2 个 Fabric 模组（Iris、WaterMedia）装进 Forge 实例，以及 Iris 需要的 Sodium 不在 mods 目录。

## 已知限制

- 预检只按 mod id 判断前置是否存在，不校验版本范围是否真的满足；版本差异不会被误报为缺失，但也不会额外提示版本不匹配。
- 只扫描 `mods` 目录，不检查资源包、光影和服务器端专属依赖。
- Windows 已做启动、登录与基础操作验证；macOS 仍只有 CI 构建结果，未在真机点过。
- Windows / macOS 产物仍未签名，SmartScreen 和 Gatekeeper 会提示。

# MC 天气启动器 v0.7.0

这一版把「下载与内容生态」从“能装”补到“装之前就知道会发生什么”。

## 主要更新

- **搜索信息更完整**：Modrinth / CurseForge 结果卡片显示下载量、作者、更新时间、支持的 Minecraft 版本与加载器；与当前实例不匹配时标「可能不兼容」。支持加载器筛选与相关度 / 下载量 / 最新发布 / 最近更新排序，搜索框可用中文别名（小地图、背包、机械动力、钠、苹果皮等）。
- **下载队列**：连续安装多个模组或整合包不再互相打断，任务按顺序排队执行；可取消尚未开始的任务、失败重试，运行中的任务继续完成。
- **安装前预览**：模组 / 资源包 / 光影先解析主文件、必需前置、体积、目标目录与已存在文件；有硬冲突时禁止安装。拖入本地 `.mrpack` / `.zip` 先显示包名、版本、MC 版本、加载器、文件数与体积，确认后再安装。
- **已安装内容更新追踪**：安装时记录项目与版本来源；内容管理页「检查更新」可发现新版本，行内显示「可更新」标记与更新按钮，先下载新文件成功再删除旧文件，失败不破坏旧版本。
- **整合包导出双格式**：支持 Modrinth `.mrpack` 与 CurseForge `.zip`，可按模组、配置与脚本、资源包、光影、options.txt / servers.dat、存档分类勾选导出内容。
- **窗口与布局**：默认 1240×780，最小 980×660；下载页筛选在窄窗口下换行，不再裁掉搜索按钮。

## 验证

- `cargo check` / `cargo check --tests` / `cargo clippy --all-targets -- -D warnings` 通过。
- `cargo test -- --skip e2e`：95 passed，0 failed，7 ignored。
- `node --check frontend/js/app.js` 通过。

## 已知限制

- 已开始的文件下载尚不能中断，取消只对排队中的任务生效。
- 更新检查一次最多扫描 40 个已记录内容，且为串行网络请求，内容很多时需要等待。
- 冲突预检目前基于版本声明的 incompatible 关系与已装文件，不是在线冲突规则库。
- CurseForge 导出写入 `manifest.json` 与 `overrides/`，文件清单留空，导入端会按 overrides 内容还原。

## 产物

- `MC.Weather.Launcher_0.7.0_amd64.AppImage`
- `MC.Weather.Launcher_0.7.0_amd64.deb`
- `mc-weather-launcher_0.7.0_linux-x86_64`（Linux 裸二进制）
- `MC.Weather.Launcher_0.7.0_x64-setup.exe` / `MC.Weather.Launcher_0.7.0_x64_en-US.msi`（Windows）
- `MC.Weather.Launcher_0.7.0_x64.dmg` / `MC.Weather.Launcher_0.7.0_aarch64.dmg`（macOS）

全部平台由 GitHub Actions 的 v0.7.0 tag 构建，Linux AppImage 已在 Xvfb 下实测启动并显示 1240×780。
完整校验值见发布页 `SHA256SUMS-0.7.0.txt`。

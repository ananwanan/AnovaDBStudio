# 安装、升级与恢复

本页的安装包和「关于」更新入口适用于原版 Tauri。使用独立的 `anovadbstudio-gpui` 时，请参阅[配置迁移、签名更新和程序备份恢复](native-workbench.md)。两个版本共用系统凭据键，分别保存布局和连接配置。

发布工程的工件可在维护者授权发布后从 GitHub Releases 下载。Actions 里的构建工件用于测试，应按运行记录核对签名和状态。先确认系统和处理器架构，再从同一 Release 的 `SHA256SUMS.txt` 或验证工件中的 `SHA256SUMS-*.txt` 核对校验值。 [AnovaDBStudio Releases](https://github.com/ananwanan/AnovaDBStudio/releases)

| 系统 | 安装方式 |
| --- | --- |
| Windows x64 | 双击 MSI 或 NSIS EXE。后者默认安装到当前用户，并创建开始菜单快捷方式。 |
| Windows ARM64 | 使用标注 ARM64 的 NSIS EXE。ARM64 MSI 暂无打包目标。 |
| Debian / Ubuntu | 用 `sudo apt install ./<包名>.deb` 安装，让系统解析 GTK 和 WebKitGTK 依赖。 |
| Fedora / RPM 系发行版 | 用 `sudo dnf install ./<包名>.rpm` 安装。先确认系统提供 WebKitGTK 4.1。 |
| Linux x86_64 AppImage | 赋予 AppImage 执行权限后运行。若系统缺少 FUSE 2，安装发行版对应运行库，或使用该发行版支持的安装包。 |
| macOS 11 或更高版本 | 打开与 Intel 或 Apple Silicon 匹配的 DMG，把 AnovaDBStudio 拖到应用程序目录。 |

Windows 安装器检查 WebView2 Evergreen 并在需要时引导安装；联网受限的组织可提前部署对应架构的离线官方运行库。Linux 发布包在 Ubuntu 24.04 系列环境构建，仍需在目标发行版验证其 WebKitGTK 4.1 和 glibc 兼容性。ARM64 Linux 当前产物为 deb 和 rpm。 [Tauri 系统依赖](https://v2.tauri.app/start/prerequisites/) · [WebView2 下载](https://developer.microsoft.com/microsoft-edge/webview2/)

## 从旧标识升级

项目现统一使用 AnovaDBStudio，主程序为 `anovadbstudio` / `anovadbstudio.exe`。为兼容原有配置，当前 bundle identifier `cc.ananwanan.anandb`、旧版 WebView 存储键和系统凭据服务名称保留不变。安装包、可执行文件和应用目录名称已经变化；覆盖安装、快捷方式、旧版卸载条目及凭据恢复仍需在各目标平台实测。升级前请保存 SQL 草稿，备份配置，并保留旧版安装包；不要在确认新版可恢复数据之前删除旧版配置。

旧预览版的应用标识为 `com.ananwanan.anandbstudio`。升级前关闭旧版并保留其安装包和用户配置。Windows 和 Linux 若已有旧版 WebView 本地数据目录，新版会原地复用该目录，以保留主题、Dockview 布局和由旧版保存的 SQL 草稿。两个版本避免同时使用该 WebView 配置。安装器身份变化后，旧版的卸载条目可能继续存在。完成恢复确认后可单独卸载旧应用。

macOS 的 WebKit 配置由系统按应用标识管理。升级前在原版中把要迁移的 SQL 草稿保存成 SQL 文件，记录主题和工作台布局，再安装新版并打开已保存的文件或粘贴 SQL 文本。旧应用和旧 WebKit 数据保留，用于找回未转移的内容。确认恢复完成后，由用户决定何时卸载旧应用。

安装器移除应用文件和快捷方式，保留用户选择的 SQLite 数据库和应用数据。应用不默认关联 `.db`、`.sqlite` 或 `.sql`，避免改变系统中现有的文件打开方式。

## 更新

在应用顶部选择「关于」。启用签名更新的安装会显示检查按钮。选择「检查更新」，查看版本和发布说明，再下载。下载完成后，应用验明包与公告版本的签名，随后由用户确认安装和重启。保留未提交的修改时，退出保护会提示处理。

普通开发包、无签名配置的包及由 deb/rpm 安装的程序默认关闭应用内更新。系统包通过原安装渠道升级。下载失败时可以从同一对话框重试。 [签名与发布流程](../release/maintainer.md)

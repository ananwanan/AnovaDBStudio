# AnovaDBStudio GPUI · Windows x64 预览版

这是原生 GPUI 便携预览包，应用构建版本为 0.1.0，预览批次见 `package-manifest.json`。不需要 Node.js、Rust 或 WebView2。项目采用 Apache-2.0，第三方声明见 `THIRD-PARTY-NOTICES.md`。

## 运行

1. 将 ZIP 完整解压到当前用户可写的目录，不要在 ZIP 内运行。
2. 需要 Windows x64、可用的 D3D11 图形驱动和 Microsoft Visual C++ v14 x64 运行库。本轮验收系统为 Windows 11；Windows 10 与 Windows ARM64 尚未验收。缺少运行库时，使用[微软官方下载页](https://learn.microsoft.com/zh-cn/cpp/windows/latest-supported-vc-redist)安装最新 x64 版本。
3. 双击 `Start-Preview.cmd`。它先检查运行库文件，再使用包内 `profile` 目录启动。启动入口不会自动下载或安装依赖。
4. 首次试用选择「打开示例」，在临时 SQLite 库中验证查询和编辑。连接自己的数据库前先保留独立备份。

本包未做 Authenticode 签名，自动更新关闭。校验和用于检查文件完整性，不等同于发布者签名。如果系统阻止执行，不要关闭系统安全设置；记录提示并联系维护者。

直接双击 `anovadbstudio-gpui.exe` 会沿用原有 `%APPDATA%\cc.ananwanan.anandb` 配置。为隔离试用，请使用上述启动入口，或从终端明确传入 `--profile-dir "配置目录绝对路径"`。该选项隔离工作台偏好、连接元数据、片段和日志；系统凭据库、数据库文件和手动选择的文件不在隔离范围内。预览测试无需保存系统凭据。

## 校验

下载 ZIP 和同次发布的 `SHA256SUMS.txt`。PowerShell 执行 `Get-FileHash -Algorithm SHA256 "ZIP完整路径"`，与清单核对。包内 `FILES.sha256` 覆盖所有初始文件；`package-manifest.json` 记录程序散列、依赖、源码输入散列和构建来源。运行后新建的 `profile` 不属于初始包清单。

## 升级、回退与移除

1. 保存 SQL、提交或放弃草稿并正常退出。未提交的草稿不会保存在配置里。
2. 将新包解压到另一个新目录，保留旧包。先用新包自带的空配置检查启动；需保留设置时，退出所有实例，再复制旧包的 `profile` 到新包。不要覆盖现有新配置，不要同时用两个实例写同一个配置目录。
3. 回退时退出新程序，启动保留的旧包与其原始配置。程序回退不能撤销已经提交的数据库更改。数据库恢复应使用独立备份。
4. 删除便携目录即可移除程序。需保留的 `profile` 应先另行备份。外部数据库、默认配置目录和系统凭据不随便携目录删除。

本轮验证会使用同一候选程序的两个独立目录演练配置复制与回退；这不代表不同历史版本的迁移已通过。功能操作见 `USER-GUIDE.md`，已知限制见 `RELEASE-NOTES.md`。

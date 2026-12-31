# AnovaDBStudio GPUI 0.1.0 · Windows Preview 1

面向 Windows x64 的原生便携预览版。发布时应设为 GitHub Pre-release，标签建议 `v0.1.0-gpui-preview.1`，不要替代稳定版或上传到自动更新渠道。程序内部构建版本仍为 0.1.0，与两个桌面 Cargo 清单及 package.json 一致。

## 包含

- SQLite、PostgreSQL、MySQL 和 MariaDB 工作台，SQL 编辑、类型化结果、受控数据编辑和结构工具。
- 原生停靠、右键菜单、多文件拖入、配置迁移预览及本地生命周期记录。
- Windows x64 release 程序、独立配置启动入口、Apache-2.0 项目许可、第三方声明和许可全文、文件清单及 ZIP SHA-256。
- 修复 Windows 系统文件对话框导致的退出：工作台改用异步文件选择，并避开 GPUI 0.2.2 未实现的 Windows 显示句柄接口。选择期间保持工作台忙碌保护，取消后恢复操作。

## 本次交付边界

- 这是未签名便携预览版，自动更新关闭；不包含 MSI/NSIS、代码签名或正式签名更新清单。
- Windows 11 x64 为本轮验收平台；Windows 10、ARM64、Linux 和 macOS 不在此次预览验收范围。
- Windows 系统输入法、多显示器、外部文件拖动取消、不同图形驱动和全新系统环境仍需扩大覆盖。自动图形检查不等同于人工桌面验收。
- 实际网络下 TLS、SSH、系统凭据、断网恢复组合及长时间大数据压力仍需验证。数据库 CI 的通过不等同于所有生产环境验证完成。
- 更新和回退通过保留独立程序目录及配置副本进行。不得把同版本目录切换演练描述为跨版本升级验证。
- `--profile-dir` 不隔离系统凭据库或外部数据库。已提交的写入不会因程序回退而撤销。

详细命令、结果与未验收项目见仓库 `docs/acceptance/WINDOWS-GPUI-PREVIEW.md`。发布时将本说明、最终 ZIP 和 `SHA256SUMS.txt` 用于上述 Pre-release；不要将本地预览验收表述为稳定版或全平台验收。

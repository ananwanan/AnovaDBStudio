# M5–M10 验证与发布前事项

## GPUI 原生版

Windows x64 预览批次的系统文件对话框崩溃修复、实际桌面操作和最终 ZIP 验收单独记录在 [Windows GPUI Preview 1](acceptance/WINDOWS-GPUI-PREVIEW.md)。该局部验收不关闭下列跨平台与稳定发布事项。

[原生工作台验收](acceptance/GPUI.md)覆盖隐藏窗口、临时 SQLite、真实回环服务、配置迁移和测试签名。以下项目仍需独立验证。

- 在真实网络中串联 TLS、SSH、系统凭据保存及删除和桌面文件对话框，核对远程查询取消或断网后的连接状态。已单独验证适配层 DDL、网格冲突及 JSONL 导入导出。
- Windows 已做 125% 缩放下的定向拖放测试，Linux 已在 Xvfb 启动，macOS Intel 已通过编译、链接和自动化测试。仍需在实体桌面上检查输入法、系统剪贴板、多显示器、图形驱动、字体、文件对话框及系统凭据。macOS 另需图形窗口验收和 Apple Silicon 最新提交复验。
- 从系统文件管理器将多个 SQLite 和 SQL 文件拖入首页、普通面板及浮动面板，核对只读标记、脚本目标、无效文件提示与拖动取消。复核右键菜单在窗口边缘、滚动区域和不同缩放下的定位及焦点恢复。
- 对索引、分页、完整快照和大图执行长时间内存、帧延迟与临时文件回收检查。记录最慢场景及测试数据分布。
- 使用真实 WebView 配置和系统文件对话框复核导出、导入预览与确认。在受保护的签名环境验证便携版 HTTPS 下载、平台签名、升级和手动恢复。独立原生安装包及正式发布仍待验收。

## 已执行

| 检查 | 结果 |
| --- | --- |
| `cargo fmt --all -- --check` | 通过。 |
| `cargo clippy --locked --workspace --all-targets --all-features -- -D warnings` | Linux 集成工作区通过，包含签名更新功能的编译检查。 |
| `cargo test --locked --offline -p anovadbstudio --lib -- --test-threads=1` | Linux 原生适配层 29 项通过，包含 SQLite 恢复协调、SSH 文件授权、诊断、远程导入和导出边界。通过在本地用户空间提供缺失的 GTK/WebKitGTK 开发文件并映射系统运行库完成链接。 |
| SQLite 驱动回归 | 36 个单元测试、4 个浏览集成测试和 7 个文件工具集成测试通过。数据编辑全套中 6 项通过，历史取消用例有一次收到 `Expired` 而预期 `Cancelled`。最终分支单独复跑通过；基线分离工作树曾单独通过。按原任务约定暂缓该历史问题的专项修复。 |
| PostgreSQL 17.12 | 本地集成分支 6 项实时测试通过，覆盖类型、DDL、并发、取消、视图重建及 TLS 主机名。 |
| MySQL 8.4.13 | 本地集成分支 7 项服务端和 1 项触发器测试通过，包括结构比较、事务编辑、取消及单语句视图预览。 |
| MariaDB 11.4 | 里程碑分支 5 项基础服务端和 1 项 TLS 测试通过。最新服务端与触发器套件已在下述 MariaDB 11.4.10 CI 全量通过。 |
| 结果导出、SSH 与扩展 | 查询 crate 4 项单元测试、扩展注册表 2 项单元测试、SSH 2 项单元和 3 项环回集成测试通过。 |
| `pnpm typecheck`、`pnpm lint`、`pnpm test --maxWorkers=2`、`pnpm build` | 最终前端 39 文件、120 项通过。构建完成。Vite 提示部分产物超过 500 kB。较早高并发测试中一个已有 AG Grid 等待用例超时，最终全套通过。 |
| `node --test scripts/m05-security.test.mjs`、`node scripts/release/check-release.mjs` | 4 项 IPC 安全审计和 3 项发行脚本检查通过。发行检查包含包清单、校验和与无效签名元数据。 |

## 最新集成修复与 CI 验证（2026-12-15）

[2026-12-12 集成运行](https://github.com/ananwanan/AnovaDBStudio/actions/runs/48954911801) 中 MySQL 8.4.7 与 MariaDB 11.4.10 均在 Grid 编辑用例的直接 TRIGGER 权限检查失败，PostgreSQL 通过。[`e7d2d62`](https://github.com/ananwanan/AnovaDBStudio/commit/e7d2d62c8d861deaaeede0430b5d7541995e3557) 修复字面 Schema 授权转义，保留无触发器检查并补充回归断言；MySQL 临时夹具允许 binary log 下的触发器 DDL。后续 `c93e2d49` 仅修复 Rustfmt 格式。

2026-12-15，PR [#14](https://github.com/ananwanan/AnovaDBStudio/pull/14) 的代码提交 [`c93e2d49`](https://github.com/ananwanan/AnovaDBStudio/commit/c93e2d4936ff9e92467ba378ad68c8ac735bb87e) 完成三套 GitHub Actions 工作流，共 15/15 Jobs 通过。

| 工作流 | Jobs | 验证范围 |
| --- | --- | --- |
| [Database integration](https://github.com/ananwanan/AnovaDBStudio/actions/runs/49492009147) | 3/3 | MySQL 8.4.7、MariaDB 11.4.10 各 7 项服务端和 1 项触发器测试；PostgreSQL 17.7 的 6 项实时测试；共 22 项。 |
| [Development validation](https://github.com/ananwanan/AnovaDBStudio/actions/runs/49492009320) | 6/6 | Windows、Ubuntu、macOS 的前端类型检查、Lint、测试、构建、IPC 审计、Rustfmt、Clippy、Rust workspace 测试及桌面构建。 |
| [Desktop packages](https://github.com/ananwanan/AnovaDBStudio/actions/runs/49492009127) | 6/6 | Windows x64/ARM64、Linux x64/ARM64、macOS Intel/Apple Silicon 测试包构建。 |

该记录仅证明上述代码提交的 CI 结果，不代表桌面人工验收、真实签名、公证或正式发布完成。复杂通配符授权、角色继承及 MySQL `partial_revokes` 保持保守权限策略，参见 [构建与测试](developer-guide/build-and-test.md)。

## 并发回归修复（待 CI 验证）

文档提交 `20ba30d` 的 [Database integration](https://github.com/ananwanan/AnovaDBStudio/actions/runs/49498579693) 出现 PostgreSQL 目录反解析期间的 `XX000: could not open relation with OID`；[Development validation](https://github.com/ananwanan/AnovaDBStudio/actions/runs/49498579581) 出现 SQLite 编辑关闭竞态，将已经入队的取消请求误报为 Expired。此前 15/15 Jobs 通过的记录仅适用于 `c93e2d49`。

- PostgreSQL：自动提交模式用只读一致快照读取目录，已知 OID 消失错误回滚后最多刷新一次完整快照；用户手动事务通过保存点保护，已知竞态仅在同一事务内重新读取一次，不自动提交、回滚整笔事务或重放用户 SQL。持续并发 DDL 仍可能返回真实错误；不吞掉其他 SQLSTATE 或内部错误。
- SQLite：已入队编辑的取消/超时判定优先于会话失效；关闭连接清理会话时使用 release/acquire 同步。增加确定性队列关闭回归用例，保留真实磁盘批次回滚断言。
- 当前修复尚未运行 Cargo 或真实数据库验证，待新提交 CI 完成后记录结果。

## 集中验收

1. 在 Windows、Linux 和 macOS 原生桌面上复核 SQLite 重建、备份恢复、取消和关闭保护，以及四引擎正常连接、查询、结构和编辑路径。检查原生文件对话框、凭据存取、网络断开后的预期状态，并验证远程 JSONL 导入和结果导出从 UI 到服务端的完整链路。
2. 使用真实 SSH 服务器组合测试远程连接的 TLS 主机名校验、主机密钥轮换及应用关闭清理。复核未包含在 CI 内的远程 TLS/SSH 组合场景。
3. 执行先前暂缓的 Windows IME、Dockview 拖放、Ubuntu 历史取消/超时、异常断电、大文件压力及跨平台全量回归。
4. 使用已通过 CI 构建的测试安装包，在目标系统安装 Windows MSI/NSIS、Linux AppImage/deb/rpm 和 macOS DMG。验证已有配置升级、卸载策略、架构矩阵和运行依赖。仓库中的发布准备工作流尚未执行正式打包和对外发布。
5. 由维护者确认项目许可、发布版本和签名凭据。具备 Windows/Apple 签名材料、Apple 公证权限及更新签名密钥后，验证签名安装包、校验清单和通过签名认证的更新。普通构建默认关闭真实自动更新。

[开发进度](DEVELOPMENT_PROGRESS.md) · [发布指南](release/maintainer.md) · [里程碑证据](acceptance)

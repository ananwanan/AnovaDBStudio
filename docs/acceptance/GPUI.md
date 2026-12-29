# GPUI 原生工作台验收记录

本记录对应 `feat/gpui-workbench`。2026-12-28 在 Windows x86_64 MSVC 使用稳定 Rust / Cargo 1.101.0、Node.js 24.22.0、pnpm 12.18.0。开发验证和发布验收分开记录。[使用指南](../user-guide/native-workbench.md) · [待验事项](../PENDING_VALIDATION.md)

## 右键菜单和多文件拖入（2026-12-28）

基于 `ea06f90`，Windows x86_64 MSVC、Rust 1.101.0、`CARGO_PROFILE_DEV_DEBUG=0`，离线运行。范围为 GPUI 工作台，原版 Tauri 窗口未改动。[操作和限制](../user-guide/native-workbench.md#拖入文件)

- `cargo fmt --all -- --check`、`cargo clippy --locked -p anovadbstudio-gpui --all-targets --all-features -- -D warnings` 和 `cargo build --locked -p anovadbstudio-gpui` 通过。Cargo 仍有传递依赖 `proc-macro-error2` 未来兼容性提示。
- `cargo test --locked -p anovadbstudio-gpui --all-features --quiet` 通过 79 项，忽略 3 项。覆盖选区命中、混合文件顺序、真实 SQLite 只读打开、目录与无效文件拒绝、重复路径、UTF-8 与大小限制、连接复用、临时库及容量边界。目标数据库打开失败时不把脚本挂到当前连接。
- `cargo clippy --locked --workspace --all-targets --all-features -- -D warnings` 通过。`cargo test --locked --workspace --features anovadbstudio-gpui/signed-updater --quiet` 报告 193 项通过、12 项忽略，已包含 GPUI，排除更新子进程重复计数。本轮未配置真实远程数据库。
- `cargo test --locked -p anovadbstudio-gpui --lib native_window_smoke -- --ignored --test-threads=1 --nocapture` 单独通过。隐藏窗口绘制场景 0–48，直接调用拖放处理函数和菜单命令，验证草稿保护、两个库与两个脚本、旧结果保留、页签重排后的关闭确认和过期目标保护。
- 另用临时副本开放 GPUI 0.2.2 的事件返回类型和外部路径构造字段，以便向隐藏窗口注入鼠标、键盘和文件拖放事件。验证首页右键打开示例、页签右键新建查询、连接菜单切换目标、只读网格查看单元格、浮动面板接收两个脚本、首页一次接收 24 个脚本及末页签滚动。仓库依赖未更改。

尚未用 Windows 文件资源管理器、Linux 文件管理器及 macOS Finder 实际拖入文件。后续检查系统拖入、取消、不同缩放和跨显示器落点。

## 2026-12-28 增量验收

以 `4ed8e75` 为改动基线。Windows 本地设置 `CARGO_PROFILE_DEV_DEBUG=0`，离线、6 个 Cargo 构建作业。工作区测试程序合计报告 188 项通过、12 项忽略，排除了运行中更新验证的子进程重复计数。没有配置主机时 PostgreSQL 用例会提前返回，真实数据库证据单独记录。

| 范围 | 命令及实测结果 |
| --- | --- |
| 工作区 | `cargo fmt --all -- --check`、`cargo clippy --locked --workspace --all-targets --all-features -- -D warnings`、`cargo test --workspace --locked --features anovadbstudio-gpui/signed-updater`、`cargo build --locked -p anovadbstudio-gpui` 通过。GPUI 74 项通过，3 项按需单跑。与首版相同的 LTO 和代码生成选项下，`cargo build --locked --release -p anovadbstudio-gpui` 通过，程序报告更新默认关闭。 |
| 停靠 | `cargo test --locked -p anovadbstudio-gpui --lib native_window_smoke -- --ignored --test-threads=1 --nocapture` 通过 0–44 场景。窗口内验证面板合并、拆分、浮动、布局往返、重置快捷键及结果保留。布局持久化只包含面板、顺序、比例和几何信息。 |
| 迁移 | 原版导出、文件类型与大小、SSH 路由脱敏、原生预览和确认、重复项及并发写入保护使用[共用样例](../../tests/integration/gpui-migration.json)。可选[三面板布局](../../tests/integration/gpui-layout.json)验证分栏、页签和不完整布局拒绝。目标文件逐个原子替换，写入失败尝试恢复。原始 Dockview 会话、草稿、凭据及历史正文不迁移。 |
| 真实服务 | 在仅监听 Windows 回环地址的独立 PostgreSQL 17.7、MySQL 8.4.7、MariaDB 11.4.10 上，分别选择 `ANOVADBSTUDIO_GPUI_FIXTURE` 运行 [GPUI live](../../crates/anovadbstudio-gpui/src/remote/live.rs) 通过。核对 DDL 边界、目录、53 行 JSONL、NULL、BLOB、int64 上限、Unicode、重名列、分页、完整导出、跨连接拒绝、并发冲突整批回滚、手动事务和增删改。各服务仅使用临时库。 |
| 驱动 | `cargo test --locked -p anovadbstudio-driver-pg --test live` 实际连接 6 项，Windows 未加载 PostgreSQL TLS 用例。MySQL 和 MariaDB 各运行 `cargo test --locked -p anovadbstudio-driver-mysql --test server --test trigger -- --ignored` 及 `--test tls -- --ignored` 共 9 项，覆盖临时 CA、主机名匹配与不匹配。 |
| 签名更新 | `node scripts/release/test-gpui-update.mjs` 用一次性密钥签署测试数据，实际 GPUI 验签器验证通过。另用临时密钥和测试 URL 构建 signed-updater，核对 `--gpui-update-info`，签署完整的 Windows 调试程序并运行 `verify_signed_distribution` 通过。Rust 覆盖篡改、缺签、错误平台与版本、重定向限制、取消、旧文件备份和运行中测试程序副本替换。未使用发布密钥、未发布安装包。 |
| 原版兼容 | `pnpm typecheck`、`pnpm lint`、`pnpm test`（42 个文件，128 项）、`pnpm build` 和 `node --test scripts/m05-security.test.mjs scripts/release/check-release.mjs`（7 项）通过。仍有 Vite 大文件和 Cargo 传递依赖未来兼容性提示。 |

另在 Windows 125% 缩放下，将鼠标消息定向发送到隔离的 GPUI 测试窗口。验证合并、左侧拆分、拖动分隔线、查询面板浮动、移动与缩放、下方重新停靠，以及无效落点保留原布局。此项使用临时探针，未做人工视觉、输入法或多显示器验收。

### 远端验证

提交 [`2ca5af2`](https://github.com/ananwanan/AnovaDBStudio/commit/2ca5af2caa517404b1ac8966cac26931aefd1723) 的[开发验证](https://github.com/ananwanan/AnovaDBStudio/actions/runs/52137826056)使用手动参数 `macos_runner=macos-15-intel`。下表记录原生工作台对应步骤，Tauri 的独立桌面构建不作为 GPUI 启动证据。

| 系统 | 远端实测 |
| --- | --- |
| [Windows Server 2022](https://github.com/ananwanan/AnovaDBStudio/actions/runs/52137826056/job/161219518203) | 前端检查、Rust 格式与 Clippy、工作区测试、GPUI 链接、临时签名验证通过。图形窗口另在本地 Windows 验证。 |
| [Ubuntu 24.04](https://github.com/ananwanan/AnovaDBStudio/actions/runs/52137826056/job/161219518267) | 同上。额外在 Xvfb 和 Mesa Vulkan 环境运行窗口检查，日志记录到场景 44 并通过。 |
| [macOS 15 Intel](https://github.com/ananwanan/AnovaDBStudio/actions/runs/52137826056/job/161219517951) | 前端检查、Rust 格式与 Clippy、工作区测试、GPUI 链接、临时签名验证通过。未运行图形窗口测试。 |

此前提交 `2c373b3` 的 [Apple Silicon 原生检查](https://github.com/ananwanan/AnovaDBStudio/actions/runs/52137112414/job/161217208437)和 [Intel 原生检查](https://github.com/ananwanan/AnovaDBStudio/actions/runs/52137112414/job/161217208407)也已通过。该轮 Ubuntu 因旧版 xattr 引用已移除的 ENOATTR 失败，另一个 Apple Silicon 桌面构建未获运行器，整轮未通过。后续通过工作区兼容层转用 xattr 1.7。最新的三面板布局迁移及 Unix 兼容层在 macOS 上仅由 Intel 作业验证。

提交 `2ca5af2` 的 [Database integration](https://github.com/ananwanan/AnovaDBStudio/actions/runs/52137818039) 4 个作业全部通过。Ubuntu 24.04 使用 Compose 临时服务，三个驱动作业外，[GPUI 适配层](https://github.com/ananwanan/AnovaDBStudio/actions/runs/52137818039/job/161219491926) 对 PostgreSQL、MySQL、MariaDB 各执行一次 `remote::live::native_remote_workflow`。PostgreSQL 在此作业中启用 TLS，临时证书仅在测试进程内受信任。主机名校验及拒绝错误名称的 `live_tls_verifies_original_hostname_even_through_a_loopback_route` 也单独通过。

## 首版记录（截至 4ed8e75）

以下表格及命令保留 2026-12-27 至 28 日初次接入时的结果，新增范围见上方记录。

### 实现与边界

| 原版工作流 | 原生实现 | 验证与差异 |
| --- | --- | --- |
| M0 工作区 | GPUI 窗口、主题、中英文主导航、连接侧栏、可调整的上下或左右分栏、最大化结果、页签切换和排序 | Windows 已绘制。未复刻 Dockview 任意停靠、浮动窗口和 WebView 会话恢复 |
| M1 连接和目录 | SQLite 新建、只读、读写，配置搜索、分组、收藏，表、视图、索引、触发器、列和定义 | 真实临时数据库、禁止覆盖、Unicode 路径、目录检索及配置校验。系统文件对话框待逐平台手测 |
| M2 SQL | Tree-sitter 高亮、名称与方言补全、选择执行、格式化预览、计划、脚本、历史、片段、超时和取消 | 执行确认、事务和取消边界有测试。SQLite、PostgreSQL 可按驱动位置定位，未覆盖所有 Monaco 操作与系统输入法 |
| M3 结果 | 虚拟化表格、位置列、类型化值、表格分页、可选 SQLite 快照、结果集切换、固定页对比 | 有界读取，完整结果在原执行中捕获。最多三个非活动页签保留输出。远程连接仅保留一个可翻页查询作业 |
| M4 编辑 | 选区、复制粘贴预览、插入、修改、删除、撤销、审阅、提交及冲突检查 | SQLite 跨页保存、复合主键、rowid、原值检查和失败路径。远程草稿需先在当前页提交或放弃 |
| M5 结构 | SQLite 建表、列、索引、视图、触发器、重建方案、备份与确认 | 覆盖标识符、版本变化、约束、表达式索引和重建校验 |
| M6 交换与维护 | CSV、TSV、JSON、JSONL、SQL 转储和脚本、备份、恢复到新文件、检查及维护 | 测试覆盖筛选导出、源文件变化、冲突、保留原库和禁止覆盖。大文件长时运行待测 |
| M7–M8 远程 | PostgreSQL、MySQL、MariaDB 连接、TLS、系统凭据、能力面板、查询、编辑、DDL 表单和高级 JSON、导入导出 | 测试使用驱动协议、模拟连接和结构请求反序列化。未接入真实服务。MySQL 系列 DDL 会提示隐式提交 |
| M9 分析 | SSH、命令面板、活动、ER 图、手工关系、布局、SVG 和 PNG、同引擎结构比较与同步 SQL 预览 | 仅预览和保存同步脚本。SSH 使用本地测试服务。实际远程密钥、拖动、外键导航和大图性能待验 |
| M10 生命周期与发布 | 复用固定事件诊断、Windows 图标、程序标识和原版凭据键。开发验证工作流增加原生链接步骤 | 保留原有 Tauri 发布流水线。GPUI 安装包、签名更新、配置迁移、Linux 和 macOS 验收尚未完成 |

### 设计检查

- [原生工作台](../../crates/anovadbstudio-gpui/src/workbench.rs)负责状态和任务调度。SQL、目录加载、分页、变更提交和主要文件任务在后台运行。每个窗口串行管理前台数据库操作，执行时禁止切换目标。取消会等待驱动确认。
- [适配器契约](../../crates/anovadbstudio-gpui/src/model.rs)分开表、预览和捕获结果。查询结果不作为可编辑表。切换页签、比较和分页不会重新执行脚本。切换连接和关闭窗口时保护未提交的草稿。提交失败保留草稿，提交完成但刷新失败时明确提示。
- [内置驱动注册](../../crates/anovadbstudio-extensions/src/builtin.rs)与[远程记录解析](../../crates/anovadbstudio-query/src/import.rs)供两个桌面入口共用。解析拒绝重复字段，并保留有符号、无符号大整数及二进制数据。SQLite 连接和事务由原驱动工作线程持有。
- [连接配置](../../crates/anovadbstudio-gpui/src/workbench/forms/profiles.rs)仅在主动保存时写入元数据，不保存密码和 SSH 私钥路径。片段是用户主动保存在本机的明文 SQL。历史摘要类型仅包含时间、状态、耗时和语句数。诊断不写 SQL、数据库路径和错误详情。
- [目录索引](../../crates/anovadbstudio-gpui/src/workbench/catalog.rs)随连接或刷新建立，避免每个按键重新转换所有名称。补全词典按连接共享，按排序前缀定位，单次最多返回 64 项。短查询从 2 毫秒开始轮询，逐步延长至 40 毫秒。

### 本地执行

PowerShell 中为开发配置设置了 `$env:CARGO_PROFILE_DEV_DEBUG='0'`。本地 Rust 构建使用已缓存的锁定依赖。

| 命令 | 结果 |
| --- | --- |
| `cargo fmt --all -- --check` | 通过 |
| `cargo clippy --locked --offline --workspace --all-targets --all-features -j 6 -- -D warnings` | 通过 |
| `cargo test --workspace --locked --offline -j 6` | 测试程序报告 172 通过，0 失败，10 忽略。其中 GPUI 59 通过，1 忽略 |
| `cargo test --locked --offline -p anovadbstudio-gpui --lib native_window_smoke -- --ignored --test-threads=1 --nocapture` | 单独运行的 Windows 原生窗口测试通过，场景 0 至 36 |
| `cargo build --locked --offline -p anovadbstudio-gpui -j 6` | 调试程序链接成功 |
| `cargo build --release --locked --offline -p anovadbstudio-gpui -j 6` | 优化程序链接成功。本次单独设置 `CARGO_PROFILE_RELEASE_LTO=false` 和 `CARGO_PROFILE_RELEASE_CODEGEN_UNITS=16`，未更改仓库发行配置 |
| `pnpm install --frozen-lockfile`、`pnpm typecheck`、`pnpm lint`、`pnpm build` | 原版通过，Vite 提示部分生成块超过 500 kB |
| `pnpm test` | 39 个文件、120 项通过 |
| `node --test scripts/m05-security.test.mjs scripts/release/check-release.mjs` | 7 项通过 |

[隐藏窗口测试](../../crates/anovadbstudio-gpui/src/workbench/smoke.rs)创建真实 GPUI 窗口、图形上下文及临时 SQLite 数据库。它通过窗口内按键分发及工作台操作检查执行确认、四行聚合、页签结果隔离、分页、比较、命令面板、分栏、历史、关系图、工具、主题、三种远程连接表单和关闭页签。跨页修改订单中两条记录后一起审阅提交，再回读两页验证。停用历史后检查含补充平面字符的查询结果。该测试不包含人工像素检查、外部剪贴板、系统凭据或输入法。

`cargo test --locked --offline -p anovadbstudio-gpui --lib catalog_search_matches -- --nocapture` 比较 10,000 个合成对象、每个 5 列、10 个检索词的全部命中位置。一次本机调试配置下，构建索引 6.30 ms，索引检索合计 8.37 ms，逐次转小写检索合计 50.49 ms。两种实现结果完全一致。这是单次内存检索测量，不含连接、布局和绘制时间，不作为稳定性阈值。

### 首版缺少的验证

工作区报告中 9 个忽略项属于 MySQL / MariaDB、TLS 和触发器集成测试，另 1 个为已单独执行的 GPUI 窗口测试。PostgreSQL 的 7 项 live 测试在缺少测试主机时提前返回，在报告中计为通过。没有把它们计作真实数据库证据。该 Windows 环境未发现已配置的测试服务或容器工具。后续按[隔离测试环境说明](../developer-guide/build-and-test.md)复验。

Cargo 提示传递依赖 `proc-macro-error2 2.0.1` 存在未来兼容性问题。尚无此分支远程 CI、跨平台安装、签名发布或长期资源占用验收结论。

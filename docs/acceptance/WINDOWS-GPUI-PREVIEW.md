# Windows GPUI Preview 1 验收报告

## 范围与环境

本轮对应 M10 的 Windows x64 原生便携预览，应用版本 `0.1.0`，预览标签 `v0.1.0-gpui-preview.1`。验收日期为 **2027-01-01（UTC+08:00）**。下述记录形成于提交和发布之前；随后维护者授权提交、推送并发布同一最终 ZIP。[预发布页面](https://github.com/ananwanan/AnovaDBStudio/releases/tag/v0.1.0-gpui-preview.1)记录实际发布状态，发布不涉及合并到 main/dev。

- 构建时分支：`feat/windows-gpui-preview`；基线 `914e56a`，当时包含本地未提交变更。最终源码与打包输入逐文件 SHA-256 记录在包内 `package-manifest.json`；不能把基线提交单独当作本包源码。后续发布标签指向包含这些改动的提交，发布前再次核对全部 177 个输入散列。为保留已经验收的字节，不重写 ZIP 内构建时的 gitRevision/workingTreeModified 字段。
- Windows 11 专业版 x64，`10.0.26300`；NVIDIA GeForce RTX 4060 Ti，驱动 `32.0.16.2147`。这是现有开发主机，不是全新系统。
- Rust 1.101.0、Node.js 24.22.0、pnpm 12.18.0，MSVC target。调试检查设置 `CARGO_PROFILE_DEV_DEBUG=0`；发行构建使用仓库 `opt-level=3 / lto=true / codegen-units=1 / panic=abort / strip=true`。
- 无新增依赖。项目已有待交付的 Apache-2.0 LICENSE/NOTICE 纳入预览包；第三方清单按锁定版本收集，不分发系统字体和 VC++ 运行库。

## 崩溃复现与修复

工作台原有同步文件选择会在 GPUI 持有应用可变借用时进入 Windows 模态消息循环。已有候选改为异步选择，但本轮首次点击 SQLite「只读打开」仍退出；隔离配置的生命周期记录新增两条 `panic`，该候选未通过。

新增 `native_file_dialog_smoke` 在真实窗口调用同一文件选择入口，取得明确堆栈：`gpui-0.2.2/src/platform/windows/window.rs:497` 的 `HasDisplayHandle::display_handle` 为 `unimplemented!()`，由 rfd `AsyncFileDialog::set_parent` 触发。测试以 `0xc0000409` 退出；修复前日志保存在 `target/preview-acceptance/dialog-regression-before-fix.log`。

修复保留异步选择，在 Windows 不调用该 parent API。工作台以 busy 状态防止选择期间切换目标/关闭，取消后清除 busy；SQL 保存保留原页签实体身份检查，SSH 文件选择保留原字段实体身份检查。SQLite 打开/创建、SQL 打开/保存、选区与远程结果导出、JSONL 导入、迁移及连接文件入口共用该路径。

修复后的交互回归实际显示 Windows「打开」「另存为」，通过桌面工具逐一点击取消；测试断言两次 busy 均清除、状态恢复，**1 项通过**。这是系统对话框自动化操作，不标注为维护者人工验收。Windows 对话框无原生父窗口关系，可能独立出现在任务栏；工作台仍保留忙碌保护。其他平台 parent 行为未在本轮验收。

## 自动检查

原始日志位于 `target/preview-acceptance/`。各命令都在仓库根目录执行。

| 命令 | 本轮结果 | 日志 |
| --- | --- | --- |
| `cargo fmt --all -- --check` | 通过 | `fmt-final.log` |
| `cargo clippy --locked --offline --workspace --all-targets --all-features -j 6 -- -D warnings` | 通过 | `clippy-final.log` |
| `cargo test --locked --offline --workspace --features anovadbstudio-gpui/signed-updater -j 6` | 194 通过、13 忽略；排除更新测试子进程的重复计数 | `workspace-tests-final.log` |
| `cargo test --locked --offline -p anovadbstudio-gpui --lib native_window_smoke -- --ignored --test-threads=1 --nocapture` | 1 项通过，绘制场景 0–48 | `native-smoke-final.log` |
| `cargo test --locked --offline -p anovadbstudio-gpui --lib native_file_dialog_smoke -- --ignored --test-threads=1 --nocapture` | 1 项通过，打开/保存取消恢复 | `dialog-regression-final.log` |
| `pnpm typecheck`、`pnpm lint` | 通过 | `frontend-typecheck.log`、`frontend-lint.log` |
| `pnpm test` | 42 文件、128 项通过 | `frontend-test-final.log` |
| `pnpm build` | 通过 | `frontend-build.log` |
| `node --test scripts/release/windows-preview.test.mjs scripts/release/check-release.mjs scripts/m05-security.test.mjs` | 10 项通过，含真实 ZIP 压缩/解压、中文文件名、拒绝覆盖、篡改及多余文件检测 | `package-tests-final.log` |
| `cargo build --locked --offline --release -p anovadbstudio-gpui --no-default-features -j 6` | 通过，仓库 LTO 配置，耗时 3 分 52 秒 | `release-build.log` |
| `node scripts/release/windows-preview.mjs pack 1` | 最终运行通过 | `pack-final.log` |

前端首轮失败是 Vitest 收集了使用 `node:test` 的新打包测试，128 项前端用例本身通过。已在 Vite 配置中排除该文件，并加入现有 CI 的 Node 测试命令；上述最终重跑通过。CI 配置变更尚未在远端运行。

工作区 13 项忽略包括 9 项 MySQL/MariaDB 服务测试和 4 项 GPUI 按需检查；其中两个图形测试已单独执行。PostgreSQL 7 项 live 测试在未设置服务环境时提前返回，不能作为本轮实际服务连接证据。Cargo 的 `proc-macro-error2` 未来兼容性提示、Vite 大块提示仍存在。

## 最终产物与桌面复验

**结论：本轮崩溃修复复验、最终 ZIP 和验收报告已完成，可用于 Windows x64 未签名预览发布。** 稳定版/其他平台验收未关闭。

输出目录：`release-artifacts/AnovaDBStudio-GPUI-0.1.0-preview.1-windows-x64/`。

| 工件 | 实测值 |
| --- | --- |
| ZIP | `AnovaDBStudio-GPUI-0.1.0-preview.1-windows-x64.zip`，13,107,020 字节（约 12.50 MiB） |
| ZIP SHA-256 | `234b26152216fc3234802633005520e0e77c10e80a3fc9a76a385c4e668842d8` |
| EXE | `anovadbstudio-gpui.exe`，34,653,696 字节 |
| EXE SHA-256 | `a8b646b9f15d149b2987b1d2913809988a47e44c1f275dde87dfd56a6d6e7276` |
| 包内清单 | 1,231 个初始文件，635 个 Windows 普通/构建第三方依赖；许可正文、NOTICE、MPL 源码和资源声明均在包内 |
| 更新与签名 | `--gpui-update-info`：`0.1.0 / windows-x86_64 / enabled=false / url=null / publicKey=null`；Authenticode 为 `NotSigned` |

ZIP 解压到新目录 `target/preview-acceptance/unpacked/` 后，执行 `node scripts/release/windows-preview.mjs verify target/preview-acceptance/unpacked/AnovaDBStudio-GPUI-0.1.0-preview.1-windows-x64`，返回 `Verified 1231 files`。ZIP SHA-256 与 `SHA256SUMS.txt` 一致；解压后的程序与构建程序散列一致。验收使用解压副本，发布目录的原始 payload 与 ZIP 未加入运行配置。

最终核验还逐一比对 manifest 中 **177 个源码/打包输入**与当前文件，全部一致；机器可读结果见交付证据 `final-verification.json`。同目录 `source-inputs.zip` 保存这 177 个输入的快照，便于定位未提交工作树构建的准确内容；不包含 Cargo registry 缓存，也不宣称构建字节可复现。

| 实际桌面步骤 | 结果与证据 |
| --- | --- |
| release 程序使用独立 `release-profile` 启动，SQLite「只读打开」选择含中文、空格的 `验收.sqlite` | 系统打开对话框显示并成功返回，加载 sample 表，状态为只读；无崩溃 |
| SQL「打开」选择 `输入.sql`，查询 Unicode、int64、BLOB、NULL 及两个同名列 | 执行返回一行，Unicode、BLOB 预览、NULL 和同名列按位置显示。整数列宽截断仅为视觉展示；数据库回读核对 int64 上限不变。证据 `03-release-query.png` |
| SQL「另存」写入 `保存复验.sql` | 系统保存对话框成功返回，页签更新，状态为「SQL 已另存」；回读与原 SQL 逐字节一致。测试数据库仍为 int64 `9223372036854775807`、BLOB `00FF41`、NULL。证据 `04-release-save-theme.png` |
| 设置浅色主题并正常退出，复制已关闭实例的配置到解压包，再运行包内 `Start-Preview.cmd` | 进程参数明确指向包内 profile，浅色主题恢复；原配置仍保留。证据 `05-unpacked-profile-restored.png` |
| 解压包「新建」打开系统保存窗口，取消，然后打开示例并确认执行 SELECT | 取消后工作台恢复，示例查询返回 4 行。证据 `06-unpacked-sample-query.png` |
| 副本改为深色并通过临时会话退出保护正常退出，重新启动原目录与原配置 | 原目录仍为浅色，副本保持深色，两份配置隔离。证据 `07-rollback-original-profile.png`。这是同一候选版本的目录/配置回退演练，不是跨版本升级 |
| 命令行非法参数 | 相对 profile 路径、指向普通文件的 profile 路径、未知参数均退出码 2，拒绝启动，不回退到默认配置 |
| 生命周期 | 最终 release 原配置两次 started/stopped，解压副本追加一次 started/stopped；无 panic、startup_failed 或 cleanup_failed。修复前失败日志单独保留 |

截图在 `target/preview-acceptance/evidence/`，交付目录同时保存报告副本与 `acceptance-evidence/`。记录来自工具操作和文件检查，不等同于维护者人工验收。

打包首轮缺少 SeaHash 4.1.0 许可正文而被拒绝，补充保留其原作者在 [tfs 固定提交中的 MIT 文本](https://raw.githubusercontent.com/ticki/tfs/344ce0f56dee996f098d239ccc3515df0f6bb8ad/LICENSE)，同时保存 4.1.0 的 Cargo 作者及许可声明。原 GitLab revision 无法访问，清单明确标记补充文本来自早期上游，未冒称同版本原始文件。所有补充文本均校验 SHA-256。第二次打包发现 PowerShell 环境变量误写为点号；已改为 `$env:NAME` 并新增真实 ZIP 往返回归。两次失败目录移至 target 下保留，发布输出仅包含最终成功工件。

## 发布边界

本批为未签名 Windows x64 **Pre-release**，自动更新关闭；无 MSI/NSIS、代码签名或签名更新清单。不得作为 v1.0.0 稳定版发布。

全新 Windows/VC++ 缺失环境、Windows 10/ARM64、Linux/macOS、系统 IME、多显示器、外部文件拖动取消、真实网络 TLS/SSH/凭据组合及长期压力仍待验。本轮不把历史 CI、模拟或隐藏窗口结果算作这些项目通过。回退程序与配置不能撤销已提交的数据库写入。

发布操作说明见 [维护者规程](../release/maintainer.md)，发布正文见 [预览发布说明](../release/windows-gpui-preview-notes.md)。

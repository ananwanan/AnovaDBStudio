# 维护者发布规程

当前构建版本以 `package.json` 的版本和 `src-tauri/Cargo.toml` 的同一版本为准，Tauri 从 `package.json` 读取打包版本。本仓库的目标发布为 v1.0.0。版本号、创建标签及正式发布均由维护者在验收后操作。

## 编译与工件

普通 CI 运行 Rust 格式、Clippy、工作区测试、前端类型检查、Oxlint、Vitest、前端构建和 IPC 审计。在修改桌面打包路径的 PR 上，Desktop packages 生成验证包；也可手动启动。签名准备工作流需要显式手动触发，并检查已有的稳定标签指向所选提交、提交在 `main` 上且版本字段一致。工作流只上传 Actions 工件。

| Runner | 架构 | 工件 |
| --- | --- | --- |
| Windows 2022 | x86_64 | MSI、NSIS |
| Windows 2022 | Windows ARM64 交叉编译 | NSIS |
| Ubuntu 24.04 | x86_64 | AppImage、deb、rpm |
| Ubuntu 24.04 ARM | ARM64 | deb、rpm |
| macOS 15 Intel | x86_64 | DMG |
| macOS 15 | Apple Silicon | DMG |

macOS 的 DMG 内为 `.app`。如需本地准备通用包，先安装 Apple Silicon 与 Intel 两个 Rust target，再在 macOS 上运行 `pnpm tauri build --target universal-apple-darwin --bundles app dmg`。检查 `.app` 的可执行文件包含两种架构。通用包尚无自动发布条目。

## 签名配置

创建受保护的 GitHub 环境 `release-signing`，限制到审核过的分支或标签，配置维护者审批。确认 Windows 签名证书和 Apple Developer ID 证书有效，权限满足公证要求。用 GitHub 环境变量提供公开设置，用环境 secrets 提供私密内容。

| 平台 | 环境设置 |
| --- | --- |
| Windows | Secrets `WINDOWS_CERTIFICATE`（base64 PFX）、`WINDOWS_CERTIFICATE_PASSWORD`。Tauri 使用 SHA-256 文件摘要和时间戳，CI 核验 Authenticode。ARM64 NSIS 仍需要在真实 Windows ARM64 上验收。 |
| macOS | Secrets `APPLE_CERTIFICATE`、`APPLE_CERTIFICATE_PASSWORD`、`APPLE_SIGNING_IDENTITY`、`APPLE_API_ISSUER`、`APPLE_API_KEY` 和 `APPLE_API_KEY_BASE64`。后者为 Base64 编码的公证 API 私钥内容；工作流写入 runner 的临时目录并在结束后清理。 |
| 更新签名 | Secrets `TAURI_SIGNING_PRIVATE_KEY`、`TAURI_SIGNING_PRIVATE_KEY_PASSWORD`。Variables `ANANDB_UPDATE_PUBLIC_KEY` 和 `ANANDB_UPDATE_URL`。清单 URL 可为 `https://github.com/ananwanan/AnovaDBStudio/releases/latest/download/latest.json`。 |

签名更新使用独立的更新包签名和平台代码签名，两者均需验证。GitHub Release 里的包文件名必须和 `latest.json` 一致；保留版本绑定的签名和 SHA-256 文件。清单任务重新计算各 runner 上传的安装包和签名的 SHA-256，校验架构与格式完整性，并生成 `latest.json` 和覆盖所有待发布文件的 `SHA256SUMS.txt`。

准备 Release 时，从 `anovadbstudio-packages-*` 工件中提取安装包和对应 `.sig` 文件，从 `anovadbstudio-release-manifest` 工件中提取 `latest.json`、`SHA256SUMS.txt`，置于同一目录。运行 `sha256sum --check SHA256SUMS.txt` 或等价系统命令，然后使用清单里的原文件名上传。各平台的 `SHA256SUMS-*.txt` 用于 Actions 工件核对。AppImage、MSI、NSIS 和 Mac app 采用各自更新包。deb、rpm 通过原包渠道升级。

## GPUI 便携版更新

### Windows 未签名预览 ZIP

独立预览批次不走稳定版签名更新通道。当前批次、实测范围和未验项目见 [Windows GPUI 预览验收](../acceptance/WINDOWS-GPUI-PREVIEW.md)。版本字段仍保持 `0.1.0`，GitHub 标签使用 `v0.1.0-gpui-preview.1` 并标记 Pre-release。

1. 运行 `node --test scripts/release/windows-preview.test.mjs scripts/release/check-release.mjs scripts/m05-security.test.mjs` 及验收报告中的 Rust、前端、真实文件对话框检查。
2. Windows x64 上运行 `node scripts/release/windows-preview.mjs pack 1`。脚本以仓库 release/LTO 设置构建，拒绝覆盖既有输出，校验版本、架构及更新关闭状态，收集锁定依赖许可，生成 ZIP、`FILES.sha256`、`SHA256SUMS.txt` 和源码输入散列。额外输出目录可作为第四个参数指定。
3. 解压至新目录，运行 `node scripts/release/windows-preview.mjs verify 解压后的包目录`，核对外部 ZIP SHA-256，然后用隔离配置复验包内程序。运行后生成的 profile 不属于初始文件清单。
4. 同一份经过复验的 ZIP 与 SHA256SUMS 才能用于预览发布；发布说明使用 [Windows preview notes](windows-gpui-preview-notes.md)。保留验收报告与原始日志，不把此结果用于声明稳定版、全新系统、跨版本升级或其他平台通过。

### 签名便携版

原有安装包工作流仅处理 Tauri。独立 GPUI 更新使用同一受保护的签名环境和构建变量。准备前在目标架构上执行现有 `node scripts/release/preflight.mjs`，要求稳定标签已指向经审核的 main 提交，且 package.json、两个桌面 Cargo.toml 的版本一致。禁止上传日常开发构建和一次性测试密钥生成的文件。

1. 在受保护环境配置公开的 `ANANDB_UPDATE_PUBLIC_KEY` 和 `ANANDB_UPDATE_URL`，后者为标准 443 端口 HTTPS 清单地址，不含用户信息、查询参数或片段。运行 `pnpm install --frozen-lockfile` 和 `cargo build --release --locked -p anovadbstudio-gpui --features signed-updater`。不启用该特性或缺少有效配置时不联网。
2. 在目标系统上完成平台代码签名和验证，按平台要求做公证。保留独立程序原名。只给 `node scripts/release/gpui-update.mjs` 这一步提供更新私钥及口令。脚本检查程序报告的版本、平台、更新配置，复制到新的 `release-artifacts/gpui`，再用 Tauri CLI 对最终字节签名。禁止在签名后更改程序。
3. 移除私钥环境变量，保留构建时的公开配置。将 `GPUI_DISTRIBUTION` 设为上述工件目录的绝对路径，运行 `cargo test --locked -p anovadbstudio-gpui --features signed-updater --lib verify_signed_distribution -- --ignored`。核对实际执行一项、版本、目标和签名均通过。手动升级和恢复验收通过后，才能把程序、.sig 及独立 JSON 清单加入同一版本的发布目录。不要放入 Tauri 安装包聚合输入。
4. 例如 Windows x64 读取 `latest.json` 同目录的 `gpui-windows-x86_64.json` 和 `anovadbstudio-gpui-版本号-windows-x86_64.exe`。平台名为 windows、linux 或 macos，架构为 x86_64 或 aarch64。清单最多 16 KiB，包含 version、size 和 signature，文件名及版本须与签名中的可信注释一致。单包最多 128 MiB，下载仅允许同主机 HTTPS 或 GitHub 指定发布资产主机。首次安装时将文件改名为标准便携程序名，Unix 需设为可执行。恢复操作见[原生指南](../user-guide/native-workbench.md)。

日常开发可用 `node scripts/release/test-gpui-update.mjs` 在临时目录生成一次性密钥，签署无执行能力的测试数据，由原生代码验证，结束后清理。该测试不需要发布私钥、不执行下载的程序，也不代替平台签名验收。

## 发布前各项验证

1. 完成 [待集中验证](../PENDING_VALIDATION.md) 中的桌面、数据库和恢复用例，记录实际 OS、CPU、服务版本和运行结果。
2. 检查 Windows 的安装、卸载、旧配置保留、授权签名、WebView2 缺失时的提示和 MSI/NSIS 升级，两种处理器架构分别验证。
3. 检查 Linux 的包依赖、启动菜单、磁盘空间、WebKitGTK 及 AppImage 更新，并在目标 Debian 和 RPM 系发行版验证。
4. 在 Intel 和 Apple Silicon macOS 安装各自 DMG，验证 Gatekeeper、签名、已装旧版、未保存修改和更新失败恢复。
5. 在隔离环境测试签名包、损坏包、公告版本错配和缺签名。签名素材不要用于日常开发。
6. 由维护者核定项目许可、分发声明、产品版本、发布说明及工件完整性。完成验收后，由维护者选择何时创建正式 Release。 [许可与第三方组件](third-party-licenses.md)

[官方 Windows 安装包指南](https://v2.tauri.app/distribute/windows-installer/) · [官方 macOS 签名指南](https://v2.tauri.app/distribute/sign/macos/) · [官方 updater 指南](https://v2.tauri.app/plugin/updater/)

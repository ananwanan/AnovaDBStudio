# 项目许可与第三方组件

AnovaDBStudio 自身采用 [Apache-2.0](../../LICENSE)，版权与第三方边界见 [NOTICE](../../NOTICE)。下表说明实际依赖的许可主体，发行时以所分发版本的原始许可、许可声明和 NOTICE 为准。

Windows GPUI 预览包通过 `scripts/release/windows-preview.mjs` 从锁定依赖生成 `third-party-inventory.json` 和 `THIRD-PARTY-NOTICES.md`，保留许可全文与 NOTICE；补充文本由固定来源和 SHA-256 校验。MPL-2.0 的 option-ext 同时附带原始源码，Lucide/Feather 图标及 SQLite 声明单列。此清单覆盖 Windows 普通和构建依赖，不表示每个构建依赖都链接到程序。系统字体及 Visual C++ 运行库不随包分发。

| 组件 | 用途 | 许可 |
| --- | --- | --- |
| gpui、gpui-component、gpui-component-assets | 原生窗口、编辑器、虚拟化列表与表格、可调整面板及控件资产 | Apache-2.0 |
| rust-embed、tree-sitter-sequel、lsp-types | 嵌入原生资源、SQL 高亮语法和补全类型 | MIT |
| sqlformat、directories、time | SQL 格式化预览、用户配置目录、执行记录的 UTC 时间 | MIT 或 Apache-2.0 |
| resvg、sha2 | 把关系图渲染为 PNG、生成布局文件中的表名摘要 | MIT 或 Apache-2.0 |
| rfd、tauri-winres | 原生文件对话框、Windows 构建时写入图标和版本信息 | MIT |
| Tauri、Tauri 插件 | Desktop shell、原生对话框、可选签名更新 | Apache-2.0 或 MIT |
| rusqlite | SQLite Rust 接口 | MIT |
| SQLite | 嵌入式数据库引擎 | SQLite Public Domain 声明 |
| React、Vite、Tailwind CSS、shadcn/ui | UI 与构建 | MIT |
| TypeScript | 类型检查和编译 | Apache-2.0 |
| Monaco Editor、Dockview、AG Grid Community | SQL IDE、工作台和数据网格 | MIT |
| Inter | UI 字体 | SIL OFL 1.1 |
| reqwest | 签名更新的有界 HTTPS 传输 | Apache-2.0 或 MIT |
| minisign-verify | GPUI 便携版更新验签 | MIT |
| base64、semver | 解码签名和公钥、校验稳定版本 | MIT 或 Apache-2.0 |
| xattr 1.7 | 在 Unix 处理扩展文件属性。工作区的 `compat/xattr` 仅将 zed-async-tar 0.5.0-zed 使用的 `set` 转给已锁定的 1.7 实现，避免旧版引用 Linux 不再提供的 ENOATTR | MIT 或 Apache-2.0 |
| Oxlint | 开发时前端静态检查 | MIT |
| tokio-postgres、postgres-native-tls | PostgreSQL 驱动及系统 TLS | MIT 或 Apache-2.0 |
| mysql_async、mysql_common | MySQL 和 MariaDB 驱动及协议类型 | MIT 或 Apache-2.0 |
| keyring | 系统凭据存储 | MIT 或 Apache-2.0 |
| russh、russh-cryptovec | SSH 客户端及隧道 | Apache-2.0 |

GPUI 表中列出的直接依赖使用允许再分发的宽松许可。已根据锁文件对应的 Cargo 元数据检查直接依赖。发布时需保留适用的版权、许可文本、修改声明及 NOTICE，并单独核验内嵌图标和传递依赖。原生程序沿用现有 Windows 图标，构建资源工具不引入 Tauri 运行时。

Windows WebView2、macOS WebKit 和 Linux WebKitGTK 由目标系统及打包方式分别提供，其分发条件由维护者结合工件实际内容汇总。AG Grid 使用 Community 包。选择项目许可前核验其与所有待分发组件的兼容性。

每次签名发布从冻结的 Cargo 与 pnpm 锁文件生成依赖清单。把后端、前端及所嵌入字体和资产的许可全文、必要的 NOTICE 和适用的源码义务一并整理。实际打包中启用的特性、传递依赖和部署信任材料仍以最终工件为准。 [Tauri](https://github.com/tauri-apps/tauri) · [AG Grid Community](https://github.com/ag-grid/ag-grid) · [SQLite](https://sqlite.org/copyright.html) · [Inter](https://github.com/rsms/inter)

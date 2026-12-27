# 构建与测试

## GPUI 原生入口

从仓库根目录使用稳定 Rust。Windows 需要 MSVC 与 Windows SDK。Linux 编译依赖见[验证工作流](../../.github/workflows/m0-validation.yml)中的字体、Wayland、X11 和 xkbcommon 开发包，运行需要图形会话及可用的图形驱动。macOS 使用 Xcode Command Line Tools。原生入口不启动 Vite 或 WebView。

```sh
cargo run --locked -p anovadbstudio-gpui
cargo test --locked -p anovadbstudio-gpui
cargo build --locked --release -p anovadbstudio-gpui
```

Windows 交互式桌面或 Linux X11 会话上可独立运行窗口检查。Linux 使用与原版一致的 GTK 3 文件对话框，需安装 libgtk-3-dev。无头环境可按 CI 使用 Xvfb 和 Mesa Vulkan。macOS 通过 GPUI 的 runtime_shaders 在运行时编译 Metal 着色器。测试用临时数据库和 GPUI 窗口内的按键分发验证工作流，不读取真实工作台偏好和片段。完整命令和构建参数见[GPUI 验收](../acceptance/GPUI.md)。

```sh
cargo test --locked -p anovadbstudio-gpui --lib native_window_smoke -- --ignored --test-threads=1 --nocapture
cargo test --locked -p anovadbstudio-gpui --features signed-updater
node scripts/release/test-gpui-update.mjs
```

## 原有工作台与全仓检查

使用 Rust Stable、Node.js 24 和 pnpm 10，保留仓库里的两份锁文件。Linux Desktop 开发需要 WebKitGTK 4.1、GTK 3、libxdo、appindicator、librsvg 和常见编译工具。Windows 需要 MSVC 工具链和 WebView2，macOS 需要 Xcode Command Line Tools。 [Tauri 先决条件](https://v2.tauri.app/start/prerequisites/)

```sh
pnpm install --frozen-lockfile
pnpm typecheck
pnpm lint
pnpm test
pnpm build
node --test scripts/m05-security.test.mjs scripts/release/check-release.mjs
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --all-features --locked -- -D warnings
cargo test --workspace --locked
pnpm tauri dev
```

## 真实数据库集成

`tests/integration/compose.yaml` 固定测试服务版本和回环端口。该配置使用公开的临时测试账号，适用范围为本机 disposable fixtures。CI 对每种驱动启动相应容器，等待健康检查，然后运行真正连接到该数据库的驱动测试。避免把上述固定凭据用于任何持久化或联网可访问的环境。

```sh
docker compose -f tests/integration/compose.yaml up -d --wait
ANOVADBSTUDIO_TEST_PG_HOST=127.0.0.1 ANOVADBSTUDIO_TEST_PG_PORT=15432 ANOVADBSTUDIO_TEST_PG_DATABASE=anovadbstudio_test \
  ANOVADBSTUDIO_TEST_PG_USER=anovadbstudio_test ANOVADBSTUDIO_TEST_PG_PASSWORD=anovadbstudio_fixture_password \
  cargo test --locked -p anovadbstudio-driver-pg --test live

for fixture in mysql:13306 mariadb:13307; do
  ANOVADBSTUDIO_MYSQL_HOST=127.0.0.1 ANOVADBSTUDIO_MYSQL_PORT="${fixture#*:}" ANOVADBSTUDIO_MYSQL_DATABASE=anovadbstudio_test \
    ANOVADBSTUDIO_MYSQL_USERNAME=anovadbstudio_test ANOVADBSTUDIO_MYSQL_PASSWORD=anovadbstudio_fixture_password \
    ANOVADBSTUDIO_MYSQL_EXPECT_DIALECT="${fixture%:*}" \
    cargo test --locked -p anovadbstudio-driver-mysql --test server --test trigger -- --ignored
done
docker compose -f tests/integration/compose.yaml down -v
```

运行 GPUI 适配层测试时，先启动同一组隔离容器并导出上面对应引擎的主机、端口、库、用户和密码环境变量。将 `ANOVADBSTUDIO_GPUI_FIXTURE` 分别设为 `postgres`、`mysql`、`mariadb`，每次运行 `cargo test --locked -p anovadbstudio-gpui --lib remote::live:: -- --ignored`，完成后再移除容器。每次应实际执行一项。测试会在指定临时库建表、写入并删除测试表。完整流程见[数据库工作流](../../.github/workflows/database-integration.yml)。

MySQL/MariaDB 网格编辑仅接受可验证的直接 `TRIGGER` 授权（全局、完全转义的数据库名或具体表），不推断重叠的通配符授权或角色继承权限。MySQL 启用 `partial_revokes` 时保守要求直接表级授权。仍禁止编辑存在触发器的表。测试保留含下划线的数据库名，覆盖镜像初始化的转义授权；MySQL 临时容器允许普通测试账号在启用 binary log 时创建触发器，不应将该参数照搬至生产服务器。

TLS 证书链和 SSH 主机密钥的验证属于单独的集成与桌面验收。发布打包及签名见 [维护者发布规程](../release/maintainer.md)。

# 构建与测试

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

MySQL/MariaDB 网格编辑仅接受可验证的直接 `TRIGGER` 授权（全局、完全转义的数据库名或具体表），不推断重叠的通配符授权或角色继承权限。MySQL 启用 `partial_revokes` 时保守要求直接表级授权。仍禁止编辑存在触发器的表。测试保留含下划线的数据库名，覆盖镜像初始化的转义授权；MySQL 临时容器允许普通测试账号在启用 binary log 时创建触发器，不应将该参数照搬至生产服务器。

TLS 证书链和 SSH 主机密钥的验证属于单独的集成与桌面验收。发布打包及签名见 [维护者发布规程](../release/maintainer.md)。

use anovadbstudio_core::{ConnectionConfig, Dialect};
use anovadbstudio_driver_mysql::MySqlConnection;
use anovadbstudio_driver_pg::PostgresConnection;
use anovadbstudio_extensions::Capability;
use anovadbstudio_query::worker::SessionWorker;
use anovadbstudio_ssh::{DatabaseEndpoint, SshConfig, Tunnel};
use tokio::runtime::Builder;
use zeroize::Zeroizing;

use super::{Outcome, Remote, authorize, error};

/// Deliberately has no Debug or serialization implementation.
pub struct Connect {
    pub dialect: Dialect,
    pub config: ConnectionConfig,
    pub password: Zeroizing<String>,
    pub remember: bool,
    pub use_saved: bool,
    pub ssh: Option<SshConfig>,
}

impl Remote {
    pub fn is_connected(&self) -> bool {
        self.worker.is_connected()
    }

    /// Test the complete route (including SSH and TLS) without storing a password.
    pub fn test(mut request: Connect) -> Outcome<String> {
        if request.remember && (request.password.is_empty() || request.use_saved) {
            return Err("请输入需要保存的数据库密码".into());
        }
        request.remember = false;
        let connection = Self::connect(request)?;
        let info = &connection.worker.info;
        let summary = format!("{:?} · {}", info.dialect, info.version);
        connection.worker.close();
        Ok(summary)
    }

    pub fn forget(dialect: Dialect, config: &ConnectionConfig) -> Outcome<String> {
        config.validate().map_err(error)?;
        match vault(dialect, config)?.delete_credential() {
            Ok(()) => Ok("已从系统凭据库移除密码".into()),
            Err(keyring::Error::NoEntry) => Ok("此连接没有保存的密码".into()),
            Err(e) => Err(vault_error(e)),
        }
    }

    /// Called on the workbench's background executor. The driver and optional
    /// tunnel have independent runtimes, both owned by the session worker.
    pub fn connect(request: Connect) -> Outcome<Self> {
        let Connect {
            dialect,
            config,
            mut password,
            remember,
            use_saved,
            ssh,
        } = request;
        config.validate().map_err(error)?;
        authorize(dialect, Capability::Connect)?;
        if use_saved && (remember || !password.is_empty()) || remember && password.is_empty() {
            return Err("请选择输入密码或使用系统已保存的密码".into());
        }
        let vault = if use_saved || remember {
            Some(vault(dialect, &config)?)
        } else {
            None
        };
        if use_saved && let Some(vault) = &vault {
            password = Zeroizing::new(vault.get_password().map_err(vault_error)?);
        }
        if password.len() > 4096 || password.contains('\0') {
            return Err("无效的登录凭据".into());
        }

        let guard = if let Some(ssh) = ssh {
            authorize(dialect, Capability::SshTunnel)?;
            let runtime = Builder::new_multi_thread()
                .worker_threads(1)
                .enable_all()
                .build()
                .map_err(|_| "无法启动 SSH 转发服务")?;
            let endpoint = DatabaseEndpoint {
                host: config.host.clone(),
                port: config.port,
            };
            let tunnel = runtime
                .block_on(Tunnel::connect(ssh, endpoint))
                .map_err(|e| e.to_string())?;
            // Drop the authenticated forward before its Tokio runtime.
            Some((tunnel, runtime))
        } else {
            None
        };
        let route = guard.as_ref().map(|(tunnel, _)| tunnel.local_addr());
        let tls = config.tls;
        let ssh = route.is_some();
        let save = remember.then(|| password.clone());
        let worker = SessionWorker::connect_guarded(
            move || {
                let secret = (!password.is_empty()).then_some(password.as_str());
                match dialect {
                    Dialect::PostgreSql => {
                        Ok(Box::new(PostgresConnection::open(&config, secret, route)?))
                    }
                    Dialect::MySql | Dialect::MariaDb => {
                        Ok(Box::new(MySqlConnection::open_at(&config, secret, route)?))
                    }
                }
            },
            guard,
        )
        .map_err(error)?;
        authorize(worker.info.dialect, Capability::Connect)?;
        if let (Some(password), Some(vault)) = (save, vault) {
            vault.set_password(&password).map_err(vault_error)?;
        }
        Ok(Self::new(worker, tls, ssh))
    }
}

fn vault(dialect: Dialect, config: &ConnectionConfig) -> Outcome<keyring::Entry> {
    keyring::Entry::new("AnAnDB Studio Remote Database", &endpoint(dialect, config)?)
        .map_err(vault_error)
}

// Keep the exact legacy key format so switching shells does not orphan logins.
fn endpoint(dialect: Dialect, config: &ConnectionConfig) -> Outcome<String> {
    serde_json::to_string(&(
        dialect,
        config.host.to_ascii_lowercase(),
        config.port,
        &config.database,
        &config.username,
    ))
    .map_err(|_| "无法读取凭据标识".into())
}

fn vault_error(_: keyring::Error) -> String {
    "系统凭据库不可用，或该连接尚未保存密码".into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_the_existing_vault_key_and_rejects_ambiguous_credentials() {
        let config = ConnectionConfig {
            host: "Db.Example".into(),
            port: 5432,
            database: "Test".into(),
            username: "姓名".into(),
            tls: true,
            connect_timeout_ms: 2000,
        };
        assert_eq!(
            endpoint(Dialect::PostgreSql, &config).unwrap(),
            r#"["postgresql","db.example",5432,"Test","姓名"]"#
        );
        let invalid = Connect {
            dialect: Dialect::PostgreSql,
            config,
            password: Zeroizing::new("discard".into()),
            remember: false,
            use_saved: true,
            ssh: None,
        };
        assert!(Remote::connect(invalid).is_err());
    }
}

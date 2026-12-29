use crate::error::{AppError, AppErrorCode};
use anovadbstudio_extensions::{
    Capability, DriverRegistry, Engine, RegistryError, builtin_drivers,
};
use std::sync::OnceLock;

static DRIVERS: OnceLock<Result<DriverRegistry<Engine>, RegistryError>> = OnceLock::new();

pub(crate) fn resolve(engine: Engine, capability: Capability) -> Result<Engine, AppError> {
    let registry = DRIVERS
        .get_or_init(|| builtin_drivers(env!("CARGO_PKG_VERSION")))
        .as_ref()
        .map_err(|error| AppError::new(AppErrorCode::Internal, error.to_string()))?;
    Ok(*registry
        .resolve(engine, capability)
        .map_err(|error| AppError::new(AppErrorCode::InvalidArgument, error.to_string()))?
        .implementation)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grants_mutation_dispatch_for_drivers_that_support_it() {
        assert!(resolve(Engine::MySql, Capability::EditRows).is_ok());
        assert!(resolve(Engine::MariaDb, Capability::DesignSchema).is_ok());
        assert!(resolve(Engine::PostgreSql, Capability::EditRows).is_ok());
    }

    #[test]
    fn registers_all_engines_and_only_remote_engines_allow_tunnels() {
        let registry = builtin_drivers(env!("CARGO_PKG_VERSION")).unwrap();
        assert_eq!(registry.manifests().count(), 4);
        assert!(matches!(
            registry.resolve(Engine::Sqlite, Capability::SshTunnel),
            Err(RegistryError::UnsupportedCapability)
        ));
        for engine in [Engine::PostgreSql, Engine::MySql, Engine::MariaDb] {
            assert_eq!(resolve(engine, Capability::SshTunnel).unwrap(), engine);
        }
    }
}

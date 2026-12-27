//! Built-in manifests and explicit grants shared by the native desktop adapters.
use crate::{
    Capability, DriverRegistry, EXTENSION_API_VERSION, Engine, Manifest, Permission, RegistryError,
    Version, VersionReq,
};
use std::collections::{BTreeMap, BTreeSet};

pub fn builtin_drivers(version: &str) -> Result<DriverRegistry<Engine>, RegistryError> {
    let app_version = Version::parse(version).map_err(|_| RegistryError::IncompatibleVersion)?;
    let supported_app = VersionReq::parse(&format!("={app_version}"))
        .map_err(|_| RegistryError::IncompatibleVersion)?;
    let mut registry = DriverRegistry::new(app_version.clone());
    for (engine, id) in [
        (Engine::Sqlite, "anandb.sqlite"),
        (Engine::PostgreSql, "anandb.postgresql"),
        (Engine::MySql, "anandb.mysql"),
        (Engine::MariaDb, "anandb.mariadb"),
    ] {
        let mut capabilities =
            BTreeSet::from([Capability::Connect, Capability::Query, Capability::Browse]);
        let mut requested_permissions =
            BTreeSet::from([Permission::ReadMetadata, Permission::ExecuteUserSql]);
        capabilities.extend([Capability::EditRows, Capability::DesignSchema]);
        requested_permissions.extend([Permission::EditRows, Permission::ModifySchema]);
        if engine == Engine::Sqlite {
            requested_permissions.insert(Permission::OpenSelectedDatabase);
        } else {
            capabilities.insert(Capability::SshTunnel);
            requested_permissions.extend([
                Permission::ConnectToDatabaseEndpoint,
                Permission::ForwardDatabaseEndpoint,
            ]);
        }
        registry.register(
            Manifest {
                id: id.into(),
                version: app_version.clone(),
                api_version: EXTENSION_API_VERSION,
                compatible_app: supported_app.clone(),
                engine,
                capabilities,
                permissions: requested_permissions,
                settings: BTreeMap::new(),
            },
            engine,
            builtin_permission_policy(engine),
        )?;
        registry.activate(engine, &BTreeMap::new())?;
    }
    Ok(registry)
}

fn builtin_permission_policy(engine: Engine) -> BTreeSet<Permission> {
    match engine {
        Engine::Sqlite => [
            Permission::OpenSelectedDatabase,
            Permission::ReadMetadata,
            Permission::ExecuteUserSql,
            Permission::EditRows,
            Permission::ModifySchema,
        ]
        .into(),
        Engine::PostgreSql | Engine::MySql | Engine::MariaDb => [
            Permission::ConnectToDatabaseEndpoint,
            Permission::ReadMetadata,
            Permission::ExecuteUserSql,
            Permission::ForwardDatabaseEndpoint,
            Permission::EditRows,
            Permission::ModifySchema,
        ]
        .into(),
    }
}

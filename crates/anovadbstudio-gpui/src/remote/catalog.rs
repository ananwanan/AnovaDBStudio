//! Catalog definitions and read-only, same-engine synchronization previews.
use anovadbstudio_core::{Dialect, SchemaObject, SchemaObjectKind as Kind, SchemaSnapshot};
use anovadbstudio_extensions::Capability;

use super::{Outcome, Remote, authorize, error};

impl Remote {
    pub fn definition(&self, object: &SchemaObject) -> Outcome<Option<String>> {
        authorize(self.dialect(), Capability::Browse)?;
        let definition = self
            .worker
            .definition(object.namespace.clone(), object.kind, object.name.clone())
            .map_err(error)?;
        Ok(definition.or_else(|| object.definition.clone()))
    }

    pub fn sync_preview(
        &self,
        target: &Remote,
        object: &SchemaObject,
        target_namespace: String,
    ) -> Outcome<String> {
        let dialect = self.dialect();
        if target.dialect() != dialect {
            return Err("同步预览需要相同类型的数据库".into());
        }
        authorize(dialect, Capability::Browse)?;
        let source = self.worker.schema().map_err(error)?;
        let refreshed = source
            .objects
            .iter()
            .find(|candidate| {
                candidate.namespace == object.namespace
                    && candidate.kind == object.kind
                    && candidate.name == object.name
            })
            .ok_or("源对象已变化，请刷新目录")?;
        let other = if self.session == target.session {
            None
        } else {
            Some(target.worker.schema().map_err(error)?)
        };
        review_target(
            dialect,
            refreshed,
            other.as_ref().unwrap_or(&source),
            &target_namespace,
        )?;
        // Synchronization requires the driver's canonical deparsed definition,
        // never a cached display string or user-supplied SQL.
        let definition = self
            .worker
            .definition(
                refreshed.namespace.clone(),
                refreshed.kind,
                refreshed.name.clone(),
            )
            .map_err(error)?
            .ok_or("当前会话不能安全地还原源定义，请检查权限及 PostgreSQL search_path")?;
        match dialect {
            Dialect::PostgreSql => {
                let columns = refreshed
                    .columns
                    .iter()
                    .map(|c| c.name.clone())
                    .collect::<Vec<_>>();
                let sql = anovadbstudio_driver_pg::schema_sync::create_view_preview(
                    &target_namespace,
                    &refreshed.name,
                    &columns,
                    &definition,
                )
                .map_err(error)?;
                Ok(format!(
                    "-- 仅供预览。请核对目标库中的依赖对象和权限，在独立事务中执行。\n-- 不复制所有者或授权。\n{sql}"
                ))
            }
            Dialect::MySql | Dialect::MariaDb => {
                let sql = anovadbstudio_driver_mysql::schema_sync::create_table_preview(
                    &target_namespace,
                    &refreshed.name,
                    &definition,
                )
                .map_err(error)?;
                Ok(format!(
                    "-- 仅供预览。DDL 会隐式提交，请先备份并使用独立连接。\n-- 仅创建空表，不复制行、触发器或权限。请核对引擎、字符集和自增起始值。\n{sql}"
                ))
            }
        }
    }
}

fn review_target(
    dialect: Dialect,
    object: &SchemaObject,
    target: &SchemaSnapshot,
    namespace: &str,
) -> Outcome<()> {
    let pg = dialect == Dialect::PostgreSql;
    if pg {
        if object.kind != Kind::View || object.namespace != namespace {
            return Err("PostgreSQL 仅支持同步同名模式中的普通视图".into());
        }
    } else if object.kind != Kind::Table
        || !object.foreign_keys.is_empty()
        || !object
            .attributes
            .get("engine")
            .is_some_and(|e| e.eq_ignore_ascii_case("InnoDB"))
    {
        return Err("MySQL / MariaDB 仅支持同步无外键的普通 InnoDB 表".into());
    }
    if !target.namespaces.iter().any(|n| n == namespace) {
        return Err("目标模式不存在或没有访问权限".into());
    }
    if target.objects.iter().any(|other| {
        other.namespace == namespace
            && if pg {
                other.name == object.name
            } else {
                other.name.eq_ignore_ascii_case(&object.name)
            }
    }) {
        return Err("目标已有同名对象，无法生成新建预览".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requires_an_absent_target_and_a_portable_source() {
        let mut object = SchemaObject {
            namespace: "public".into(),
            name: "Items".into(),
            kind: Kind::View,
            definition: None,
            columns: vec![],
            parent: None,
            foreign_keys: vec![],
            attributes: Default::default(),
        };
        let mut target = SchemaSnapshot {
            namespaces: vec!["public".into(), "other".into()],
            objects: vec![],
        };
        assert!(review_target(Dialect::PostgreSql, &object, &target, "public").is_ok());
        assert!(review_target(Dialect::PostgreSql, &object, &target, "other").is_err());
        object.kind = Kind::Table;
        assert!(review_target(Dialect::PostgreSql, &object, &target, "public").is_err());
        assert!(review_target(Dialect::MariaDb, &object, &target, "other").is_err());
        object.attributes.insert("engine".into(), "InnoDB".into());
        assert!(review_target(Dialect::MariaDb, &object, &target, "other").is_ok());
        target.objects.push(SchemaObject {
            namespace: "other".into(),
            name: "ITEMS".into(),
            ..object.clone()
        });
        assert!(review_target(Dialect::MySql, &object, &target, "other").is_err());
    }
}

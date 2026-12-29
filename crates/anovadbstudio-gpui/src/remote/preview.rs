//! One-shot reviews. File contents and plans are captured here and consumed
//! by the explicit confirm action. Never reopen a reviewed file when applying.

use std::{
    collections::BTreeSet,
    fs::File,
    path::PathBuf,
    time::{Duration, Instant},
};

use anovadbstudio_core::{DatabaseError, Dialect, SchemaObjectKind};
use anovadbstudio_driver_mysql::ddl::{self as mysql, DdlChange};
use anovadbstudio_driver_pg::ddl as pg;
use anovadbstudio_extensions::Capability;
use anovadbstudio_query::import;
use serde_json::json;

use super::{BrowseRequest, Outcome, Remote, authorize, edits, error};

enum Operation {
    Import(edits::Batch),
    Pg(pg::DdlRequest, pg::DdlPlan),
    MySql(mysql::DdlRequest),
}

pub struct Preview {
    pub description: String,
    session: u64,
    created: Instant,
    operation: Box<Operation>,
}

impl Remote {
    fn preview(&self, description: String, operation: Operation) -> Preview {
        Preview {
            description,
            created: Instant::now(),
            session: self.session,
            operation: Box::new(operation),
        }
    }

    pub fn preview_import(&self, request: BrowseRequest, path: PathBuf) -> Outcome<Preview> {
        authorize(self.dialect(), Capability::EditRows)?;
        let invalid = "请选择本地 JSON Lines 文件";
        if !path.is_file() {
            return Err(invalid.into());
        }
        let file = File::open(&path).map_err(|_| invalid)?;
        if !file.metadata().is_ok_and(|m| m.is_file()) {
            return Err(invalid.into());
        }
        let rows = import::parse(file, self.dialect()).map_err(error)?;
        let mut names = BTreeSet::new();
        for name in rows.iter().flat_map(|row| row.keys()) {
            names.insert(name.as_str());
            if names.len() > 256 {
                return Err("一次导入最多支持 256 列".into());
            }
        }
        let description = format!(
            "将 {:?} 的 {} 行插入 {:?}.{:?}。\n列 {names:?}\n使用独立事务，校验表结构和主键，成功后自动提交。",
            path.file_name().ok_or(invalid)?,
            rows.len(),
            request.namespace,
            request.table,
        );
        let batch = self.import_batch(request, rows)?;
        Ok(self.preview(description, Operation::Import(batch)))
    }

    pub fn preview_schema(&self, json: String) -> Outcome<Preview> {
        authorize(self.dialect(), Capability::DesignSchema)?;
        if !self.worker.info.capabilities.schema_designer {
            return Err("连接不支持结构设计".into());
        }
        if json.len() > pg::MAX_DDL_REQUEST_BYTES {
            return Err("结构变更请求不能超过 512 KiB".into());
        }
        let invalid = |e: serde_json::Error| {
            format!(
                "无效的结构变更请求（第 {} 行第 {} 列）",
                e.line(),
                e.column()
            )
        };
        match self.dialect() {
            Dialect::PostgreSql => {
                let request: pg::DdlRequest = serde_json::from_str(&json).map_err(invalid)?;
                let (request, plan) = self
                    .worker
                    .call(move |driver| {
                        let plan = edits::postgres(driver)?.plan_ddl(&request)?;
                        Ok((request, plan))
                    })
                    .map_err(error)?;
                let risk = if plan.destructive {
                    "可能丢失数据，请先备份。"
                } else {
                    ""
                };
                let description = format!(
                    "PostgreSQL · 独立事务，重新校验对象后提交。\n{risk}{}\n\n{}",
                    plan.warnings.join("\n"),
                    plan.sql,
                );
                Ok(self.preview(description, Operation::Pg(request, plan)))
            }
            Dialect::MySql | Dialect::MariaDb => {
                let mut request: mysql::DdlRequest =
                    serde_json::from_str(&json).map_err(invalid)?;
                let (request, plan) = self
                    .worker
                    .call(move |driver| {
                        if let Some(kind) = existing_object(&request.change) {
                            let definition = driver
                                .definition(&request.namespace, kind, &request.name)?
                                .ok_or_else(|| DatabaseError::invalid("无法获取对象定义"))?;
                            if request
                                .expected_definition
                                .as_ref()
                                .is_some_and(|s| s != &definition)
                            {
                                return Err(DatabaseError::invalid("对象定义已变化，请重新审阅"));
                            }
                            request.expected_definition = Some(definition);
                        }
                        let plan = edits::mysql(driver)?.plan_ddl(&request)?;
                        Ok((request, plan))
                    })
                    .map_err(error)?;
                let description = format!(
                    "MySQL / MariaDB · 独立连接，DDL 会隐式提交，无法通过 SQL 回滚。请先备份。\n风险 {:?} · {}\n{}\n\n{}",
                    plan.risk, plan.affected_object, plan.recovery, plan.sql,
                );
                Ok(self.preview(description, Operation::MySql(request)))
            }
        }
    }

    /// Only called in response to the review dialog's explicit confirmation.
    pub fn apply(&self, preview: Preview) -> Outcome<String> {
        if preview.session != self.session || preview.created.elapsed() > Duration::from_secs(600) {
            return Err("预览已过期或来自其他连接，请重新预览".into());
        }
        let capability = match &*preview.operation {
            Operation::Import(_) => Capability::EditRows,
            _ => Capability::DesignSchema,
        };
        authorize(self.dialect(), capability)?;
        self.worker
            .call(move |driver| match *preview.operation {
                Operation::Import(batch) => edits::apply(driver, batch),
                Operation::Pg(request, reviewed) => {
                    edits::postgres(driver)?.apply_ddl(&request, &reviewed, true)?;
                    Ok("PostgreSQL 结构变更已提交".into())
                }
                Operation::MySql(request) => {
                    let applied = edits::mysql(driver)?.apply_ddl(request, true)?;
                    Ok(format!("DDL 已隐式提交 · {}", applied.affected_object))
                }
            })
            .map_err(error)
    }
}

fn existing_object(change: &DdlChange) -> Option<SchemaObjectKind> {
    match change {
        DdlChange::CreateDatabase { .. }
        | DdlChange::CreateTable { .. }
        | DdlChange::CreateView { .. } => None,
        DdlChange::DropView | DdlChange::ReplaceView { .. } => Some(SchemaObjectKind::View),
        DdlChange::DropTrigger => Some(SchemaObjectKind::Trigger),
        _ => Some(SchemaObjectKind::Table),
    }
}

pub fn schema_example(dialect: Dialect, namespace: &str) -> String {
    let example = match dialect {
        Dialect::PostgreSql => json!({
            "namespace": namespace,
            "change": {
                "kind": "createTable", "table": "items",
                "columns": [{"name": "id", "columnType": "bigint", "notNull": true}],
                "primaryKey": ["id"]
            }
        }),
        Dialect::MySql | Dialect::MariaDb => json!({
            "namespace": namespace, "name": "items",
            "change": {
                "kind": "createTable", "engine": "innoDb",
                "columns": [{
                    "name": "id", "dataType": {"type": "bigInt", "unsigned": false},
                    "nullable": false, "autoIncrement": true
                }],
                "primaryKey": ["id"]
            }
        }),
    };
    format!("{example:#}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn example_plans_use_each_engines_driver_contract() {
        let namespace = "test \" schema";
        let pg: pg::DdlRequest =
            serde_json::from_str(&schema_example(Dialect::PostgreSql, namespace)).unwrap();
        assert_eq!(pg.namespace, namespace);
        assert!(matches!(pg.change, pg::Change::CreateTable { .. }));
        for dialect in [Dialect::MySql, Dialect::MariaDb] {
            let mysql: mysql::DdlRequest =
                serde_json::from_str(&schema_example(dialect, namespace)).unwrap();
            assert_eq!(mysql.namespace, namespace);
            assert!(matches!(mysql.change, DdlChange::CreateTable { .. }));
            assert!(existing_object(&mysql.change).is_none());
        }
    }
}

//! Build driver change sets from an immutable, connection-scoped page.

use std::{
    any::Any,
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

use anovadbstudio_core::{DatabaseConnection, DatabaseError, Dialect, SchemaObjectKind};
use anovadbstudio_driver_mysql::{MySqlConnection, edit as mysql};
use anovadbstudio_driver_pg::{PostgresConnection, edit as pg};
use anovadbstudio_extensions::Capability;
use anovadbstudio_query::import::{MAX_IMPORT_ROWS, Row};

use super::{BrowseRequest, Edit, Grid, Outcome, Remote, SchemaSnapshot, Source, authorize, error};
use crate::model::Value;

pub(super) type Catalog = BTreeMap<(String, String), Vec<(String, bool)>>;

pub(super) fn catalog(schema: &SchemaSnapshot, dialect: Dialect) -> Catalog {
    schema
        .objects
        .iter()
        .filter(|obj| {
            obj.kind == SchemaObjectKind::Table
                && (dialect == Dialect::PostgreSql
                    || obj.attributes.get("engine").is_some_and(|e| e == "InnoDB"))
                && obj.columns.iter().any(|c| c.primary_key_position.is_some())
                && !obj
                    .columns
                    .iter()
                    .any(|c| c.primary_key_position.is_some() && c.nullable)
        })
        .map(|obj| {
            let columns = obj
                .columns
                .iter()
                .map(|column| {
                    let generated = obj
                        .attributes
                        .get(&format!("column.{}.extra", column.name))
                        .is_some_and(|extra| {
                            let extra = extra.to_ascii_uppercase();
                            extra.contains("VIRTUAL GENERATED")
                                || extra.contains("STORED GENERATED")
                        });
                    (column.name.clone(), !generated)
                })
                .collect();
            ((obj.namespace.clone(), obj.name.clone()), columns)
        })
        .collect()
}

pub(super) struct Originals {
    session: u64,
    namespace: String,
    table: String,
    definition: String,
    columns: Vec<(String, bool)>,
    rows: Vec<Vec<Value>>,
}

impl Originals {
    pub(super) fn attach(mut self, grid: &mut Grid) -> Outcome<()> {
        if !self
            .columns
            .iter()
            .map(|(name, _)| name)
            .eq(grid.columns.iter().map(|c| &c.name))
        {
            return Err("表结构已变化，请刷新目录".into());
        }
        // A driver-only wire representation cannot be converted back to an edit value.
        for row in &grid.rows {
            for ((_, writable), value) in self.columns.iter_mut().zip(row) {
                *writable &= !matches!(value, Value::Opaque(_));
            }
        }
        grid.writable = self.columns.iter().map(|(_, writable)| *writable).collect();
        self.rows = grid.rows.clone();
        grid.originals = Some(Arc::new(self));
        Ok(())
    }
}

impl Remote {
    fn review_columns(&self, request: &BrowseRequest) -> Outcome<Vec<(String, bool)>> {
        authorize(self.dialect(), Capability::EditRows)?;
        if !self.worker.info.capabilities.editable_rows {
            return Err("连接不支持编辑".into());
        }
        self.editable
            .lock()
            .map_err(|_| "无法读取表结构")?
            .get(&(request.namespace.clone(), request.table.clone()))
            .cloned()
            .ok_or_else(|| "仅可编辑具有可靠主键的普通表，MySQL / MariaDB 还要求使用 InnoDB".into())
    }

    pub(super) fn review_table(&self, request: &BrowseRequest) -> Outcome<Originals> {
        let columns = self.review_columns(request)?;
        let definition = self
            .worker
            .definition(
                request.namespace.clone(),
                SchemaObjectKind::Table,
                request.table.clone(),
            )
            .map_err(error)?
            .filter(|s| !s.is_empty())
            .ok_or("无法校验表结构")?;
        Ok(Originals {
            session: self.session,
            namespace: request.namespace.clone(),
            table: request.table.clone(),
            definition,
            columns,
            rows: Vec::new(),
        })
    }

    pub(super) fn import_batch(&self, request: BrowseRequest, rows: Vec<Row>) -> Outcome<Batch> {
        let Originals {
            columns,
            definition,
            ..
        } = self.review_table(&request)?;
        if rows.iter().flat_map(|row| row.keys()).any(|field| {
            !columns
                .iter()
                .any(|(name, writable)| name == field && *writable)
        }) {
            return Err("导入包含当前表不存在或只读的列".into());
        }
        anovadbstudio_query::import::check_batch(&rows, &definition).map_err(error)?;
        Ok(Batch {
            namespace: request.namespace,
            table: request.table,
            expected_definition: definition,
            changes: rows
                .into_iter()
                .map(|values| pg::RowChange::Insert { values })
                .collect(),
        })
    }

    pub(super) fn commit_edits(&self, grid: &Grid, changes: Vec<Edit>) -> Outcome<String> {
        authorize(self.dialect(), Capability::EditRows)?;
        let batch = build_batch(grid, self.session, changes)?;
        self.worker
            .call(move |driver| apply(driver, batch))
            .map_err(error)
    }
}

// Both drivers have the same structured change contract. Keep values typed
// throughout, converting the request once at the MySQL dispatch boundary.
pub(super) type Batch = pg::EditRequest;

pub(super) fn build_batch(grid: &Grid, session: u64, edits: Vec<Edit>) -> Outcome<Batch> {
    let Source::Table(target) = &grid.source else {
        return Err("查询结果只读".into());
    };
    let originals = grid
        .originals
        .as_ref()
        .and_then(|v| v.downcast_ref::<Originals>())
        .filter(|o| {
            grid.read_only.is_none()
                && o.session == session
                && o.namespace == target.namespace
                && o.table == target.table
        })
        .ok_or("此表页已失效或仅可读取")?;
    if !(1..=MAX_IMPORT_ROWS).contains(&edits.len()) {
        return Err("远程编辑每次提交 1–64 行".into());
    }
    let values = |fields: Vec<(usize, Value)>| -> Outcome<Row> {
        let mut row = Row::new();
        for (index, value) in fields {
            let (name, _) = originals
                .columns
                .get(index)
                .filter(|(_, writable)| *writable)
                .ok_or("无法写入所选字段")?;
            if row.insert(name.clone(), value).is_some() {
                return Err("单行内不能重复指定同一字段".into());
            }
        }
        Ok(row)
    };
    let mut seen = BTreeSet::new();
    let mut original = |index: usize| -> Outcome<Vec<Value>> {
        if !seen.insert(index) {
            return Err("请将同一行的修改合并后再提交".into());
        }
        originals
            .rows
            .get(index)
            .filter(|row| row.len() == originals.columns.len())
            .cloned()
            .ok_or_else(|| "无法定位原始行".into())
    };
    let mut changes = Vec::with_capacity(edits.len());
    let mut bytes = originals.definition.len();
    for edit in edits {
        let change = match edit {
            Edit::Insert(fields) => pg::RowChange::Insert {
                values: values(fields)?,
            },
            Edit::Update(index, fields) => pg::RowChange::Update {
                original: original(index)?,
                values: values(fields)?,
            },
            Edit::Delete(index) => pg::RowChange::Delete {
                original: original(index)?,
            },
        };
        let (before, after) = match &change {
            pg::RowChange::Insert { values } => (&[][..], Some(values)),
            pg::RowChange::Update { original, values } => (original.as_slice(), Some(values)),
            pg::RowChange::Delete { original } => (original.as_slice(), None),
        };
        bytes += serde_json::to_vec(&(before, after))
            .map_err(|_| "无法校验编辑大小")?
            .len();
        if bytes > pg::MAX_EDIT_BYTES.min(mysql::MAX_EDIT_BYTES) {
            return Err("远程编辑每批不能超过 1 MiB".into());
        }
        changes.push(change);
    }
    Ok(Batch {
        namespace: originals.namespace.clone(),
        table: originals.table.clone(),
        expected_definition: originals.definition.clone(),
        changes,
    })
}

pub(super) fn postgres(
    driver: &mut dyn DatabaseConnection,
) -> Result<&mut PostgresConnection, DatabaseError> {
    (driver as &mut dyn Any)
        .downcast_mut::<PostgresConnection>()
        .ok_or_else(|| DatabaseError::invalid("PostgreSQL 驱动不可用"))
}

pub(super) fn mysql(
    driver: &mut dyn DatabaseConnection,
) -> Result<&mut MySqlConnection, DatabaseError> {
    (driver as &mut dyn Any)
        .downcast_mut::<MySqlConnection>()
        .ok_or_else(|| DatabaseError::invalid("MySQL / MariaDB 驱动不可用"))
}

pub(super) fn apply(
    driver: &mut dyn DatabaseConnection,
    batch: Batch,
) -> Result<String, DatabaseError> {
    let (inserted, updated, deleted) = match driver.info().dialect {
        Dialect::PostgreSql => {
            let summary = postgres(driver)?.apply_edits(batch)?;
            (summary.inserted, summary.updated, summary.deleted)
        }
        Dialect::MySql | Dialect::MariaDb => {
            let changes = batch
                .changes
                .into_iter()
                .map(|change| match change {
                    pg::RowChange::Insert { values } => mysql::RowChange::Insert { values },
                    pg::RowChange::Update { original, values } => {
                        mysql::RowChange::Update { original, values }
                    }
                    pg::RowChange::Delete { original } => mysql::RowChange::Delete { original },
                })
                .collect();
            let summary = mysql(driver)?.apply_edits(mysql::EditRequest {
                namespace: batch.namespace,
                table: batch.table,
                expected_definition: batch.expected_definition,
                changes,
            })?;
            (summary.inserted, summary.updated, summary.deleted)
        }
    };
    Ok(format!(
        "独立事务已提交 · 新增 {inserted} · 更新 {updated} · 删除 {deleted}"
    ))
}

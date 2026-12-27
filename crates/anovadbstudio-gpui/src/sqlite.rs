//! Adapt the existing SQLite worker without sharing its connection or replaying SQL.

mod edits;
#[cfg(test)]
mod tests;

use std::{collections::BTreeMap, fs::File, path::PathBuf, sync::Arc};

use anovadbstudio_core::{ForeignKey, SchemaColumn, SchemaObject, SchemaObjectKind as Kind};
use anovadbstudio_driver_sqlite::{
    self as sqlite, OpenMode, SchemaObjectKind, SqliteDatabase,
    browse::{BrowseCell, Filter, FilterOperator, FilterValue, Sort, TableRequest},
    query::{Cell, StatementResult},
    worker::ConnectionWorker,
};

use crate::model::{
    Backend, BrowseRequest, Edit, Grid, Outcome, QueryColumn, Report, SchemaSnapshot, Source, Value,
};
pub use edits::{hidden_rowid, prior_cells, reanchor, row_editable, validate_draft};

const TIMEOUT_MS: u64 = 30_000;

/// Only ordinary main-schema tables support SQLite's interactive browse sessions.
/// Generate a bounded, user-reviewable tab for views and virtual tables.
pub fn preview_sql(object: &str) -> String {
    format!(
        "SELECT * FROM main.\"{}\" LIMIT 200;",
        object.replace('"', "\"\"")
    )
}

pub struct Sqlite {
    pub worker: Arc<ConnectionWorker>,
    pub path: PathBuf,
    pub read_only: bool,
}

pub(crate) fn table_request(request: BrowseRequest, filter: Option<Filter>) -> TableRequest {
    TableRequest {
        schema: request.namespace,
        table: request.table,
        sort: request.sort.map(|sort| Sort {
            column: sort.column,
            descending: sort.descending,
        }),
        filter: filter.or_else(|| {
            request.filter.map(|filter| Filter {
                column: filter.column,
                operator: if filter.value.is_some() {
                    FilterOperator::Eq
                } else {
                    FilterOperator::IsNull
                },
                value: filter.value.map(FilterValue::Text),
            })
        }),
    }
}

impl Sqlite {
    pub fn open(path: PathBuf, read_only: bool, create: bool) -> Outcome<Self> {
        if create {
            if read_only {
                return Err("只读连接不能创建数据库".into());
            }
            // Empty files are valid SQLite databases. Never truncate a path even
            // when the native save dialog offered to replace an existing file.
            File::create_new(&path)
                .map_err(|error| format!("无法新建数据库，未覆盖已有文件。{error}"))?;
        }
        let mode = if read_only {
            OpenMode::ReadOnly
        } else {
            OpenMode::ReadWrite
        };
        let db = SqliteDatabase::open_existing(path, mode).map_err(|error| error.to_string())?;
        Ok(Self {
            path: db.path().to_owned(),
            read_only,
            worker: Arc::new(ConnectionWorker::new(db)?),
        })
    }

    pub fn browse_filtered(&self, request: BrowseRequest, filter: Option<Filter>) -> Outcome<Grid> {
        request.validate().map_err(|error| error.message)?;
        let offset = usize::try_from(request.offset).map_err(|_| "分页偏移过大")?;
        let limit = usize::from(request.limit);
        let table = table_request(request, filter);
        let name = table.table.clone();
        let mut info = self
            .worker
            .open_table_counting(table, TIMEOUT_MS, true)
            .map_err(|error| error.message)?;
        info.max_page_size = info.max_page_size.min(limit);
        let source = Source::Sqlite(info);
        self.page(&source, offset)
            .map(|mut grid| {
                edits::set_table_name(&mut grid, name);
                grid
            })
            .inspect_err(|_| self.release(&source))
    }

    fn statement_grid(&self, statement: StatementResult, notes: &mut Vec<String>) -> Grid {
        let number = statement.index + 1;
        if let Some(info) = statement.full_result {
            let source = Source::Sqlite(info);
            match self.page(&source, 0) {
                Ok(grid) => return grid,
                Err(error) => {
                    self.release(&source);
                    notes.push(format!("语句 {number} 快照不可用，显示预览。{error}"));
                }
            }
        } else if let Some(error) = statement.full_result_error {
            notes.push(format!("语句 {number} 未保存快照。{error}"));
        }
        if statement.truncated {
            notes.push(format!(
                "语句 {number} 仅预览前 {} 行",
                statement.rows.len()
            ));
        }
        Grid {
            source: Source::Preview,
            columns: columns(statement.columns),
            total: (!statement.truncated).then_some(statement.rows.len()),
            rows: statement
                .rows
                .into_iter()
                .map(|row| row.into_iter().map(preview).collect())
                .collect(),
            offset: 0,
            next: None,
            writable: Vec::new(),
            read_only: Some(
                if statement.truncated {
                    "结果已截断"
                } else {
                    "SQL 预览"
                }
                .into(),
            ),
            originals: None,
        }
    }
}

impl Backend for Sqlite {
    fn schema(&self) -> Outcome<SchemaSnapshot> {
        let schema = self.worker.schema().map_err(|error| error.to_string())?;
        Ok(SchemaSnapshot {
            namespaces: vec![schema.schema],
            objects: schema.objects.into_iter().map(object).collect(),
        })
    }

    fn start(&self, sql: String, timeout_ms: u64, capture: bool, _script: bool) -> Outcome<String> {
        self.worker.start(sql, timeout_ms, capture)
    }

    fn poll(&self, id: &str) -> Outcome<Option<Report>> {
        let Some(result) = self.worker.poll(id)?.result else {
            return Ok(None);
        };
        let statements = result.statements.len();
        let error_offset = result.error.as_ref().map(|error| error.offset);
        let mut notes = vec![format!("已执行 {statements} 条语句")];
        let mut sets = Vec::new();
        for statement in result.statements {
            let number = statement.index + 1;
            if statement.affected_rows != "0" {
                notes.push(format!("语句 {number} 影响 {} 行", statement.affected_rows));
            }
            if !statement.columns.is_empty() {
                sets.push((
                    format!("结果 {number}"),
                    self.statement_grid(statement, &mut notes),
                ));
            }
        }
        let error = result.error.map(|error| {
            let status = match result.status.as_str() {
                "cancelled" => "已取消",
                "timedOut" => "已超时",
                _ => "执行失败",
            };
            let boundary = if result.rolled_back {
                "未提交的事务已回滚"
            } else if result.transaction_open {
                "事务仍处于打开状态"
            } else {
                "已提交的修改仍然有效"
            };
            format!(
                "语句 {} {status}（UTF-16 偏移 {}）。{boundary}。{}",
                error.statement_index + 1,
                error.offset,
                error.message
            )
        });
        Ok(Some(Report {
            sets,
            message: notes.join(" · "),
            error,
            transaction_open: result.transaction_open,
            elapsed_ms: result.elapsed_ms,
            statements,
            error_offset,
        }))
    }

    fn cancel(&self, id: &str) -> Outcome<()> {
        self.worker.cancel(id)
    }

    fn browse(&self, request: BrowseRequest) -> Outcome<Grid> {
        self.browse_filtered(request, None)
    }

    fn page(&self, source: &Source, offset: usize) -> Outcome<Grid> {
        let Source::Sqlite(info) = source else {
            return Err("该结果无法分页".into());
        };
        let page = self
            .worker
            .result_page(&info.id, offset, info.max_page_size, TIMEOUT_MS)
            .map_err(|error| error.message)?;
        let read_only = match &info.editing {
            None => Some("SQL 快照"),
            Some(edit) => edit.read_only_reason.map(|reason| match reason {
                "connection" => "连接为只读",
                "width" => "表过宽，无法获取行标识",
                _ => "缺少可靠的行标识",
            }),
        };
        let mut grid = Grid {
            source: source.clone(),
            columns: columns(info.columns.clone()),
            rows: page
                .rows
                .iter()
                .map(|row| row.iter().map(cell_value).collect())
                .collect(),
            offset,
            next: (!page.end).then_some(offset + page.rows.len()),
            total: info.row_count.or(info.observed_row_count),
            writable: Vec::new(),
            read_only: read_only.map(String::from),
            originals: None,
        };
        if let Some(edit) = &info.editing
            && read_only.is_none()
        {
            grid.writable.clone_from(&edit.writable);
            grid.originals = Some(Arc::new(edits::Originals::new(
                &self.worker,
                info,
                offset,
                page,
            )));
        }
        Ok(grid)
    }

    fn release(&self, source: &Source) {
        if let Source::Sqlite(info) = source {
            let _ = self.worker.close_result(&info.id);
        }
    }

    fn commit(&self, grid: &Grid, changes: Vec<Edit>) -> Outcome<String> {
        edits::commit(&self.worker, grid, changes)
    }

    fn close(&self) {
        let _ = self.worker.close();
    }
}

fn columns(names: Vec<String>) -> Vec<QueryColumn> {
    names
        .into_iter()
        .map(|name| QueryColumn {
            name,
            type_name: String::new(),
        })
        .collect()
}

fn preview(cell: Cell) -> Value {
    match cell {
        Cell::Null => Value::Null,
        Cell::Integer(v) => Value::Integer(v),
        Cell::Real(v) => Value::Real(v),
        Cell::Text(v) => Value::Text(v),
        Cell::Blob(v) => Value::Binary(v),
        Cell::TextBytes(v) => Value::Opaque(v),
    }
}

fn cell_value(cell: &BrowseCell) -> Value {
    match cell {
        BrowseCell::Null => Value::Null,
        BrowseCell::Integer { value } => Value::Integer(value.clone()),
        BrowseCell::Real { value } => Value::Real(value.clone()),
        BrowseCell::Text { value } => Value::Text(value.clone()),
        BrowseCell::Blob { value } => Value::Binary(value.clone()),
        BrowseCell::TextBytes { value } => Value::Opaque(value.clone()),
        BrowseCell::TextPreview { value, bytes } => {
            Value::EngineText(format!("{value}… [TEXT · {bytes} B]"))
        }
        BrowseCell::BlobPreview { value, bytes } => {
            Value::EngineText(format!("0x{value}… [BLOB · {bytes} B]"))
        }
        BrowseCell::TextBytesPreview { value, bytes } => {
            Value::EngineText(format!("0x{value}… [TEXT · {bytes} B]"))
        }
    }
}

pub(crate) fn object(object: sqlite::SchemaObject) -> SchemaObject {
    let mut attributes = BTreeMap::new();
    if let Some(options) = object.table_options {
        attributes.insert("type".into(), options.table_type);
        attributes.insert("strict".into(), options.strict.to_string());
        attributes.insert("withoutRowid".into(), options.without_rowid.to_string());
    }
    let mut keys = BTreeMap::new();
    // PRAGMA returns one record per column in (foreign-key id, position) order.
    for column in object.foreign_keys {
        let key = keys.entry(column.id).or_insert_with(|| ForeignKey {
            name: format!("fk_{}", column.id),
            target_namespace: "main".into(),
            target_table: column.target_table,
            source_columns: Vec::new(),
            target_columns: Vec::new(),
        });
        key.source_columns.push(column.source_column);
        // No target column list means a reference to the parent primary key.
        key.target_columns.extend(column.target_column);
    }
    SchemaObject {
        name: object.name,
        namespace: "main".into(),
        kind: match object.kind {
            SchemaObjectKind::Table => Kind::Table,
            SchemaObjectKind::View => Kind::View,
            SchemaObjectKind::Index => Kind::Index,
            SchemaObjectKind::Trigger => Kind::Trigger,
        },
        definition: object.ddl,
        columns: object
            .columns
            .into_iter()
            .map(|column| SchemaColumn {
                name: column.name,
                type_name: column.declared_type,
                nullable: !column.not_null,
                primary_key_position: u16::try_from(column.primary_key_position)
                    .ok()
                    .filter(|n| *n > 0),
                default_sql: column.default_sql,
            })
            .collect(),
        parent: matches!(
            object.kind,
            SchemaObjectKind::Trigger | SchemaObjectKind::Index
        )
        .then_some(object.table_name),
        foreign_keys: keys.into_values().collect(),
        attributes,
    }
}

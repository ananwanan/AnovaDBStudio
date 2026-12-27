//! Adapter for the existing thread-owned PostgreSQL, MySQL and MariaDB sessions.

mod catalog;
mod connect;
mod edits;
#[cfg(test)]
mod live;
mod preview;
#[cfg(test)]
mod tests;

use std::{
    io::BufWriter,
    path::PathBuf,
    sync::{
        Mutex, OnceLock,
        atomic::{AtomicU64, Ordering},
    },
};

use anovadbstudio_core::{DatabaseError, Dialect, MAX_PAGE_ROWS, QueryRequest, SchemaSnapshot};
use anovadbstudio_extensions::{
    Capability, DriverRegistry, Engine, RegistryError, builtin_drivers,
};
use anovadbstudio_query::{ExportFormat, ResultSummary, worker::SessionWorker};

use crate::model::{Backend, BrowseRequest, Edit, Grid, Outcome, Report, Source};
pub use connect::Connect;
pub use preview::{Preview, schema_example};

const PAGE: u16 = 50;

pub struct Remote {
    worker: SessionWorker,
    tls: bool,
    ssh: bool,
    // Worker job IDs are local counters. Never reuse a grid or a review on a
    // different session, including after reconnecting to the same endpoint.
    session: u64,
    editable: Mutex<edits::Catalog>,
    positions: Mutex<Option<Positions>>,
}

/// Read-only connection metadata. Keep credentials, addresses and key paths out
/// of the copyable status view. This is a snapshot, not a server health probe.
pub(crate) struct ConnectionInfo<'a> {
    pub version: &'a str,
    pub database: &'a str,
    pub connected: bool,
    pub tls: bool,
    pub ssh: bool,
    pub capabilities: anovadbstudio_core::DatabaseCapabilities,
}

// PostgreSQL counts Unicode scalar values from one. GPUI counts UTF-16 code
// units from zero. Keep only the extra surrogate positions, never the SQL.
struct Positions {
    job: String,
    len: usize,
    supplementary: Vec<usize>,
}

impl Positions {
    fn from_sql(sql: &str) -> Self {
        let mut supplementary = Vec::new();
        let mut len = 0;
        for ch in sql.chars() {
            if ch.len_utf16() == 2 {
                supplementary.push(len);
            }
            len += 1;
        }
        Self {
            job: String::new(),
            len,
            supplementary,
        }
    }

    fn offset(&self, job: &str, position: u32) -> Option<usize> {
        let index = (position as usize).checked_sub(1)?;
        (self.job == job && index <= self.len)
            .then(|| index + self.supplementary.partition_point(|n| *n < index))
    }
}

fn authorize(dialect: Dialect, capability: Capability) -> Outcome<()> {
    static REGISTRY: OnceLock<Result<DriverRegistry<Engine>, RegistryError>> = OnceLock::new();
    let engine = match dialect {
        Dialect::PostgreSql => Engine::PostgreSql,
        Dialect::MySql => Engine::MySql,
        Dialect::MariaDb => Engine::MariaDb,
    };
    REGISTRY
        .get_or_init(|| builtin_drivers(env!("CARGO_PKG_VERSION")))
        .as_ref()
        .map_err(|e| e.to_string())?
        .resolve(engine, capability)
        .map(|_| ())
        .map_err(|e| e.to_string())
}

fn error(e: DatabaseError) -> String {
    let mut text = e.message;
    if let Some(code) = e.sql_state {
        text.push_str(&format!(" · SQLSTATE {code}"));
    }
    if let Some(position) = e.position {
        text.push_str(&format!(" · 字符 {position}"));
    }
    text
}

impl Remote {
    fn new(worker: SessionWorker, tls: bool, ssh: bool) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        Self {
            worker,
            tls,
            ssh,
            session: NEXT.fetch_add(1, Ordering::Relaxed),
            editable: Mutex::default(),
            positions: Mutex::default(),
        }
    }

    pub fn dialect(&self) -> Dialect {
        self.worker.info.dialect
    }

    pub(crate) fn connection_info(&self) -> ConnectionInfo<'_> {
        let info = &self.worker.info;
        let mut capabilities = info.capabilities.clone();
        capabilities.query &= authorize(info.dialect, Capability::Query).is_ok();
        capabilities.browse &= authorize(info.dialect, Capability::Browse).is_ok();
        capabilities.editable_rows &= authorize(info.dialect, Capability::EditRows).is_ok();
        capabilities.schema_designer &= authorize(info.dialect, Capability::DesignSchema).is_ok();
        capabilities.explain &= capabilities.query;
        ConnectionInfo {
            version: &info.version,
            database: &info.database,
            connected: self.is_connected(),
            tls: self.tls,
            ssh: self.ssh,
            capabilities,
        }
    }

    fn job<'a>(&self, key: &'a str) -> Outcome<&'a str> {
        key.strip_prefix(&format!("{}:", self.session))
            .ok_or_else(|| "查询来自其他连接，请重新执行".to_owned())
    }

    fn result_grid(
        &self,
        job: &str,
        set: usize,
        summary: ResultSummary,
        offset: usize,
    ) -> Outcome<Grid> {
        let page = self
            .worker
            .page(self.job(job)?, set, offset, PAGE)
            .map_err(error)?;
        Ok(Grid {
            source: Source::Remote {
                job: job.to_owned(),
                set,
            },
            writable: vec![false; summary.columns.len()],
            columns: summary.columns,
            rows: page.rows,
            offset,
            next: page.next_offset,
            total: Some(summary.total_rows),
            read_only: Some("SQL 查询结果只读".into()),
            originals: None,
        })
    }

    /// Export all captured pages. A cancelled, expired or failed stream never
    /// publishes a partial file and an existing destination is never replaced.
    pub fn export(
        &self,
        job: &str,
        set: usize,
        format: ExportFormat,
        path: PathBuf,
    ) -> Outcome<String> {
        authorize(self.dialect(), Capability::Query)?;
        let id = self.job(job)?;
        self.worker.validate_export(id, set).map_err(error)?;
        if !path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case(format.extension()))
        {
            return Err(format!("请使用 .{} 文件扩展名", format.extension()));
        }
        let mut file = tempfile::NamedTempFile::new_in(path.parent().ok_or("请选择文件")?)
            .map_err(|_| "无法创建临时导出文件")?;
        let count = self
            .worker
            .export(
                id,
                set,
                format,
                true,
                &mut BufWriter::new(file.as_file_mut()),
            )
            .map_err(error)?;
        file.as_file().sync_all().map_err(|_| "导出文件写入失败")?;
        file.persist_noclobber(path)
            .map_err(|_| "无法保存导出文件，请选择未使用的文件名")?;
        Ok(format!("已导出 {count} 行"))
    }
}

impl Backend for Remote {
    fn schema(&self) -> Outcome<SchemaSnapshot> {
        authorize(self.dialect(), Capability::Browse)?;
        let schema = self.worker.schema().map_err(error)?;
        let catalog = edits::catalog(&schema, self.dialect());
        *self.editable.lock().map_err(|_| "无法读取表结构")? = catalog;
        Ok(schema)
    }

    fn start(&self, sql: String, timeout_ms: u64, _capture: bool, script: bool) -> Outcome<String> {
        authorize(self.dialect(), Capability::Query)?;
        if !self.worker.info.capabilities.query {
            return Err("此连接不支持 SQL 查询".into());
        }
        let positions = (self.dialect() == Dialect::PostgreSql
            && sql.len() <= anovadbstudio_core::MAX_SQL_BYTES)
            .then(|| Positions::from_sql(&sql));
        let id = self
            .worker
            .start(QueryRequest {
                sql,
                timeout_ms,
                script,
            })
            .map_err(error)?;
        let key = format!("{}:{id}", self.session);
        if let Some(mut positions) = positions
            && let Ok(mut active) = self.positions.lock()
        {
            positions.job = key.clone();
            *active = Some(positions);
        }
        Ok(key)
    }

    fn poll(&self, id: &str) -> Outcome<Option<Report>> {
        let status = self.worker.status(self.job(id)?).map_err(error)?;
        if status.running {
            return Ok(None);
        }
        let mut sets = Vec::new();
        let mut labels = Vec::new();
        for (index, summary) in status.results.into_iter().enumerate() {
            let number = index + 1;
            if !summary.complete {
                labels.push(format!("#{number} 未完成"));
            } else if summary.columns.is_empty() {
                let affected = summary.affected_rows.as_deref().unwrap_or("—");
                labels.push(format!("#{number} 影响 {affected} 行"));
            } else {
                let label = format!("结果 {number} · {} 行", summary.total_rows);
                labels.push(label.clone());
                sets.push((label, self.result_grid(id, index, summary, 0)?));
            }
        }
        Ok(Some(Report {
            sets,
            statements: labels.len(),
            error_offset: status.error.as_ref().and_then(|e| {
                self.positions
                    .lock()
                    .ok()?
                    .as_ref()?
                    .offset(id, e.position?)
            }),
            message: labels.join("  /  "),
            error: status.error.map(error),
            // The remote protocol does not expose the editor's transaction state.
            transaction_open: false,
            elapsed_ms: status.elapsed_ms,
        }))
    }

    fn cancel(&self, id: &str) -> Outcome<()> {
        self.worker.cancel(self.job(id)?).map_err(error)
    }

    fn browse(&self, request: BrowseRequest) -> Outcome<Grid> {
        authorize(self.dialect(), Capability::Browse)?;
        if !self.worker.info.capabilities.browse {
            return Err("此连接不支持浏览表".into());
        }
        request.validate().map_err(error)?;
        let offset = usize::try_from(request.offset).map_err(|_| "偏移量过大")?;
        let mut probe = request.clone();
        // Reserve one row for lookahead, including when the caller requested
        // the driver's maximum. The 2 MiB byte cap can yield shorter pages.
        let count = request.limit.min(MAX_PAGE_ROWS - 1);
        probe.limit = count + 1;
        // Capture the table version before reading its rows. If another client
        // replaces the table after this point, the driver will reject the save.
        let review = self.review_table(&request);
        let table = self.worker.browse(probe).map_err(error)?;
        let mut rows = table.result.rows;
        let more = table.result.next_offset.is_some() || rows.len() > usize::from(count);
        rows.truncate(usize::from(count));
        let next = if more {
            Some(offset.checked_add(rows.len()).ok_or("偏移量过大")?)
        } else {
            None
        };
        let mut grid = Grid {
            source: Source::Table(request),
            writable: vec![false; table.columns.len()],
            columns: table.columns,
            rows,
            offset,
            next,
            total: None,
            read_only: None,
            originals: None,
        };
        // A failed identity check must leave the browsed data readable.
        if let Err(reason) = review.and_then(|originals| originals.attach(&mut grid)) {
            grid.read_only = Some(reason);
        }
        Ok(grid)
    }

    fn page(&self, source: &Source, offset: usize) -> Outcome<Grid> {
        match source {
            Source::Remote { job, set } => {
                let summary = self
                    .worker
                    .validate_export(self.job(job)?, *set)
                    .map_err(error)?;
                self.result_grid(job, *set, summary, offset)
            }
            Source::Table(request) => {
                let mut request = request.clone();
                request.offset = offset as u64;
                self.browse(request)
            }
            _ => Err("不支持的远程数据页".into()),
        }
    }

    fn release(&self, _source: &Source) {
        // All statement tabs share the worker's single bounded capture. It is
        // dropped on the next query or close, never by closing a sibling tab.
    }

    fn commit(&self, grid: &Grid, changes: Vec<Edit>) -> Outcome<String> {
        self.commit_edits(grid, changes)
    }

    fn close(&self) {
        self.worker.close();
    }
}

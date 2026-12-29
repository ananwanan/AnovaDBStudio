pub use anovadbstudio_core::{BrowseRequest, DatabaseValue as Value, QueryColumn, SchemaSnapshot};
use std::sync::Arc;
pub type Outcome<T> = Result<T, String>;

pub trait Backend: Send + Sync {
    fn schema(&self) -> Outcome<SchemaSnapshot>;
    fn start(&self, sql: String, timeout_ms: u64, capture: bool, script: bool) -> Outcome<String>;
    fn poll(&self, id: &str) -> Outcome<Option<Report>>;
    fn cancel(&self, id: &str) -> Outcome<()>;
    fn browse(&self, request: BrowseRequest) -> Outcome<Grid>;
    fn page(&self, source: &Source, offset: usize) -> Outcome<Grid>;
    fn release(&self, source: &Source);
    fn commit(&self, grid: &Grid, changes: Vec<Edit>) -> Outcome<String>;
    fn close(&self);
}

#[derive(Clone)]
pub enum Source {
    Preview,
    Sqlite(anovadbstudio_driver_sqlite::browse::ResultInfo),
    Remote { job: String, set: usize },
    Table(BrowseRequest),
}

#[derive(Clone)]
pub struct Grid {
    pub source: Source,
    pub columns: Vec<QueryColumn>,
    pub rows: Vec<Vec<Value>>,
    pub offset: usize,
    pub next: Option<usize>,
    pub total: Option<usize>,
    pub writable: Vec<bool>,
    pub read_only: Option<String>,
    pub originals: Option<Arc<dyn std::any::Any + Send + Sync>>,
}

#[derive(Clone, Debug)]
pub enum Edit {
    Insert(Vec<(usize, Value)>),
    Update(usize, Vec<(usize, Value)>),
    Delete(usize),
}

pub struct Report {
    pub statements: usize,
    pub error_offset: Option<usize>,
    pub sets: Vec<(String, Grid)>,
    pub message: String,
    pub error: Option<String>,
    pub transaction_open: bool,
    pub elapsed_ms: u64,
}

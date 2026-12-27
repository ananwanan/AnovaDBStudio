//! Background tasks for the native SQLite toolbox. Only a reviewed, immutable
//! request can be committed. All database operations stay on their owning worker.

use std::{
    io::Read,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{Duration, SystemTime},
};

use anovadbstudio_driver_sqlite::{
    OpenMode, SqliteDatabase,
    ddl::CreateTable,
    schema_change::{SchemaChange, SchemaMigrationProgress},
    tools::{RecordOptions, Status, TaskOutput, TaskRegistry, ToolError, ToolRequest},
    worker::ConnectionWorker,
};
use serde_json::Value;

use crate::model::Outcome;

pub(super) enum Work {
    Create(CreateTable),
    Change(Value),
    Import(ToolRequest),
    Tool(ToolRequest),
    RestoreCopy { source: PathBuf, target: PathBuf },
    Confirm(Review, Option<PathBuf>),
}

enum Pending {
    Create(CreateTable, i64),
    Change(SchemaChange, i64),
    Import(ToolRequest, FileStamp),
    Maintenance(ToolRequest),
}

pub(super) struct Review {
    pub text: String,
    pub backup: bool,
    pub destructive: bool,
    pending: Pending,
}

pub(super) enum Report {
    Preview(Box<Review>),
    Finished { text: String, changed: bool },
}

#[derive(Default)]
pub(super) struct Progress {
    pub message: Mutex<String>,
    pub cancelled: AtomicBool,
    pub migration: Option<String>,
    pub cancellable: bool,
}

impl Progress {
    pub fn new(work: &Work) -> Self {
        static NEXT_MIGRATION: AtomicU64 = AtomicU64::new(1);
        let migration = matches!(
            work,
            Work::Confirm(
                Review {
                    pending: Pending::Change(..),
                    ..
                },
                _
            )
        )
        .then(|| {
            format!(
                "gpui-ddl-{}",
                NEXT_MIGRATION.fetch_add(1, Ordering::Relaxed)
            )
        });
        Self {
            migration,
            cancellable: !matches!(
                work,
                Work::Create(_)
                    | Work::Change(_)
                    | Work::Confirm(
                        Review {
                            pending: Pending::Create(..),
                            ..
                        },
                        _
                    )
            ),
            ..Self::default()
        }
    }

    fn update(&self, message: String) {
        if let Ok(mut text) = self.message.lock() {
            *text = message;
        }
    }
}

impl Work {
    /// Activity history may contain only fixed labels, never paths, SQL or database values.
    pub fn label(&self) -> &'static str {
        match self {
            Self::Create(_) | Self::Change(_) => "预览结构变更",
            Self::Import(_) => "预览导入",
            Self::RestoreCopy { .. } => "恢复到新文件",
            Self::Tool(ToolRequest::Backup(_)) => "SQLite 在线备份",
            Self::Tool(ToolRequest::ExportTable { .. }) => "导出表",
            Self::Tool(ToolRequest::ExportResult { .. }) => "导出结果",
            Self::Tool(ToolRequest::Dump { .. }) => "导出 SQL",
            Self::Tool(ToolRequest::Maintenance(op)) if op.writes() => "预览维护操作",
            Self::Tool(_) => "数据库检查",
            Self::Confirm(review, _) => match &review.pending {
                Pending::Create(..) => "新建表",
                Pending::Change(..) => "提交结构变更",
                Pending::Maintenance(_) => "数据库维护",
                Pending::Import(ToolRequest::ImportSql(_), _) => "导入 SQL",
                Pending::Import(..) => "导入记录",
            },
        }
    }

    /// Called on a background executor. Do not replay SQL to recover a stale
    /// result session. The driver reports an expired snapshot to the user.
    pub async fn run(
        self,
        worker: Arc<ConnectionWorker>,
        progress: Arc<Progress>,
    ) -> Outcome<Report> {
        match self {
            Self::Create(draft) => {
                let version = worker.schema().map_err(|e| e.to_string())?.schema_version;
                let plan = draft.plan()?;
                Ok(Report::Preview(Box::new(Review {
                    text: format!(
                        "新建表 {:?}  ·  单个事务  ·  架构版本 {version}\n\n{}",
                        plan.affected_object, plan.sql
                    ),
                    backup: false,
                    destructive: false,
                    pending: Pending::Create(draft, version),
                })))
            }
            Self::Change(value) => {
                let decode = || {
                    serde_json::from_value::<SchemaChange>(value.clone()).map_err(|e| e.to_string())
                };
                let plan = worker.plan_schema_change(decode()?)?;
                let replaces_existing = value.get("replace").and_then(Value::as_bool) == Some(true);
                let mut text = format!(
                    "单个事务  ·  架构版本 {}\n涉及对象 {:?}\n\n{}",
                    plan.schema_version,
                    plan.affected_objects,
                    plan.sql.join("\n"),
                );
                for warning in plan.warnings {
                    text.push_str(&format!("\n\n⚠ {warning}"));
                }
                if plan.requires_backup {
                    text.push_str(
                        "\n\n确认后请选择新的备份文件。重建前将创建一致性备份，失败时保留备份。",
                    );
                } else if plan.destructive || replaces_existing {
                    text.push_str("\n\n操作会删除数据或对象。请先在“备份与恢复”中备份，必要时可恢复至新文件。");
                }
                Ok(Report::Preview(Box::new(Review {
                    text,
                    backup: plan.requires_backup,
                    destructive: plan.destructive || plan.requires_backup || replaces_existing,
                    pending: Pending::Change(decode()?, plan.schema_version),
                })))
            }
            Self::Import(request) => {
                let path = import_path(&request)?;
                let stamp = FileStamp::read(path)?;
                let mut text = format!("文件 {path:?}  ·  {} 字节\n", stamp.size);
                if let ToolRequest::ImportRecords {
                    table,
                    columns,
                    conflict,
                    options,
                    ..
                } = &request
                {
                    let mapping = if columns.is_empty() {
                        if options.header {
                            "按表头匹配列".to_owned()
                        } else {
                            "按可写列顺序匹配".to_owned()
                        }
                    } else {
                        format!("映射 {columns:?}（空字段跳过）")
                    };
                    text.push_str(&format!(
                        "追加到 main.{table:?}  ·  {mapping}  ·  冲突策略 {conflict:?}\n\n"
                    ));
                    let sample = ToolRequest::ImportRecords {
                        table: table.clone(),
                        columns: columns.clone(),
                        conflict: *conflict,
                        options: RecordOptions {
                            delimiter: options.delimiter.clone(),
                            null_token: options.null_token.clone(),
                            ..*options
                        },
                        path: path.to_owned(),
                        preview: true,
                    };
                    let output = file_task(&worker, sample, &progress).await?;
                    text.push_str("输入预览（最多 20 行、64 列，每项最多 128 个字符）\n");
                    text.push_str(&report_rows(&output));
                } else {
                    const LIMIT: u64 = 16 * 1024;
                    let mut sql = Vec::new();
                    std::fs::File::open(path)
                        .map(|file| file.take(LIMIT))
                        .and_then(|mut reader| reader.read_to_end(&mut sql))
                        .map_err(|_| "无法读取 SQL 文件")?;
                    text.push_str(
                        "SQL 文件中的语句可能删除对象或数据。只导入已检查过的可信脚本。\n\n",
                    );
                    if stamp.size > LIMIT {
                        text.push_str("仅显示前 16 KiB，确认后将执行整个文件。\n\n");
                    }
                    text.push_str(&String::from_utf8_lossy(&sql));
                }
                text.push_str(
                    "\n\n确认后在单个事务中导入完整文件。请先备份，必要时可恢复至新文件。",
                );
                Ok(Report::Preview(Box::new(Review {
                    text,
                    backup: false,
                    destructive: true,
                    pending: Pending::Import(request, stamp),
                })))
            }
            Self::RestoreCopy { source, target } => {
                // Use SQLite Backup on a separate read-only connection. The
                // driver checks the result and publishes it with no-clobber.
                let copy = ConnectionWorker::new(
                    SqliteDatabase::open_existing(source, OpenMode::ReadOnly)
                        .map_err(|e| e.to_string())?,
                )?;
                file_task(&copy, ToolRequest::Backup(target.clone()), &progress).await?;
                Ok(Report::Finished {
                    text: format!("已验证并恢复到新文件 {target:?}，可直接打开该文件。"),
                    changed: false,
                })
            }
            Self::Tool(ToolRequest::Maintenance(op)) if op.writes() => {
                Ok(Report::Preview(Box::new(Review {
                    text: format!(
                        "即将在 main 上运行 {op:?}。此操作会写入数据库，可能需要独占锁和额外磁盘空间。VACUUM 还可能改变未声明 INTEGER PRIMARY KEY 的表的 rowid。请先做好备份。"
                    ),
                    backup: false,
                    destructive: true,
                    pending: Pending::Maintenance(ToolRequest::Maintenance(op)),
                })))
            }
            Self::Tool(request) => {
                let prefix = match &request {
                    ToolRequest::Maintenance(_) => None,
                    ToolRequest::Backup(path) => Some(format!("在线备份已验证并保存到 {path:?}")),
                    ToolRequest::Dump { path, .. }
                    | ToolRequest::ExportResult { path, .. }
                    | ToolRequest::ExportTable { path, .. } => Some(format!("已导出到 {path:?}")),
                    _ => return Err("此操作需要先预览并确认".into()),
                };
                let output = file_task(&worker, request, &progress).await?;
                Ok(Report::Finished {
                    text: match prefix {
                        Some(message) if output.rows == 0 => message,
                        Some(message) => format!("{message}\n{}", report_rows(&output)),
                        None => report_rows(&output),
                    },
                    changed: false,
                })
            }
            Self::Confirm(review, backup) => review.commit(&worker, backup, progress).await,
        }
    }
}

impl Review {
    async fn commit(
        self,
        worker: &ConnectionWorker,
        backup: Option<PathBuf>,
        progress: Arc<Progress>,
    ) -> Outcome<Report> {
        let text = match self.pending {
            Pending::Create(draft, version) => {
                let plan = worker.create_table(draft, version)?;
                format!("已创建表 {:?}", plan.affected_object)
            }
            Pending::Change(change, version) => {
                let id = progress.migration.clone().ok_or("缺少迁移任务标识")?;
                let plan =
                    worker.commit_schema_change(id, change, version, backup, move |stage| {
                        progress.update(match stage {
                            SchemaMigrationProgress::Backup { completed, total } => {
                                format!("正在备份  {completed} / {total} 页")
                            }
                            SchemaMigrationProgress::Applying { completed, total } => {
                                format!("正在执行  {completed} / {total} 步")
                            }
                            SchemaMigrationProgress::Verifying => "正在验证表结构和数据…".into(),
                        });
                    })?;
                format!("结构已提交，涉及对象 {:?}", plan.affected_objects)
            }
            Pending::Import(request, stamp) => {
                if FileStamp::read(import_path(&request)?)? != stamp {
                    return Err("源文件已变更，请重新预览".into());
                }
                let is_sql = matches!(&request, ToolRequest::ImportSql(_));
                let output = file_task(worker, request, &progress).await?;
                if is_sql {
                    format!("已提交 {} 条 SQL 语句", output.rows)
                } else {
                    report_rows(&output)
                }
            }
            Pending::Maintenance(request) => {
                file_task(worker, request, &progress).await?;
                "维护完成".into()
            }
        };
        Ok(Report::Finished {
            text,
            changed: true,
        })
    }
}

fn import_path(request: &ToolRequest) -> Outcome<&Path> {
    match request {
        ToolRequest::ImportSql(path)
        | ToolRequest::ImportRecords {
            path,
            preview: false,
            ..
        } => Ok(path),
        _ => Err("导入请求无效".into()),
    }
}

// Avoid applying an obviously stale preview without copying the entire source
// into memory. The driver still validates every record inside the transaction.
#[derive(PartialEq)]
struct FileStamp {
    size: u64,
    modified: SystemTime,
}

impl FileStamp {
    fn read(path: &Path) -> Outcome<Self> {
        let metadata = path.metadata().map_err(|_| "无法读取导入文件")?;
        if !metadata.is_file() {
            return Err("请选择常规文件".into());
        }
        Ok(Self {
            size: metadata.len(),
            modified: metadata.modified().map_err(|_| "无法读取文件修改时间")?,
        })
    }
}

fn task_error(error: ToolError) -> String {
    let mut message = error.message;
    if let Some(row) = error.row {
        message.push_str(&format!("，第 {row} 行"));
    }
    if let Some(offset) = error.byte_offset {
        message.push_str(&format!("，字节偏移 {offset}"));
    }
    message
}

async fn file_task(
    worker: &ConnectionWorker,
    request: ToolRequest,
    progress: &Progress,
) -> Outcome<TaskOutput> {
    if progress.cancelled.load(Ordering::Relaxed) {
        return Err("任务已取消".into());
    }
    let registry = TaskRegistry::default();
    let id = worker
        .start_tool(&registry, "native".into(), request, 3_600_000)
        .map_err(task_error)?;
    loop {
        if progress.cancelled.load(Ordering::Relaxed) {
            registry.cancel(&id).map_err(task_error)?;
        }
        let state = registry
            .list()
            .map_err(task_error)?
            .pop()
            .ok_or("找不到任务")?;
        match state.status {
            Status::Queued | Status::Running => {
                let total = state.total.map_or(String::new(), |n| format!(" / {n}"));
                progress.update(format!("{}{} {}", state.processed, total, state.unit));
                gpui::Timer::after(Duration::from_millis(75)).await;
            }
            Status::Completed => return state.output.ok_or_else(|| "任务结果不可用".into()),
            _ => return Err(state.error.map_or_else(|| "任务失败".into(), task_error)),
        }
    }
}

fn report_rows(output: &TaskOutput) -> String {
    let mut text = format!("处理 {} 行，跳过 {} 行", output.rows, output.skipped);
    if !output.columns.is_empty() {
        text.push_str("\n\n");
        for row in std::iter::once(&output.columns).chain(&output.details) {
            let cells: Vec<_> = row
                .iter()
                .map(|s| format!("{:?}", s.chars().take(2048).collect::<String>()))
                .collect();
            text.push_str(&cells.join("   ·   "));
            text.push('\n');
        }
    }
    text
}

//! Keep the driver's original cells and hidden rowids separate from the editable UI.

use std::collections::HashMap;
use std::sync::{
    Arc, Weak,
    atomic::{AtomicU64, Ordering},
};

use anovadbstudio_driver_sqlite::{
    browse::{BrowseCell, Page, ResultInfo},
    edit::{Change, ColumnValue, EditRequest, MAX_EDIT_BYTES, OriginalRow},
    worker::ConnectionWorker,
};

use super::{Edit, Grid, Outcome, Source, TIMEOUT_MS, Value};

pub(super) struct Originals {
    worker: Weak<ConnectionWorker>,
    table: Option<String>,
    session: String,
    offset: usize,
    page: Page,
}

impl Originals {
    pub(super) fn new(
        worker: &Arc<ConnectionWorker>,
        info: &ResultInfo,
        offset: usize,
        page: Page,
    ) -> Self {
        Self {
            worker: Arc::downgrade(worker),
            table: None,
            session: info.id.clone(),
            offset,
            page,
        }
    }

    fn get(grid: &Grid) -> Option<&Self> {
        let Source::Sqlite(info) = &grid.source else {
            return None;
        };
        grid.originals
            .as_ref()?
            .downcast_ref::<Self>()
            .filter(|original| {
                grid.read_only.is_none()
                    && original.session == info.id
                    && original.offset == grid.offset
            })
    }
}

pub(super) fn set_table_name(grid: &mut Grid, name: String) {
    if let Some(originals) = grid
        .originals
        .as_mut()
        .and_then(Arc::get_mut)
        .and_then(|o| o.downcast_mut::<Originals>())
    {
        originals.table = Some(name);
    }
}

pub fn prior_cells(grid: &Grid, row: usize) -> Option<Vec<Value>> {
    Some(
        Originals::get(grid)?
            .page
            .rows
            .get(row)?
            .iter()
            .map(super::cell_value)
            .collect(),
    )
}

fn identity(page: &Page, row: usize, keys: &[usize]) -> Outcome<Vec<u8>> {
    if let Some(ids) = &page.row_ids {
        return ids
            .get(row)
            .map(|v| v.as_bytes().to_vec())
            .ok_or_else(|| "缺少 rowid".into());
    }
    let cells = page.rows.get(row).ok_or("原始行不存在")?;
    if keys.is_empty() {
        return Err("无法核对主键".into());
    }
    let values = keys
        .iter()
        .map(|i| cells.get(*i))
        .collect::<Option<Vec<_>>>()
        .ok_or("主键列缺失")?;
    serde_json::to_vec(&values).map_err(|e| e.to_string())
}

/// Rebuild the page-local overlay by driver identity, never by OFFSET. Original
/// rows outside the visible page are retained only while referenced by the draft.
/// The caller installs the new grid and edits together only on success.
pub fn reanchor(old: &Grid, fresh: &mut Grid, mut changes: Vec<Edit>) -> Outcome<Vec<Edit>> {
    let (Source::Sqlite(from), Source::Sqlite(to)) = (&old.source, &fresh.source) else {
        return Err("需要同一张 SQLite 表".into());
    };
    let before = Originals::get(old).ok_or("缺少原始表页")?;
    let after = fresh
        .originals
        .as_mut()
        .and_then(Arc::get_mut)
        .and_then(|o| o.downcast_mut::<Originals>())
        .ok_or("新表页不可编辑")?;
    let (Some(original), Some(current)) = (&from.editing, &to.editing) else {
        return Err("无法验证行标识".into());
    };
    if after.session != to.id
        || !before.worker.ptr_eq(&after.worker)
        || (from.id != to.id && (before.table.is_none() || before.table != after.table))
        || from.columns != to.columns
        || original.schema_version != current.schema_version
        || original.identity_columns != current.identity_columns
        || original.row_id_alias != current.row_id_alias
        || original.writable != current.writable
        || after.page.row_ids.is_some() != before.page.row_ids.is_some()
    {
        return Err("连接、目标表或结构已变化，保留当前草稿".into());
    }
    after.table.clone_from(&before.table);
    if changes.is_empty() {
        return Ok(changes);
    }
    let keys = &original.identity_columns;
    let mut visible = HashMap::new();
    for i in 0..fresh.rows.len() {
        if visible.insert(identity(&after.page, i, keys)?, i).is_some() {
            return Err("目标页存在重复行标识".into());
        }
    }
    for edit in &mut changes {
        let (Edit::Update(row, _) | Edit::Delete(row)) = edit else {
            continue;
        };
        let id = identity(&before.page, *row, keys)?;
        let cells = before.page.rows.get(*row).ok_or("无法读取原值")?;
        if let Some(&index) = visible.get(&id) {
            if &after.page.rows[index] != cells {
                return Err("待修改行已在数据库中变化。保留原始页和草稿，请先核对冲突".into());
            }
            *row = index;
        } else {
            if let (Some(ids), Some(next)) = (&before.page.row_ids, &mut after.page.row_ids) {
                next.push(ids.get(*row).ok_or("原始 rowid 缺失")?.clone());
            }
            *row = after.page.rows.len();
            after.page.rows.push(cells.clone());
        }
    }
    validate_draft(fresh, &changes)?;
    Ok(changes)
}

pub fn hidden_rowid(grid: &Grid, row: usize) -> Option<&str> {
    Originals::get(grid)?
        .page
        .row_ids
        .as_ref()?
        .get(row)
        .map(String::as_str)
}

pub fn row_editable(grid: &Grid, row: usize) -> bool {
    Originals::get(grid)
        .and_then(|original| original.page.rows.get(row))
        .is_some_and(|cells| {
            !cells.iter().any(|value| {
                matches!(
                    value,
                    BrowseCell::TextPreview { .. }
                        | BrowseCell::TextBytesPreview { .. }
                        | BrowseCell::BlobPreview { .. }
                )
            })
        })
}

fn write_value(value: Value) -> Outcome<BrowseCell> {
    match value {
        Value::Null => Ok(BrowseCell::Null),
        Value::Text(value) if value.len() <= 16 * 1024 => Ok(BrowseCell::Text { value }),
        Value::Integer(value) if value.len() <= 20 => Ok(BrowseCell::Integer { value }),
        Value::Real(value) if value.len() <= 64 => Ok(BrowseCell::Real { value }),
        Value::Binary(value) if value.len() <= 32 * 1024 => Ok(BrowseCell::Blob { value }),
        _ => Err(
            "SQLite 只允许写入完整的 NULL、整数、实数、文本或 BLOB 值，单元格最多 16 KiB".into(),
        ),
    }
}

// Native edits bypass the WebView payload size check. Charge the serialized cell
// bytes and conservative overhead for each envelope, rowid and column number.
struct Budget(usize);

impl Budget {
    fn charge(&mut self, cells: &[BrowseCell]) -> Outcome<()> {
        let size = serde_json::to_vec(cells)
            .map_err(|error| error.to_string())?
            .len();
        self.0 = self
            .0
            .checked_sub(size)
            .ok_or("修改集超过 1 MiB，请分批提交")?;
        Ok(())
    }

    fn assignments(
        &mut self,
        grid: &Grid,
        values: Vec<(usize, Value)>,
    ) -> Outcome<Vec<ColumnValue>> {
        values
            .into_iter()
            .map(|(column, value)| {
                if grid.writable.get(column) != Some(&true) {
                    return Err("不能写入只读列".into());
                }
                self.0 = self.0.saturating_sub(48);
                let value = write_value(value)?;
                self.charge(std::slice::from_ref(&value))?;
                Ok(ColumnValue { column, value })
            })
            .collect()
    }
}

fn prepare(grid: &Grid, changes: Vec<Edit>) -> Outcome<EditRequest> {
    let Source::Sqlite(info) = &grid.source else {
        return Err("需要 SQLite 表会话".into());
    };
    let edit = info
        .editing
        .as_ref()
        .filter(|edit| edit.read_only_reason.is_none())
        .ok_or("该表为只读")?;
    let original = Originals::get(grid).ok_or("缺少对应表页的原始行数据")?;
    if !(1..=256).contains(&changes.len()) {
        return Err("请一次提交 1–256 行修改".into());
    }
    let mut budget = Budget(MAX_EDIT_BYTES - 128 * (changes.len() + 1));
    let target = |row: usize, budget: &mut Budget| -> Outcome<OriginalRow> {
        if !row_editable(grid, row) {
            return Err("行不存在或包含截断预览，无法安全修改".into());
        }
        let cells = &original.page.rows[row];
        budget.charge(cells)?;
        Ok(OriginalRow {
            row_id: original
                .page
                .row_ids
                .as_ref()
                .and_then(|ids| ids.get(row))
                .cloned(),
            cells: cells.clone(),
        })
    };
    let mut request = EditRequest {
        schema_version: edit.schema_version,
        changes: Vec::with_capacity(changes.len()),
    };
    for change in changes {
        request.changes.push(match change {
            Edit::Insert(values) => Change::Insert {
                values: budget.assignments(grid, values)?,
            },
            Edit::Update(row, values) => Change::Update {
                target: target(row, &mut budget)?,
                values: budget.assignments(grid, values)?,
            },
            Edit::Delete(row) => Change::Delete {
                target: target(row, &mut budget)?,
            },
        });
    }
    Ok(request)
}

pub fn validate_draft(grid: &Grid, changes: &[Edit]) -> Outcome<()> {
    prepare(grid, changes.to_vec()).map(|_| ())
}

pub(super) fn commit(
    worker: &ConnectionWorker,
    grid: &Grid,
    changes: Vec<Edit>,
) -> Outcome<String> {
    static SEQUENCE: AtomicU64 = AtomicU64::new(1);
    let Source::Sqlite(info) = &grid.source else {
        return Err("需要 SQLite 表会话".into());
    };
    let request = prepare(grid, changes)?;
    let operation = format!("gpui-edit-{}", SEQUENCE.fetch_add(1, Ordering::Relaxed));
    let counts = worker
        .commit_edit(&info.id, operation, request, TIMEOUT_MS)
        .map_err(|error| error.message)?;
    Ok(format!(
        "已提交 · 新增 {} 行 · 更新 {} 行 · 删除 {} 行",
        counts.inserted, counts.updated, counts.deleted
    ))
}

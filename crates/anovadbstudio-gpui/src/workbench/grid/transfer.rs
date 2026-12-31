//! Export only complete, loaded cells. No SQL replay or background range fetches.
use super::*;
use std::io::Write as _;

const MAX_BYTES: usize = 4 * 1024 * 1024;
const MAX_CELLS: usize = 10_000;

#[derive(Clone, Copy, PartialEq)]
enum Format {
    Clipboard,
    Csv,
    Tsv,
    Json,
}

fn quote(text: &str) -> String {
    format!("\"{}\"", text.replace('"', "\"\""))
}

fn delimited(v: &Value, clipboard: bool) -> Outcome<String> {
    Ok(match v {
        Value::Text(s) => quote(s),
        Value::EngineText(s) if !clipboard => quote(s),
        Value::Binary(s) => format!("X'{s}'"),
        Value::Null => "NULL".into(),
        Value::Opaque(_) => return Err("选区含原始字节，请导出 JSON 保留类型和原始内容".into()),
        Value::Integer(s) if clipboard => format!("int:{s}"),
        Value::UnsignedInteger(s) if clipboard => format!("uint:{s}"),
        Value::Decimal(s) if clipboard => format!("decimal:{s}"),
        Value::Real(s) if clipboard => format!("real:{s}"),
        Value::Boolean(b) if clipboard => format!("bool:{b}"),
        Value::EngineText(_) => return Err("数据库原生文本请单格复制或使用 JSON 导出".into()),
        _ => display(v).1,
    })
}

fn encode(grid: &Grid, edits: &[Edit], span: Selection, format: Format) -> Outcome<String> {
    let (rows, cols) = span.dimensions();
    if rows.saturating_mul(cols) > MAX_CELLS
        || *span.rows().end() >= grid.rows.len()
        || *span.cols().end() >= grid.columns.len()
    {
        return Err("只能导出当前页的完整选区，最多 10,000 格".into());
    }
    let overlay = Overlay::new(edits);
    let value = |r: usize, c: usize| -> Outcome<&Value> {
        let value = overlay
            .changed
            .get(&(r, c))
            .or_else(|| grid.rows.get(r)?.get(c))
            .ok_or("选区数据不完整")?;
        if matches!(grid.source, Source::Sqlite(_)) && matches!(value, Value::EngineText(_)) {
            return Err("选区包含截断值。请使用数据库导出工具或查询较小的片段".into());
        }
        Ok(value)
    };
    if format == Format::Clipboard && rows == 1 && cols == 1 {
        let v = value(span.active.0, span.active.1)?;
        let text = if v == &Value::Null {
            "NULL".into()
        } else {
            display(v).1
        };
        if text.contains('\0') || text.len() > MAX_BYTES {
            return Err("值包含 NUL 或超限，请使用 JSON 导出".into());
        }
        return Ok(text);
    }
    let json = format == Format::Json;
    let separator = match format {
        Format::Json | Format::Csv => ',',
        _ => '\t',
    };
    let mut output = String::new();
    if format != Format::Clipboard {
        if json {
            output.push_str("{\"columns\":[");
        }
        for (i, c) in span.cols().enumerate() {
            if i > 0 {
                output.push(separator);
            }
            if json {
                output
                    .push_str(&serde_json::to_string(&grid.columns[c]).map_err(|e| e.to_string())?);
            } else {
                output.push_str(&quote(&grid.columns[c].name));
            }
            if output.len() > MAX_BYTES {
                return Err("列信息超过 4 MiB".into());
            }
        }
        output.push_str(if json { "],\"rows\":[" } else { "\r\n" });
    }
    for (i, r) in span.rows().enumerate() {
        if i > 0 {
            output.push_str(if json { "," } else { "\r\n" });
        }
        if json {
            output.push('[');
        }
        for (j, c) in span.cols().enumerate() {
            if j > 0 {
                output.push(separator);
            }
            let v = value(r, c)?;
            let cell = if json {
                serde_json::to_string(v).map_err(|e| e.to_string())?
            } else {
                delimited(v, format == Format::Clipboard)?
            };
            output.push_str(&cell);
            if output.len() > MAX_BYTES {
                return Err("选区超过 4 MiB，请缩小范围".into());
            }
        }
        if json {
            output.push(']');
        }
    }
    if json {
        output.push_str("]}");
    }
    if output.len() > MAX_BYTES {
        return Err("选区超过 4 MiB".into());
    }
    if !json && output.contains('\0') {
        return Err("包含 NUL 的数据请导出 JSON".into());
    }
    Ok(output)
}

fn write_selection(path: &std::path::Path, extension: &str, text: &str) -> Outcome<()> {
    if !path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case(extension))
    {
        return Err(format!("请使用 .{extension} 文件扩展名"));
    }
    let mut tmp = tempfile::NamedTempFile::new_in(path.parent().ok_or("请选择目标目录")?)
        .map_err(|e| e.to_string())?;
    tmp.write_all(text.as_bytes())
        .and_then(|()| tmp.as_file().sync_all())
        .map_err(|e| e.to_string())?;
    tmp.persist_noclobber(path)
        .map_err(|_| "保存失败，请选择未使用的文件名")?;
    Ok(())
}

impl Workbench {
    pub(in crate::workbench) fn copy_cell(&mut self, cx: &mut Context<Self>) {
        let (Some(set), Some(span)) = (self.result(), self.range(cx)) else {
            return;
        };
        match encode(&set.grid, &self.edits, span, Format::Clipboard) {
            Ok(text) => {
                cx.write_to_clipboard(ClipboardItem::new_string(text));
                let (rows, cols) = span.dimensions();
                self.status = format!("已复制 {rows} 行 × {cols} 列");
                self.failure = false;
            }
            Err(error) => self.error(error),
        }
    }

    pub(in crate::workbench) fn export_selection(
        &mut self,
        win: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.busy.is_some() {
            return;
        }
        let Some(span) = self.range(cx) else {
            return;
        };
        let (rows, cols) = span.dimensions();
        self.form(format!("导出选区 · {rows} 行 × {cols} 列"),
            "导出当前页所选内容，包含已暂存的单元格修改和标记删除的行。CSV / TSV 含列名。用电子表格打开不受信任的数据时请按文本导入，避免执行公式。JSON 按列位置保留值类型。最多 10,000 格及 4 MiB。",
            vec![Field::Choice("格式",vec!["CSV","TSV","JSON"],0)],("另存为新文件",Form::SelectionExport),win,cx);
    }

    pub(in crate::workbench) fn save_selection(
        &mut self,
        kind: &str,
        win: &mut Window,
        cx: &mut Context<Self>,
    ) -> Outcome<()> {
        let (format, ext) = match kind {
            "CSV" => (Format::Csv, "csv"),
            "TSV" => (Format::Tsv, "tsv"),
            "JSON" => (Format::Json, "json"),
            _ => return Err("无效的导出格式".into()),
        };
        let span = self.range(cx).ok_or("选区已关闭")?;
        let set = self.result().ok_or("表页已关闭")?;
        let text = encode(&set.grid, &self.edits, span, format)?;
        self.pick_file(
            rfd::AsyncFileDialog::new()
                .set_title("另存选区")
                .add_filter(kind, &[ext])
                .set_file_name(format!("selection.{ext}")),
            true,
            move |this, path, win, cx| {
                this.task(
                    "导出选区",
                    move || write_selection(&path, ext, &text),
                    |_, _, _, _| {},
                    win,
                    cx,
                );
            },
            win,
            cx,
        );
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn sample() -> Grid {
        Grid {
            source: Source::Preview,
            columns: (0..3)
                .map(|_| QueryColumn {
                    name: "dup".into(),
                    type_name: String::new(),
                })
                .collect(),
            rows: vec![
                vec![
                    Value::Null,
                    Value::Text("NULL".into()),
                    Value::Binary("ff".into()),
                ],
                vec![
                    Value::Integer(i64::MAX.to_string()),
                    Value::Text("a\t\"b".into()),
                    Value::Text(String::new()),
                ],
            ],
            offset: 0,
            next: None,
            total: None,
            writable: vec![true; 3],
            read_only: None,
            originals: None,
        }
    }
    #[::core::prelude::v1::test]
    fn selection_roundtrips_duplicate_columns_null_int64_blob_and_pending_cells() {
        let g = sample();
        let span = Selection {
            anchor: (1, 2),
            active: (0, 0),
        };
        let json = encode(&g, &[], span, Format::Json).unwrap();
        let parsed: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed["columns"].as_array().unwrap().len(), 3);
        assert_eq!(
            serde_json::from_value::<Vec<Vec<Value>>>(parsed["rows"].clone()).unwrap(),
            g.rows
        );
        let clipboard = encode(&g, &[], span, Format::Clipboard).unwrap();
        assert_eq!(
            clipboard,
            "NULL\t\"NULL\"\tX'ff'\r\nint:9223372036854775807\t\"a\t\"\"b\"\t\"\""
        );
        let changes = [Edit::Update(0, vec![(1, Value::Text("a,b".into()))])];
        assert!(
            encode(&g, &changes, span, Format::Csv)
                .unwrap()
                .contains("NULL,\"a,b\",X'ff'")
        );
        assert_eq!(g.rows[0][1], Value::Text("NULL".into()));
    }
    #[::core::prelude::v1::test]
    fn bounded_export_rejects_truncated_or_missing_cells_and_never_replaces_files() {
        let mut g = sample();
        let span = Selection {
            anchor: (0, 0),
            active: (1, 1),
        };
        g.rows[1][1] = Value::Text("x".repeat(MAX_BYTES));
        assert!(encode(&g, &[], span, Format::Csv).is_err());
        g.rows[1].clear();
        assert!(encode(&g, &[], span, Format::Tsv).is_err());
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("result.csv");
        write_selection(&path, "csv", "original").unwrap();
        assert!(write_selection(&path, "csv", "new").is_err());
        assert_eq!(std::fs::read_to_string(path).unwrap(), "original");
    }
    #[::core::prelude::v1::test]
    fn marking_multiple_rows_is_atomic_and_reversible() {
        let g = sample();
        let span = Selection {
            anchor: (1, 1),
            active: (0, 0),
        };
        let marked = selection::mark_deleted(&g, &[Edit::Delete(0)], span).unwrap();
        assert_eq!(marked.len(), 2);
        assert!(
            selection::mark_deleted(&g, &marked, span)
                .unwrap()
                .is_empty()
        );
        assert!(
            selection::mark_deleted(&g, &[Edit::Update(0, vec![(1, Value::Null)])], span).is_err()
        );
    }
}

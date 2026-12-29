//! Explicit clipboard import. Unmarked TSV fields are text, including empty strings.
use super::*;
use std::{fmt::Write as _, iter::Peekable, str::Chars};

const HELP: &str = "不含表头。制表符分列，换行分行。普通值和带双引号的值保留为文本。用 int:123、real:1.5、NULL、X'00ff' 指定整数、实数、空值和二进制。新增时可用 DEFAULT 跳过该列。";

fn field(input: &mut Peekable<Chars<'_>>, remote: bool) -> Outcome<Option<Value>> {
    let quoted = input.next_if_eq(&'"').is_some();
    let mut text = String::new();
    if quoted {
        loop {
            match input.next() {
                Some('"') if input.next_if_eq(&'"').is_some() => text.push('"'),
                Some('"') => break,
                Some(c) => text.push(c),
                None => return Err("双引号没有闭合".into()),
            }
        }
    } else {
        while let Some(c) = input.next_if(|c| !matches!(c, '\t' | '\n' | '\r')) {
            text.push(c);
        }
    }
    let limit = if remote {
        anovadbstudio_core::MAX_CELL_BYTES
    } else {
        16 * 1024
    };
    if !quoted {
        if text == "DEFAULT" {
            return Ok(None);
        }
        if text == "NULL" {
            return Ok(Some(Value::Null));
        }
        if let Some(n) = text.strip_prefix("int:") {
            n.parse::<i64>().map_err(|_| "整数无效或超出 int64 范围")?;
            if n.len() > 20 {
                return Err("整数过长".into());
            }
            return Ok(Some(Value::Integer(n.to_owned())));
        }
        if let Some(n) = text.strip_prefix("real:") {
            if n.len() > 64 || !n.parse::<f64>().is_ok_and(f64::is_finite) {
                return Err("实数无效或超限".into());
            }
            return Ok(Some(Value::Real(n.to_owned())));
        }
        if let Some(n) = text.strip_prefix("uint:") {
            if !remote || n.len() > 20 || n.parse::<u64>().is_err() {
                return Err("无符号整数超限或目标不支持".into());
            }
            return Ok(Some(Value::UnsignedInteger(n.to_owned())));
        }
        if let Some(n) = text.strip_prefix("decimal:") {
            if !remote || n.is_empty() || n.len() > limit {
                return Err("Decimal 无效或目标不支持".into());
            }
            return Ok(Some(Value::Decimal(n.to_owned())));
        }
        if let Some(n) = text.strip_prefix("bool:") {
            if !remote {
                return Err("此目标不支持布尔类型".into());
            }
            return Ok(Some(Value::Boolean(
                n.parse().map_err(|_| "布尔值需要为 true 或 false")?,
            )));
        }
        if let Some(value) = text.strip_prefix("X'") {
            let hex = value.strip_suffix('\'').ok_or("二进制值缺少结束引号")?;
            if hex.len() > limit * 2
                || !hex.len().is_multiple_of(2)
                || !hex.bytes().all(|b| b.is_ascii_hexdigit())
            {
                return Err("BLOB 必须为完整且未超限的十六进制字节".into());
            }
            return Ok(Some(Value::Binary(hex.into())));
        }
    }
    if text.len() > limit {
        return Err(format!("文本超过 {limit} 字节"));
    }
    Ok(Some(Value::Text(text)))
}

fn parse(
    text: &str,
    writable: &[bool],
    start: usize,
    remote: bool,
    pending: usize,
) -> Outcome<Vec<Edit>> {
    if text.is_empty() || text.len() > 1024 * 1024 || text.contains('\0') {
        return Err("剪贴板需要非空且不含 NUL 的 TSV 文本，最多 1 MiB".into());
    }
    let max_rows = if remote { 64 } else { 256 };
    let mut input = text.chars().peekable();
    let mut width = None;
    let mut edits = Vec::new();
    let mut cells = 0;
    while input.peek().is_some() {
        let row = edits.len() + 1;
        if pending + row > max_rows {
            return Err(format!("含已有草稿，每批最多 {max_rows} 行"));
        }
        let mut values = Vec::new();
        let mut col = start;
        loop {
            cells += 1;
            if cells > 10_000 {
                return Err("一次最多粘贴 10,000 个单元格".into());
            }
            let writable = *writable
                .get(col)
                .ok_or_else(|| format!("第 {row} 行超出目标表列数"))?;
            if let Some(value) = field(&mut input, remote)
                .map_err(|e| format!("第 {row} 行，第 {} 列 · {e}", col - start + 1))?
            {
                if !writable {
                    return Err(format!("目标列 {} 只读，请用 DEFAULT 跳过", col + 1));
                }
                values.push((col, value));
            }
            col += 1;
            match input.next() {
                Some('\t') => continue,
                Some('\r') => {
                    input.next_if_eq(&'\n');
                }
                Some('\n') | None => {}
                _ => return Err(format!("第 {row} 行引号后有额外字符")),
            }
            break;
        }
        if width.replace(col).is_some_and(|w| w != col) {
            return Err(format!("第 {row} 行的列数与首行不符"));
        }
        if values.is_empty() {
            return Err(format!("第 {row} 行缺少待写入字段"));
        }
        edits.push(Edit::Insert(values));
    }
    Ok(edits)
}

impl Workbench {
    pub(super) fn paste_selection(&mut self, win: &mut Window, cx: &mut Context<Self>) {
        if self.busy.is_some() || self.dialog.is_some() {
            return;
        }
        let (Some(set), Some(((r, c), (rows, cols)))) = (self.result(), self.selection_box(cx))
        else {
            return;
        };
        let grid = set.grid.clone();
        if grid.read_only.is_some() || grid.originals.is_none() {
            self.error("表页只读");
            return;
        }
        let text = cx
            .read_from_clipboard()
            .and_then(|item| item.text())
            .unwrap_or_default();
        let Some(targets) = grid.writable.get(..c + cols) else {
            self.error("选区已失效");
            return;
        };
        let edits = match parse(
            &text,
            targets,
            c,
            matches!(grid.source, Source::Table(_)),
            0,
        ) {
            Ok(edits)
                if edits.len() == rows
                    && edits
                        .iter()
                        .all(|e| matches!(e,Edit::Insert(fields) if fields.len()==cols)) =>
            {
                edits
            }
            Ok(_) => {
                self.error(format!(
                    "请选择与粘贴内容相同的区域，当前为 {rows} 行 × {cols} 列，更新不接受 DEFAULT"
                ));
                return;
            }
            Err(e) => {
                self.info("无法更新选区", format!("{e}\n\n{HELP}"), win, cx);
                return;
            }
        };
        let mut draft = self.edits.clone();
        let mut review = format!(
            "表 {:?} · 更新选区 {rows} 行 × {cols} 列，会替换同一格的已有草稿。仅暂存，稍后请审阅提交。\n{HELP}\n",
            set.name
        );
        for (i, edit) in edits.into_iter().enumerate() {
            let row = r + i;
            if !grid::can_edit(&grid, row) {
                self.error("选区含截断预览或只读行，未更改草稿");
                return;
            }
            let Edit::Insert(fields) = edit else { return };
            let _ = write!(review, "\n第 {} 行", grid.offset + row + 1);
            for (col, value) in fields {
                let before = grid::pending(&self.edits, row, col).unwrap_or(&grid.rows[row][col]);
                let _ = write!(
                    review,
                    "\n  {:?}   {before:?} → {value:?}",
                    grid.columns[col].name
                );
                if review.len() > 4 * 1024 * 1024 {
                    self.error("预览超过 4 MiB，请分批粘贴");
                    return;
                }
                if let Err(error) =
                    grid::stage_update(&mut draft, row, col, value, &grid.rows[row][col])
                {
                    self.error(error);
                    return;
                }
            }
        }
        self.confirm(
            "审阅选区修改",
            review,
            "替换选区草稿",
            move |this, win, cx| {
                if this
                    .result()
                    .is_none_or(|set| !Arc::ptr_eq(&set.grid, &grid))
                {
                    this.error("目标表页已切换，请重新粘贴");
                    return;
                }
                if let Err(error) = this.set_edits(draft, cx) {
                    this.error(error);
                }
                this.focus_grid(win, cx);
            },
            win,
            cx,
        );
    }

    pub(super) fn paste_rows(&mut self, win: &mut Window, cx: &mut Context<Self>) {
        if self.busy.is_some() || self.dialog.is_some() {
            return;
        }
        let Some(set) = self.result() else { return };
        let grid = set.grid.clone();
        if grid.read_only.is_some() || grid.originals.is_none() {
            self.error("只能向可编辑的表粘贴新行");
            return;
        }
        let text = cx
            .read_from_clipboard()
            .and_then(|item| item.text())
            .unwrap_or_default();
        let start = self.selection_box(cx).map_or(0, |((_, c), _)| c);
        let edits = match parse(
            &text,
            &grid.writable,
            start,
            matches!(grid.source, Source::Table(_)),
            self.edits.len(),
        ) {
            Ok(edits) => edits,
            Err(e) => {
                self.info("无法粘贴", format!("{e}\n\n{HELP}"), win, cx);
                return;
            }
        };
        let mut review = format!(
            "表 {:?} · 将暂存新增 {} 行，不会提交。\n{HELP}\n",
            set.name,
            edits.len()
        );
        for (row, edit) in edits.iter().enumerate() {
            if let Edit::Insert(fields) = edit {
                let _ = write!(review, "\n第 {} 行", row + 1);
                for (col, value) in fields {
                    let _ = write!(review, "\n  {:?} = {value:?}", grid.columns[*col].name);
                    if review.len() > 4 * 1024 * 1024 {
                        self.error("预览超过 4 MiB，请分批粘贴");
                        return;
                    }
                }
            }
        }
        self.confirm(
            "审阅粘贴内容",
            review,
            "暂存新增行",
            move |this, win, cx| {
                if this
                    .result()
                    .is_none_or(|set| !Arc::ptr_eq(&set.grid, &grid))
                {
                    this.error("目标表页已切换，请重新粘贴");
                    return;
                }
                let mut draft = this.edits.clone();
                draft.extend(edits);
                if let Err(error) = this.set_edits(draft, cx) {
                    this.error(error);
                }
                this.focus_grid(win, cx);
            },
            win,
            cx,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn preserves_text_and_types_with_crlf_multiline_and_trailing_empty_fields() {
        let values=parse("int:9223372036854775807\tNULL\tX'00ff'\t001\r\n\"NULL\"\t\"a\tb\nc\"\"d\"\tDEFAULT\t\r\n",&[true;5],1,false,0).unwrap();
        let [Edit::Insert(a), Edit::Insert(b)] = values.as_slice() else {
            panic!("expected two insert drafts")
        };
        assert_eq!(
            a,
            &vec![
                (1, Value::Integer(i64::MAX.to_string())),
                (2, Value::Null),
                (3, Value::Binary("00ff".into())),
                (4, Value::Text("001".into()))
            ]
        );
        assert_eq!(
            b,
            &vec![
                (1, Value::Text("NULL".into())),
                (2, Value::Text("a\tb\nc\"d".into())),
                (4, Value::Text(String::new()))
            ]
        );
    }

    #[::core::prelude::v1::test]
    fn rejects_invalid_or_oversize_batches_before_staging() {
        for s in [
            "int:9223372036854775808",
            "X'0'",
            "X'zz'",
            "a\tb\nc",
            "\"a\"b",
            "\"a",
            "x\ty\tz",
            "DEFAULT",
        ] {
            assert!(parse(s, &[true, true], 0, false, 0).is_err());
        }
        assert!(parse("a\tb", &[true, false], 0, false, 0).is_err());
        assert!(parse("a\nb", &[true], 0, true, 63).is_err());
        assert!(parse(&"x".repeat(16 * 1024 + 1), &[true], 0, false, 0).is_err());
    }
}

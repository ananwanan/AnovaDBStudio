use super::*;
use std::fmt::Write as _;

fn describe(value: Option<&Value>) -> String {
    let Some(v) = value else {
        return "〈缺少〉".into();
    };
    let kind = match v {
        Value::Null => "NULL",
        Value::Boolean(_) => "BOOL",
        Value::Integer(_) => "INT",
        Value::UnsignedInteger(_) => "UINT",
        Value::Decimal(_) => "DECIMAL",
        Value::Real(_) => "REAL",
        Value::Text(_) => "TEXT",
        Value::Binary(_) => "BLOB",
        Value::EngineText(_) => "ENGINE",
        Value::Opaque(_) => "OPAQUE",
    };
    format!("{kind} {:?}", grid::preview(v))
}

fn compare(left: &Grid, right: &Grid) -> String {
    let mut details = String::new();
    let mut changes = 0;
    let mut headers = 0;
    for c in 0..left.columns.len().max(right.columns.len()) {
        let pair = |q: &QueryColumn| (q.name.clone(), q.type_name.clone());
        let a = left.columns.get(c).map(pair);
        let b = right.columns.get(c).map(pair);
        if a != b {
            headers += 1;
            if headers <= 20 {
                let _ = writeln!(details, "列 {} · {:?} → {:?}", c + 1, a, b);
            }
        }
    }
    for i in 0..left.rows.len().max(right.rows.len()) {
        let a = left.rows.get(i).map_or(&[][..], Vec::as_slice);
        let b = right.rows.get(i).map_or(&[][..], Vec::as_slice);
        for j in 0..a.len().max(b.len()) {
            let (a, b) = (a.get(j), b.get(j));
            if a == b {
                continue;
            }
            changes += 1;
            if changes <= 50 {
                let _ = writeln!(
                    details,
                    "行 {} · 列 {}   {} → {}",
                    i + 1,
                    j + 1,
                    describe(a),
                    describe(b)
                );
            }
        }
    }
    format!(
        "仅比较已读取的两页，按页内行列位置及类型匹配。\n基准偏移 {} · {} 行 × {} 列\n当前偏移 {} · {} 行 × {} 列\n{} 列元数据变化 · {} 个单元格变化（最多列出 20 列、50 个单元格，长值仅显示开头）\n\n{}",
        left.offset,
        left.rows.len(),
        left.columns.len(),
        right.offset,
        right.rows.len(),
        right.columns.len(),
        headers,
        changes,
        details
    )
}

impl Workbench {
    pub(super) fn pin_result(&mut self, _: &mut Window, _: &mut Context<Self>) {
        if !self.ready() {
            return;
        }
        let Some(set) = self.result() else {
            return;
        };
        self.reference = Some((set.name.clone(), set.grid.clone()));
        self.status = "已固定当前页。切换结果、连接或执行其他查询后可比较。".into();
    }
    pub(super) fn compare_result(&mut self, win: &mut Window, cx: &mut Context<Self>) {
        if !self.ready() {
            return;
        }
        let (Some((name, left)), Some(set)) = (&self.reference, self.result()) else {
            return;
        };
        let title = format!("比较结果 · {name} → {}", set.name);
        let (left, right) = (left.clone(), set.grid.clone());
        self.task(
            "比较结果页",
            move || Ok(compare(&left, &right)),
            move |this, details, w, c| this.info(&title, details, w, c),
            win,
            cx,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn result(row: Vec<Value>) -> Grid {
        Grid {
            source: Source::Preview,
            columns: (0..row.len())
                .map(|_| QueryColumn {
                    name: "x".into(),
                    type_name: String::new(),
                })
                .collect(),
            rows: vec![row],
            offset: 0,
            next: None,
            total: None,
            writable: vec![],
            read_only: None,
            originals: None,
        }
    }
    #[::core::prelude::v1::test]
    fn compares_duplicate_columns_and_preserves_storage_types() {
        let left = result(vec![
            Value::Null,
            Value::Integer("9223372036854775807".into()),
            Value::Binary("".into()),
        ]);
        let right = result(vec![
            Value::Text("NULL".into()),
            Value::Text("9223372036854775807".into()),
            Value::Null,
        ]);
        let changes = compare(&left, &right);
        assert!(changes.contains("3 个单元格"));
        assert!(changes.contains("列 2   INT"));
        assert!(compare(&left, &left).contains("0 个单元格"));
    }
    #[::core::prelude::v1::test]
    fn displays_at_most_fifty_cell_differences() {
        let text = compare(
            &result(vec![Value::Null; 123]),
            &result(vec![Value::Boolean(false); 123]),
        );
        assert_eq!(text.matches("行 1 · 列").count(), 50);
        assert!(text.contains("123 个单元格"));
    }
}

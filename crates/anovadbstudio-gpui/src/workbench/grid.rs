mod selection;
mod transfer;

use super::*;
use gpui_component::{
    StyledExt,
    menu::PopupMenu,
    table::{Column, TableDelegate, TableEvent},
};
use selection::Selection;
use std::collections::{HashMap, HashSet};

type Cell = (usize, usize);

pub(super) struct DataTable {
    grid: Arc<Grid>,
    columns: Vec<Column>,
    owner: WeakEntity<Workbench>,
    pub(super) focus: FocusHandle,
    overlay: Overlay,
    selected: Option<Selection>,
    menu_target: Option<(usize, Option<usize>)>,
}

#[derive(Default)]
struct Overlay {
    changed: HashMap<Cell, Value>,
    deleted: HashSet<usize>,
}

impl Overlay {
    fn new(edits: &[Edit]) -> Self {
        let mut overlay = Self::default();
        for edit in edits {
            match edit {
                Edit::Update(r, values) => overlay
                    .changed
                    .extend(values.iter().map(|(c, v)| ((*r, *c), v.clone()))),
                Edit::Delete(r) => {
                    overlay.deleted.insert(*r);
                }
                Edit::Insert(_) => {}
            }
        }
        overlay
    }
}

// Render only a bounded prefix even when the driver retained a much larger value.
pub(super) fn preview(value: &Value) -> String {
    match value {
        Value::Null => "NULL".into(),
        Value::Text(s) if s.is_empty() => "''".into(),
        Value::Binary(s) | Value::Opaque(s) => {
            let kind = if matches!(value, Value::Binary(_)) {
                "BLOB"
            } else {
                "原始字节"
            };
            let prefix = s.chars().take(64).collect::<String>();
            let suffix = if s.len() > prefix.len() { "…" } else { "" };
            format!("{kind} · {} B   0x{prefix}{suffix}", s.len() / 2)
        }
        Value::Boolean(b) => b.to_string(),
        Value::Text(s)
        | Value::EngineText(s)
        | Value::Real(s)
        | Value::Decimal(s)
        | Value::UnsignedInteger(s)
        | Value::Integer(s) => {
            let mut prefix = s.chars().take(280).collect::<String>();
            if prefix.len() < s.len() {
                prefix.push('…');
            }
            prefix.replace(['\n', '\r'], " ↵ ")
        }
    }
}

fn display(v: &Value) -> (&'static str, String) {
    match v {
        Value::Null => ("NULL", String::new()),
        Value::Text(s) => ("文本", s.clone()),
        Value::Real(s) => ("实数", s.clone()),
        Value::Integer(s) => ("整数", s.clone()),
        Value::UnsignedInteger(s) => ("无符号", s.clone()),
        Value::Decimal(s) => ("Decimal", s.clone()),
        Value::Binary(s) => ("BLOB", s.clone()),
        Value::Boolean(b) => ("布尔", b.to_string()),
        Value::EngineText(s) => ("原生", s.clone()),
        Value::Opaque(s) => ("原始字节", s.clone()),
    }
}

fn review_value(value: &Value) -> String {
    let (kind, text) = display(value);
    match value {
        Value::Null => "NULL".into(),
        Value::Binary(_) => format!("BLOB · {} B · 0x{text}", text.len() / 2),
        _ => format!("{kind} {text:?}"),
    }
}

fn typed(kind: &str, value: &str) -> Outcome<Value> {
    let v = value.to_owned();
    Ok(match kind {
        "NULL" => Value::Null,
        "文本" => Value::Text(v),
        "原生" => Value::EngineText(v),
        "整数" if v.parse::<i64>().is_ok() => Value::Integer(v),
        "无符号" if v.parse::<u64>().is_ok() => Value::UnsignedInteger(v),
        "实数" if v.parse::<f64>().is_ok_and(f64::is_finite) => Value::Real(v),
        "Decimal" if !v.is_empty() => Value::Decimal(v),
        "布尔" => Value::Boolean(v.parse().map_err(|_| "请输入 true 或 false")?),
        "BLOB" if v.len().is_multiple_of(2) && v.bytes().all(|b| b.is_ascii_hexdigit()) => {
            Value::Binary(v)
        }
        _ => return Err(format!("无效的{kind}值，请核对格式和范围")),
    })
}

pub(super) fn pending(edits: &[Edit], r: usize, c: usize) -> Option<&Value> {
    edits.iter().find_map(|edit| match edit {
        Edit::Update(row, values) if *row == r => {
            values.iter().find(|(col, _)| *col == c).map(|(_, v)| v)
        }
        _ => None,
    })
}

pub(super) fn can_edit(grid: &Grid, row: usize) -> bool {
    grid.read_only.is_none()
        && grid.rows.get(row).is_some()
        && (!matches!(grid.source, Source::Sqlite(_)) || crate::sqlite::row_editable(grid, row))
}

impl TableDelegate for DataTable {
    fn columns_count(&self, _: &App) -> usize {
        self.columns.len()
    }
    fn rows_count(&self, _: &App) -> usize {
        self.grid.rows.len()
    }
    fn column(&self, col: usize, _: &App) -> &Column {
        &self.columns[col]
    }
    fn context_menu(
        &mut self,
        row: usize,
        menu: PopupMenu,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> PopupMenu {
        // The component remembers its last right-clicked row, even if the next
        // click misses the data. Only accept a fresh hit on a cell or row number.
        let Some((_, column)) = self.menu_target.take().filter(|(r, _)| *r == row) else {
            return menu;
        };
        let (Some(span), Some(owner)) = (self.selected, self.owner.upgrade()) else {
            return menu;
        };
        let Some(output) = owner.read(cx).active().map(|ws| &ws.output) else {
            return menu;
        };
        let table = cx.entity_id();
        type Command = fn(&mut Workbench, &mut Window, &mut Context<Workbench>);
        let item = |label, cell: Option<Cell>, run: Command| {
            ui::menu_item(&self.owner, label, move |this, win, cx| {
                if this.table.as_ref().is_none_or(|t| t.entity_id() != table)
                    || this.range(cx) != Some(span)
                {
                    return;
                }
                if let Some(cell) = cell {
                    this.select_cell(cell, false, win, cx);
                }
                run(this, win, cx);
            })
        };
        let mut menu = menu
            .action_context(self.focus.clone())
            .scrollable(true)
            .item(item("复制选区", None, |this, _, cx| this.copy_cell(cx)))
            .item(item("导出选区…", None, Workbench::export_selection));
        if let Some(col) = column {
            let cell = Some((row, col));
            let editable = can_edit(&self.grid, row)
                && self.grid.writable.get(col) == Some(&true)
                && !self.overlay.deleted.contains(&row)
                && !matches!(self.grid.rows[row][col], Value::Opaque(_));
            let label = if editable {
                "编辑单元格…"
            } else {
                "查看单元格…"
            };
            menu = menu.item(item(label, cell, Workbench::edit_cell));
            if let Some(request) = &output.table {
                menu = menu
                    .separator()
                    .item(item("按此值筛选…", cell, Workbench::filter));
                if request.filter.is_some() || output.sqlite_filter.is_some() {
                    menu = menu.item(item("清除筛选", None, Workbench::clear_filter));
                }
            }
        }
        if self.grid.read_only.is_none() {
            menu = menu
                .separator()
                .item(item("新增行…", None, Workbench::insert_row))
                .item(item("粘贴到选区…", None, Workbench::paste_selection))
                .item(item(
                    "切换选中行的删除标记",
                    None,
                    |this, _, cx| this.delete_row(cx),
                ));
            if !owner.read(cx).edits.is_empty() {
                menu = menu.item(item("审阅修改…", None, Workbench::review));
            }
        }
        menu
    }
    fn render_th(
        &mut self,
        col: usize,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        let owner = self.owner.clone();
        div()
            .id(("head", col))
            .size_full()
            .paddings(gpui_component::Size::Small.table_cell_padding())
            .pr_0()
            .overflow_hidden()
            .text_ellipsis()
            .text_color(cx.theme().muted_foreground)
            .font_weight(FontWeight::SEMIBOLD)
            .child(self.columns[col].name.clone())
            .when(col > 0, |d| {
                d.cursor_pointer().on_click(move |_, win, cx| {
                    let _ = owner.update(cx, |this, cx| this.sort_by(col - 1, win, cx));
                })
            })
    }
    fn render_td(
        &mut self,
        r: usize,
        col: usize,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        let owner = self.owner.clone();
        let menu_owner = self.owner.clone();
        let table_id = cx.entity_id();
        let right_click = move |_: &MouseDownEvent, win: &mut Window, cx: &mut App| {
            let _ = menu_owner.update(cx, |this, cx| {
                if !this.can_interact() {
                    return;
                }
                let Some(table) = this.table.as_ref().filter(|t| t.entity_id() == table_id) else {
                    return;
                };
                let column = col.checked_sub(1);
                let delegate = table.read(cx).delegate();
                let Some(span) =
                    Selection::for_menu(delegate.selected, r, column, delegate.grid.columns.len())
                else {
                    return;
                };
                table.update(cx, |t, _| t.delegate_mut().menu_target = Some((r, column)));
                this.select_range(span, false, win, cx);
            });
        };
        if col == 0 {
            return div()
                .id(("row-number", r))
                .size_full()
                .paddings(gpui_component::Size::Small.table_cell_padding())
                .on_mouse_down(MouseButton::Right, right_click)
                .cursor_pointer()
                .when(self.selected.is_some_and(|s| s.rows().contains(&r)), |d| {
                    d.bg(cx.theme().info.opacity(0.18))
                })
                .text_color(cx.theme().muted_foreground)
                .child(format!(
                    "{}{}",
                    if self.overlay.deleted.contains(&r) {
                        "− "
                    } else {
                        ""
                    },
                    r + self.grid.offset + 1
                ))
                .on_click(move |e, win, cx| {
                    cx.stop_propagation();
                    let _ = owner.update(cx, |this, cx| {
                        this.select_row(r, e.modifiers().shift, win, cx)
                    });
                })
                .into_any_element();
        }
        let c = col - 1;
        let changed = self.overlay.changed.get(&(r, c));
        let deleted = self.overlay.deleted.contains(&r);
        let v = changed.unwrap_or(&self.grid.rows[r][c]);
        let color = if deleted {
            cx.theme().danger
        } else if changed.is_some() {
            cx.theme().warning
        } else if matches!(v, Value::Null | Value::Opaque(_) | Value::Binary(_)) {
            cx.theme().muted_foreground
        } else if matches!(
            v,
            Value::Integer(_) | Value::UnsignedInteger(_) | Value::Real(_) | Value::Decimal(_)
        ) {
            cx.theme().info
        } else {
            cx.theme().foreground
        };
        div()
            .id(("cell", r * 4096 + c))
            .size_full()
            .paddings(gpui_component::Size::Small.table_cell_padding())
            .on_mouse_down(MouseButton::Right, right_click)
            .overflow_hidden()
            .text_ellipsis()
            .whitespace_nowrap()
            .text_color(color)
            .when(self.selected.is_some_and(|s| s.contains((r, c))), |d| {
                d.bg(cx.theme().info.opacity(0.16))
            })
            .when(self.selected.is_some_and(|s| s.active == (r, c)), |d| {
                d.border_1().border_color(cx.theme().info)
            })
            .child(preview(v))
            .on_click(move |ev, win, cx| {
                cx.stop_propagation();
                let _ = owner.update(cx, |this, cx| {
                    this.select_cell((r, c), ev.modifiers().shift, win, cx);
                    if ev.click_count() >= 2 {
                        this.edit_cell(win, cx);
                    }
                });
            })
            .into_any_element()
    }
}

impl Workbench {
    pub(super) fn selection_box(&self, cx: &App) -> Option<(Cell, Cell)> {
        let s = self.range(cx)?;
        Some(((*s.rows().start(), *s.cols().start()), s.dimensions()))
    }

    pub(super) fn sync_table(&mut self, win: &mut Window, cx: &mut Context<Self>) {
        self.selection = None;
        let old = self.table.take();
        let Some(set) = self.result() else { return };
        let grid = set.grid.clone();
        let Some(ws) = self.active() else { return };
        let old = old
            .as_ref()
            .map(|table| table.read(cx).delegate())
            .filter(|old| {
                old.grid
                    .columns
                    .iter()
                    .map(|c| &c.name)
                    .eq(grid.columns.iter().map(|c| &c.name))
            });
        let sort = ws.output.table.as_ref().and_then(|t| t.sort.as_ref());
        // Apply padding inside the clickable elements so their full area is a hit target.
        let mut columns = vec![
            Column::new("#", "#")
                .p_0()
                .width(px(66.))
                .fixed_left()
                .resizable(false),
        ];
        for (ix, column) in grid.columns.iter().enumerate() {
            let suffix = match sort.filter(|s| s.column == column.name) {
                Some(s) if s.descending => " ↓",
                Some(_) => " ↑",
                None => "",
            };
            let name = format!("{}{suffix}", column.name);
            let width = old
                .map(|table| table.columns[ix + 1].width)
                .unwrap_or_else(|| {
                    px((name.chars().take(30).count() as f32 * 10. + 36.).clamp(142., 320.))
                });
            columns.push(Column::new(ix.to_string(), name).p_0().width(width));
        }
        let delegate = DataTable {
            grid,
            columns,
            owner: cx.weak_entity(),
            focus: cx.focus_handle(),
            overlay: Overlay::new(&self.edits),
            selected: None,
            menu_target: None,
        };
        let table = cx.new(|cx| {
            TableState::new(delegate, win, cx)
                .col_movable(false)
                .row_selectable(false)
                .col_selectable(false)
                .loop_selection(false)
        });
        cx.subscribe(&table, |_, table, ev: &TableEvent, cx| {
            if let TableEvent::ColumnWidthsChanged(widths) = ev {
                table.update(cx, |table, _| {
                    for (column, &width) in table.delegate_mut().columns.iter_mut().zip(widths) {
                        column.width = width;
                    }
                });
            }
        })
        .detach();
        self.table = Some(table);
    }

    fn table_ready(&mut self) -> bool {
        if self.busy.is_some()
            || self.dialog.is_some()
            || self.toolbox.is_some()
            || self.analysis.is_some()
        {
            return false;
        }
        if self.edits.is_empty() {
            return true;
        }
        if self.result().is_some_and(|set| {
            matches!(set.grid.source, Source::Sqlite(_)) && set.grid.read_only.is_none()
        }) {
            return true;
        }
        self.error("当前远程表有未提交的修改，请先审阅提交或撤销");
        false
    }

    pub(super) fn page(&mut self, next: bool, win: &mut Window, cx: &mut Context<Self>) {
        if !self.table_ready() {
            return;
        }
        let Some(set) = self.result() else { return };
        let Some(offset) = (if next {
            set.grid.next
        } else {
            set.previous.last().copied()
        }) else {
            return;
        };
        let previous = set.grid.clone();
        let drafts = self.edits.clone();
        let db = self.sessions[self.current].db.clone();
        self.task(
            "读取结果页",
            move || {
                let mut grid = db.backend().page(&previous.source, offset)?;
                let edits = if matches!(previous.source, Source::Sqlite(_))
                    && previous.read_only.is_none()
                {
                    crate::sqlite::reanchor(&previous, &mut grid, drafts)?
                } else {
                    drafts
                };
                Ok((grid, edits))
            },
            move |this, (grid, edits), win, cx| {
                this.edits = edits;
                let out = &mut this.sessions[this.current].output;
                let set = &mut out.sets[out.index];
                if next {
                    set.previous.push(set.grid.offset)
                } else {
                    set.previous.pop();
                }
                set.grid = Arc::new(grid);
                this.sync_table(win, cx);
                this.focus_grid(win, cx);
            },
            win,
            cx,
        );
    }

    pub(super) fn browse(
        &mut self,
        request: BrowseRequest,
        win: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.browse_filtered(request, None, win, cx);
    }

    fn browse_filtered(
        &mut self,
        request: BrowseRequest,
        sqlite_filter: Option<anovadbstudio_driver_sqlite::browse::Filter>,
        win: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.table_ready() {
            return;
        }
        let Some(ws) = self.active() else { return };
        let prior =
            if !self.edits.is_empty() {
                if !ws.output.table.as_ref().is_some_and(|old| {
                    old.namespace == request.namespace && old.table == request.table
                }) {
                    self.error("请先处理当前表的草稿");
                    return;
                }
                let Some(set) = self.result() else { return };
                Some((set.grid.clone(), self.edits.clone()))
            } else {
                None
            };
        let db = ws.db.clone();
        let req = request.clone();
        let typed = sqlite_filter.clone();
        self.task(
            "浏览表",
            move || {
                let mut grid = match &db {
                    Database::Local(sqlite) => sqlite.browse_filtered(req, typed),
                    Database::Server(remote) => remote.browse(req),
                }?;
                let edits = if let Some((old, edits)) = prior {
                    crate::sqlite::reanchor(&old, &mut grid, edits)
                        .inspect_err(|_| db.backend().release(&grid.source))?
                } else {
                    vec![]
                };
                Ok((grid, edits))
            },
            move |this, (grid, edits), win, cx| {
                this.edits = edits;
                let ws = &mut this.sessions[this.current];
                ws.reset_results();
                let label = format!("{}.{}", request.namespace, request.table);
                ws.output = Output {
                    table: Some(request),
                    sqlite_filter,
                    sets: vec![ResultSet::new(label, grid)],
                    ..Default::default()
                };
                if this.prefs.reveal(dock::Pane::Results) {
                    this.focus.focus(win);
                }
                this.sync_table(win, cx);
            },
            win,
            cx,
        );
    }

    pub(super) fn change_table(
        &mut self,
        change: impl FnOnce(&mut BrowseRequest),
        win: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(mut req) = self.active().and_then(|w| w.output.table.clone()) {
            change(&mut req);
            req.offset = 0;
            let typed = self.sessions[self.current].output.sqlite_filter.clone();
            self.browse_filtered(req, typed, win, cx);
        }
    }

    pub(super) fn clear_filter(&mut self, win: &mut Window, cx: &mut Context<Self>) {
        if let Some(mut request) = self.active().and_then(|ws| ws.output.table.clone()) {
            request.filter = None;
            request.offset = 0;
            self.browse(request, win, cx);
        }
    }

    fn sort_by(&mut self, c: usize, win: &mut Window, cx: &mut Context<Self>) {
        let Some(column) = self
            .result()
            .and_then(|s| s.grid.columns.get(c))
            .map(|c| c.name.clone())
        else {
            return;
        };
        self.change_table(
            |req| {
                req.sort = match req.sort.as_ref().filter(|s| s.column == column) {
                    Some(s) if s.descending => None,
                    other => Some(BrowseSort {
                        column,
                        descending: other.is_some(),
                    }),
                }
            },
            win,
            cx,
        )
    }

    pub(super) fn filter(&mut self, win: &mut Window, cx: &mut Context<Self>) {
        if !self.table_ready() {
            return;
        }
        let Some((r, c)) = self.selection else {
            self.error("请先单击要筛选的列中的单元格");
            return;
        };
        let Some(set) = self.result() else { return };
        let col = set.grid.columns[c].name.clone();
        let (kind, v) = display(&set.grid.rows[r][c]);
        if matches!(set.grid.source, Source::Sqlite(_)) {
            let types = vec!["文本", "整数", "实数", "BLOB"];
            let ty = types.iter().position(|s| *s == kind).unwrap_or(0);
            let ops = vec![
                "=", "<>", "<", "<=", ">", ">=", "包含", "LIKE", "NULL", "非空",
            ];
            self.form(
                format!("筛选 · {col}"),
                "包含和 LIKE 使用文本，BLOB 使用十六进制。NULL 与非空会忽略值。",
                vec![
                    Field::Choice("条件", ops, if kind == "NULL" { 8 } else { 0 }),
                    Field::Choice("存储类型", types, ty),
                    Field::Text("值", v),
                ],
                ("应用", Form::Filter(col)),
                win,
                cx,
            );
            return;
        }
        self.form(
            format!("筛选 · {col}"),
            "按绑定值筛选此列，点击列标题可切换排序。",
            vec![
                Field::Choice(
                    "条件",
                    vec!["等于", "IS NULL", "清除"],
                    usize::from(kind == "NULL"),
                ),
                Field::Text("值", v),
            ],
            ("应用", Form::Filter(col)),
            win,
            cx,
        );
    }

    pub(super) fn sqlite_filter(
        &mut self,
        column: String,
        values: &[String],
        win: &mut Window,
        cx: &mut Context<Self>,
    ) -> Outcome<()> {
        use anovadbstudio_driver_sqlite::browse::{Filter, FilterOperator as Op, FilterValue};
        let mut request = self
            .active()
            .and_then(|ws| ws.output.table.clone())
            .ok_or("表页已关闭")?;
        let operator = match values[0].as_str() {
            "=" => Op::Eq,
            "<>" => Op::Ne,
            "<" => Op::Lt,
            "<=" => Op::Le,
            ">" => Op::Gt,
            ">=" => Op::Ge,
            "包含" => Op::Contains,
            "LIKE" => Op::Like,
            "NULL" => Op::IsNull,
            "非空" => Op::IsNotNull,
            _ => return Err("未知的筛选条件".into()),
        };
        let value = match operator {
            Op::IsNull | Op::IsNotNull => None,
            Op::Contains | Op::Like => Some(FilterValue::Text(values[2].clone())),
            _ => Some(match typed(&values[1], &values[2])? {
                Value::Integer(v) => FilterValue::Integer(v),
                Value::Real(v) => FilterValue::Real(v),
                Value::Binary(v) => FilterValue::Blob(v),
                Value::Text(v) => FilterValue::Text(v),
                _ => return Err("SQLite 不支持该筛选类型".into()),
            }),
        };
        request.offset = 0;
        self.browse_filtered(
            request,
            Some(Filter {
                column,
                operator,
                value,
            }),
            win,
            cx,
        );
        Ok(())
    }

    pub(super) fn edit_cell(&mut self, win: &mut Window, cx: &mut Context<Self>) {
        if self.busy.is_some() || self.dialog.is_some() {
            return;
        }
        let Some((r, c)) = self.selection else {
            self.error("请先选择单元格");
            return;
        };
        let Some(set) = self.result() else { return };
        let grid = &set.grid;
        let value = pending(&self.edits, r, c).unwrap_or(&grid.rows[r][c]);
        let (kind, v) = display(value);
        let title = format!(
            "第 {} 行 · {} · {kind}",
            grid.offset + r + 1,
            grid.columns[c].name
        );
        let mut types = vec!["文本", "整数", "实数", "NULL", "BLOB"];
        if matches!(grid.source, Source::Table(_)) {
            types.extend(["布尔", "无符号", "Decimal", "原生"]);
        }
        if !can_edit(grid, r)
            || grid.writable.get(c) != Some(&true)
            || !types.contains(&kind)
            || self
                .edits
                .iter()
                .any(|e| matches!(e,Edit::Delete(row) if *row==r))
        {
            self.info(
                &title,
                if kind == "NULL" { "NULL".into() } else { v },
                win,
                cx,
            );
            return;
        }
        let index = types
            .iter()
            .position(|name| *name == kind)
            .unwrap_or_default();
        self.form(
            title,
            format!(
                "{}\n原值   {}\n仅暂存到本次修改集。BLOB 使用十六进制，NULL 忽略输入框中的值。",
                self.identity(grid, r),
                review_value(&grid.rows[r][c])
            ),
            vec![
                Field::Choice("存储类型", types, index),
                Field::Long("值", v),
            ],
            ("暂存", Form::Modify(r, c)),
            win,
            cx,
        )
    }

    pub(super) fn set_edits(&mut self, edits: Vec<Edit>, cx: &mut Context<Self>) -> Outcome<()> {
        if self.busy.is_some() {
            return Err("请等待当前任务完成".into());
        }
        let max = if self
            .active()
            .is_some_and(|ws| matches!(ws.db, Database::Local(_)))
        {
            256
        } else {
            64
        };
        if edits.len() > max {
            return Err(format!("本次最多修改 {max} 行"));
        }
        if edits
            .iter()
            .map(|e| match e {
                Edit::Delete(_) => 0,
                Edit::Insert(v) | Edit::Update(_, v) => v
                    .iter()
                    .map(|(_, v)| display(v).1.len() + 32)
                    .sum::<usize>(),
            })
            .sum::<usize>()
            > 1024 * 1024
        {
            return Err("修改集超过 1 MiB，请分批提交".into());
        }
        if !edits.is_empty()
            && let Some(set) = self.result()
            && matches!(set.grid.source, Source::Sqlite(_))
        {
            crate::sqlite::validate_draft(&set.grid, &edits)?;
        }
        self.edits = edits;
        if let Some(table) = &self.table {
            table.update(cx, |t, cx| {
                t.delegate_mut().overlay = Overlay::new(&self.edits);
                cx.notify();
            });
        }
        self.failure = false;
        self.status = format!("待提交 {} 行", self.edits.len());
        cx.notify();
        Ok(())
    }

    pub(super) fn stage_cell(
        &mut self,
        r: usize,
        c: usize,
        kind: &str,
        v: &str,
        cx: &mut Context<Self>,
    ) -> Outcome<()> {
        let grid = &self.result().ok_or("表页已关闭")?.grid;
        if !can_edit(grid, r) || grid.writable.get(c) != Some(&true) {
            return Err("单元格只读".into());
        }
        let mut edits = self.edits.clone();
        stage_update(&mut edits, r, c, typed(kind, v)?, &grid.rows[r][c])?;
        self.set_edits(edits, cx)
    }

    pub(super) fn insert_row(&mut self, win: &mut Window, cx: &mut Context<Self>) {
        if self.busy.is_some() || self.dialog.is_some() {
            return;
        }
        let Some(set) = self.result() else { return };
        let mut row = serde_json::Map::new();
        for (ix, col) in set.grid.columns.iter().enumerate() {
            if set.grid.writable.get(ix) == Some(&true) {
                row.insert(col.name.clone(), serde_json::Value::Null);
            }
        }
        self.form("新增行","按列名输入 JSON，删除字段以使用默认值。支持字符串、整数、实数和 null。BLOB 示例为 { \"type\": \"binary\", \"value\": \"00ff\" }。",vec![
            Field::Long("字段",serde_json::to_string_pretty(&row).unwrap_or_default())],("暂存新行",Form::Insert),win,cx);
    }

    pub(super) fn stage_insert(&mut self, json: &str, cx: &mut Context<Self>) -> Outcome<()> {
        let grid = &self.result().ok_or("表页已关闭")?.grid;
        if grid.read_only.is_some() {
            return Err("表页只读".into());
        }
        let row = insert_values(json, &grid.columns, &grid.writable)?;
        let mut edits = self.edits.clone();
        edits.push(Edit::Insert(row));
        self.set_edits(edits, cx)
    }

    pub(super) fn delete_row(&mut self, cx: &mut Context<Self>) {
        if self.busy.is_some() || self.dialog.is_some() {
            return;
        }
        let (Some(span), Some(set)) = (self.range(cx), self.result()) else {
            self.error("请选择要删除的行");
            return;
        };
        if let Err(err) = selection::mark_deleted(&set.grid, &self.edits, span)
            .and_then(|edits| self.set_edits(edits, cx))
        {
            self.error(err);
        }
    }

    pub(super) fn discard_edits(&mut self, win: &mut Window, cx: &mut Context<Self>) {
        if self.busy.is_some() || self.dialog.is_some() || self.edits.is_empty() {
            return;
        }
        self.confirm(
            "放弃表格草稿",
            format!(
                "将移除当前表的 {} 行待提交修改。数据库中已提交的内容不会改变。",
                self.edits.len()
            ),
            "放弃全部",
            |this, win, cx| {
                if let Err(err) = this.set_edits(vec![], cx) {
                    this.error(err);
                }
                this.focus_grid(win, cx);
            },
            win,
            cx,
        );
    }

    fn identity(&self, grid: &Grid, row: usize) -> String {
        if let Some(id) = crate::sqlite::hidden_rowid(grid, row) {
            return format!("rowid = {id}");
        }
        let columns: Vec<usize> = match &grid.source {
            Source::Sqlite(info) => info
                .editing
                .as_ref()
                .map(|e| e.identity_columns.clone())
                .unwrap_or_default(),
            Source::Table(request) => self
                .active()
                .and_then(|ws| {
                    ws.schema.objects.iter().find(|o| {
                        o.kind == Kind::Table
                            && o.namespace == request.namespace
                            && o.name == request.table
                    })
                })
                .map(|table| {
                    table
                        .columns
                        .iter()
                        .filter(|c| c.primary_key_position.is_some())
                        .filter_map(|c| grid.columns.iter().position(|g| g.name == c.name))
                        .collect()
                })
                .unwrap_or_default(),
            _ => vec![],
        };
        let retained = if row >= grid.rows.len() {
            crate::sqlite::prior_cells(grid, row)
        } else {
            None
        };
        let cells = grid.rows.get(row).or(retained.as_ref());
        let keys = columns
            .into_iter()
            .filter_map(|i| {
                Some(format!(
                    "{:?} = {}",
                    grid.columns.get(i)?.name,
                    review_value(cells?.get(i)?)
                ))
            })
            .collect::<Vec<_>>();
        if keys.is_empty() {
            "由驱动核对行标识和完整原值".into()
        } else {
            format!("主键  {}", keys.join(" · "))
        }
    }

    pub(super) fn undo_edit(&mut self, cx: &mut Context<Self>) {
        let mut edits = self.edits.clone();
        edits.pop();
        if let Err(err) = self.set_edits(edits, cx) {
            self.error(err)
        }
    }

    pub(super) fn review(&mut self, win: &mut Window, cx: &mut Context<Self>) {
        if self.busy.is_some() || self.dialog.is_some() {
            return;
        }
        let Some(set) = self.result() else { return };
        if self.edits.is_empty() {
            return;
        }
        let grid = set.grid.clone();
        let deleted = self
            .edits
            .iter()
            .filter(|e| matches!(e, Edit::Delete(_)))
            .count();
        let inserted = self
            .edits
            .iter()
            .filter(|e| matches!(e, Edit::Insert(_)))
            .count();
        let updated = self.edits.len() - deleted - inserted;
        let mut text = format!(
            "{} · {}\n新增 {inserted} 行，更新 {updated} 行，删除 {deleted} 行。将在独立的表事务内提交。\n",
            self.sessions[self.current].label, set.name
        );
        for edit in &self.edits {
            let (label, original, values) = match edit {
                Edit::Insert(v) => ("新增", None, v.as_slice()),
                Edit::Update(r, v) => ("更新", Some(*r), v.as_slice()),
                Edit::Delete(r) => ("删除", Some(*r), &[][..]),
            };
            text.push_str(&format!("\n{label}"));
            if let Some(r) = original {
                let retained;
                let cells = if let Some(cells) = grid.rows.get(r) {
                    text.push_str(&format!(" 第 {} 行", grid.offset + r + 1));
                    cells
                } else {
                    let Some(cells) = crate::sqlite::prior_cells(&grid, r) else {
                        self.error("缺少修改前的完整数据，未提交");
                        return;
                    };
                    text.push_str(" 其他页");
                    retained = cells;
                    &retained
                };
                text.push_str(&format!(" · {}", self.identity(&grid, r)));
                text.push_str("，原值\n");
                for (ix, v) in cells.iter().enumerate() {
                    text.push_str(&format!(
                        "  {:?} = {}\n",
                        grid.columns[ix].name,
                        review_value(v)
                    ));
                }
            }
            for (ix, v) in values {
                text.push_str(&format!(
                    "\n  → {:?} = {}",
                    grid.columns[*ix].name,
                    review_value(v)
                ));
            }
            text.push('\n');
            if text.len() > 4 * 1024 * 1024 {
                self.error("预览超过 4 MiB，请减少批次");
                return;
            }
        }
        self.confirm(
            "审阅修改集",
            text,
            "确认提交",
            move |this, win, cx| {
                if this.busy.is_some()
                    || this
                        .result()
                        .is_none_or(|set| !Arc::ptr_eq(&set.grid, &grid))
                {
                    this.error("表页已更新，请重新审阅修改集");
                    return;
                }
                let edits = this.edits.clone();
                let ws = &this.sessions[this.current];
                let Some(req) = ws.output.table.clone() else {
                    this.error("表页已关闭");
                    return;
                };
                let typed = ws.output.sqlite_filter.clone();
                let db = ws.db.clone();
                this.task(
                    "提交修改",
                    move || {
                        let summary = db.backend().commit(&grid, edits)?;
                        // Do not turn a refresh error into an apparent failed commit.
                        let refreshed = match db {
                            Database::Local(sqlite) => sqlite.browse_filtered(req, typed),
                            Database::Server(remote) => remote.browse(req),
                        };
                        Ok((summary, refreshed))
                    },
                    |this, (msg, refreshed), win, cx| {
                        this.edits.clear();
                        let ws = &mut this.sessions[this.current];
                        match refreshed {
                            Ok(fresh) => {
                                let set = &mut ws.output.sets[ws.output.index];
                                ws.db.backend().release(&set.grid.source);
                                set.previous.clear();
                                set.grid = Arc::new(fresh);
                                ws.output.summary = msg.clone();
                                this.status = msg;
                            }
                            Err(err) => {
                                ws.reset_results();
                                let message = format!(
                                    "{msg}。提交成功，但表页刷新失败，请重新打开该表。{err}"
                                );
                                ws.output.summary = message.clone();
                                this.error(message);
                            }
                        }
                        this.sync_table(win, cx);
                    },
                    win,
                    cx,
                );
            },
            win,
            cx,
        )
    }
}

pub(super) fn stage_update(
    edits: &mut Vec<Edit>,
    r: usize,
    c: usize,
    v: Value,
    original: &Value,
) -> Outcome<()> {
    if edits
        .iter()
        .any(|e| matches!(e,Edit::Delete(row) if *row==r))
    {
        return Err("该行待删除，请先撤销删除".into());
    }
    let mut values = vec![];
    if let Some(ix) = edits
        .iter()
        .position(|e| matches!(e,Edit::Update(row,_) if *row==r))
        && let Edit::Update(_, prior) = edits.remove(ix)
    {
        values = prior;
    }
    values.retain(|(col, _)| *col != c);
    if *original != v {
        values.push((c, v));
    }
    if !values.is_empty() {
        edits.push(Edit::Update(r, values));
    }
    Ok(())
}

fn insert_values(
    json: &str,
    cols: &[QueryColumn],
    writable: &[bool],
) -> Outcome<Vec<(usize, Value)>> {
    let fields = anovadbstudio_query::import::parse_fields(json)
        .map_err(|_| "请输入不超过 1 MiB 的非空 JSON 对象，列名不能重复")?;
    fields
        .into_iter()
        .map(|(name, raw)| {
            let col = cols
                .iter()
                .position(|c| c.name == name)
                .filter(|ix| writable.get(*ix) == Some(&true))
                .ok_or_else(|| format!("列不存在或只读：{name}"))?;
            let s = raw.get();
            let value = match s.as_bytes().first() {
                Some(b'{') => serde_json::from_str(s).map_err(|e| e.to_string())?,
                Some(b'"') => Value::Text(serde_json::from_str(s).map_err(|e| e.to_string())?),
                _ if s == "null" => Value::Null,
                _ if s == "true" || s == "false" => typed("布尔", s)?,
                _ if s.contains(['.', 'E', 'e']) => typed("实数", s)?,
                _ => typed("整数", s)?,
            };
            Ok((col, value))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[::core::prelude::v1::test]
    fn merge_per_row_and_revert_without_losing_other_columns() {
        let mut edits = vec![];
        let old = Value::Null;
        let new = Value::Integer("9223372036854775807".into());
        stage_update(&mut edits, 1, 0, new.clone(), &old).unwrap();
        stage_update(&mut edits, 1, 1, new.clone(), &old).unwrap();
        stage_update(&mut edits, 1, 0, old.clone(), &old).unwrap();
        assert_eq!(edits.len(), 1);
        assert_eq!(pending(&edits, 1, 0), None);
        assert_eq!(pending(&edits, 1, 1), Some(&new));
        stage_update(&mut edits, 1, 1, old.clone(), &old).unwrap();
        assert!(edits.is_empty());
    }
    #[::core::prelude::v1::test]
    fn native_json_never_rounds_large_integers_or_assigns_unknown_columns() {
        let cols = [QueryColumn {
            name: "id".into(),
            type_name: String::new(),
        }];
        let parse = |s| insert_values(s, &cols, &[true]);
        assert_eq!(
            parse(r#"{"id":9223372036854775807}"#).unwrap()[0].1,
            Value::Integer(i64::MAX.to_string())
        );
        assert!(parse(r#"{"id":9223372036854775808}"#).is_err());
        assert!(parse(r#"{"absent":1}"#).is_err());
        assert_eq!(parse(r#"{"id":null}"#).unwrap()[0].1, Value::Null);
    }
}

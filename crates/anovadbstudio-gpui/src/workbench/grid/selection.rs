//! A selection is always relative to a single, immutable result page.
use super::*;
use std::ops::RangeInclusive;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Selection {
    pub anchor: Cell,
    pub active: Cell,
}

impl Selection {
    pub fn rows(self) -> RangeInclusive<usize> {
        self.anchor.0.min(self.active.0)..=self.anchor.0.max(self.active.0)
    }
    pub fn cols(self) -> RangeInclusive<usize> {
        self.anchor.1.min(self.active.1)..=self.anchor.1.max(self.active.1)
    }
    pub fn contains(self, cell: Cell) -> bool {
        self.rows().contains(&cell.0) && self.cols().contains(&cell.1)
    }
    pub fn dimensions(self) -> Cell {
        (
            self.anchor.0.abs_diff(self.active.0) + 1,
            self.anchor.1.abs_diff(self.active.1) + 1,
        )
    }

    // A row heading targets the entire row, a data cell just itself.
    pub(super) fn for_menu(
        selected: Option<Self>,
        row: usize,
        column: Option<usize>,
        width: usize,
    ) -> Option<Self> {
        let (first, last) = match column {
            Some(c) if c < width => (c, c),
            Some(_) => return None,
            None => (0, width.checked_sub(1)?),
        };
        let anchor = (row, first);
        let active = (row, last);
        Some(
            selected
                .filter(|s| s.contains(anchor) && s.contains(active))
                .unwrap_or(Self { anchor, active }),
        )
    }
}

fn navigate((r, c): Cell, last: Cell, key: &str, ctrl: bool, shift: bool) -> Option<Cell> {
    Some(match key {
        "up" => (if ctrl { 0 } else { r.saturating_sub(1) }, c),
        "down" => (if ctrl { last.0 } else { (r + 1).min(last.0) }, c),
        "left" => (r, if ctrl { 0 } else { c.saturating_sub(1) }),
        "right" => (r, if ctrl { last.1 } else { (c + 1).min(last.1) }),
        "home" => (if ctrl { 0 } else { r }, 0),
        "end" => (if ctrl { last.0 } else { r }, last.1),
        "tab" if !ctrl && shift => {
            if c == 0 && r > 0 {
                (r - 1, last.1)
            } else {
                (r, c.saturating_sub(1))
            }
        }
        "tab" if !ctrl => {
            if c == last.1 && r < last.0 {
                (r + 1, 0)
            } else {
                (r, (c + 1).min(last.1))
            }
        }
        _ => return None,
    })
}

pub(super) fn mark_deleted(
    grid: &Grid,
    edits: &[Edit],
    selection: Selection,
) -> Outcome<Vec<Edit>> {
    let rows = selection.rows();
    if rows.clone().any(|r| !can_edit(grid, r)) {
        return Err("选区包含只读行或截断预览，未标记任何行".into());
    }
    if edits
        .iter()
        .any(|e| matches!(e,Edit::Update(r,_) if rows.contains(r)))
    {
        return Err("选区存在待更新行，请先处理修改".into());
    }
    let marked: HashSet<_> = edits
        .iter()
        .filter_map(|e| match e {
            Edit::Delete(r) => Some(*r),
            _ => None,
        })
        .collect();
    let mut next = edits.to_vec();
    if rows.clone().all(|r| marked.contains(&r)) {
        next.retain(|e| !matches!(e,Edit::Delete(r) if rows.contains(r)));
    } else {
        next.extend(rows.filter(|r| !marked.contains(r)).map(Edit::Delete));
    }
    Ok(next)
}

impl Workbench {
    pub(in crate::workbench) fn focus_grid(&self, win: &mut Window, cx: &App) {
        if let Some(table) = &self.table {
            table.read(cx).delegate().focus.focus(win);
        }
    }

    pub(super) fn range(&self, cx: &App) -> Option<Selection> {
        self.table.as_ref()?.read(cx).delegate().selected
    }

    pub(super) fn select_range(
        &mut self,
        span: Selection,
        scroll: bool,
        win: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(table) = self
            .table
            .as_ref()
            .filter(|_| self.busy.is_none() && self.dialog.is_none())
        else {
            return;
        };
        let grid = &table.read(cx).delegate().grid;
        let (r, c) = span.active;
        if *span.rows().end() >= grid.rows.len() || *span.cols().end() >= grid.columns.len() {
            return;
        }
        let (height, width) = span.dimensions();
        self.status = if height == 1 && width == 1 {
            let value = pending(&self.edits, r, c).unwrap_or(&grid.rows[r][c]);
            format!(
                "第 {} 行 · {} · {}",
                grid.offset + r + 1,
                grid.columns[c].name,
                display(value).0
            )
        } else {
            format!("选中 {height} 行 × {width} 列 · Ctrl+C 复制 · Shift+方向键扩选")
        };
        self.failure = false;
        self.selection = Some(span.active);
        table.update(cx, |state, cx| {
            state.delegate_mut().selected = Some(span);
            if scroll {
                state.scroll_to_row(r, cx);
                state.scroll_to_col(c + 1, cx);
            }
            cx.notify();
        });
        self.focus_grid(win, cx);
        cx.notify();
    }

    pub(super) fn select_cell(
        &mut self,
        active: Cell,
        extend: bool,
        win: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let anchor = self
            .range(cx)
            .filter(|_| extend)
            .map_or(active, |s| s.anchor);
        self.select_range(Selection { anchor, active }, false, win, cx);
    }

    pub(super) fn select_row(
        &mut self,
        row: usize,
        extend: bool,
        win: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(last) = self
            .result()
            .and_then(|s| s.grid.columns.len().checked_sub(1))
        else {
            return;
        };
        let first = self
            .range(cx)
            .filter(|_| extend)
            .map_or(row, |s| s.anchor.0);
        self.select_range(
            Selection {
                anchor: (first, 0),
                active: (row, last),
            },
            false,
            win,
            cx,
        );
    }

    pub(in crate::workbench) fn grid_key(
        &mut self,
        event: &KeyDownEvent,
        win: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(table) = &self.table else {
            return false;
        };
        let delegate = table.read(cx).delegate();
        if !delegate.focus.is_focused(win) || self.busy.is_some() {
            return false;
        }
        let key = &event.keystroke;
        let ctrl = key.modifiers.control || key.modifiers.platform;
        let shift = key.modifiers.shift;
        let editable = delegate.grid.read_only.is_none();
        let (Some(row), Some(col)) = (
            delegate.grid.rows.len().checked_sub(1),
            delegate.grid.columns.len().checked_sub(1),
        ) else {
            return false;
        };
        let last = (row, col);
        let current = self.selection.unwrap_or_default();
        match (ctrl, key.key.as_str()) {
            (true, "a") => self.select_range(
                Selection {
                    anchor: (0, 0),
                    active: last,
                },
                false,
                win,
                cx,
            ),
            (true, "c") => self.copy_cell(cx),
            (true, "v") if editable && shift => self.paste_selection(win, cx),
            (true, "v") if editable => self.paste_rows(win, cx),
            (true, "z") if !self.edits.is_empty() => self.undo_edit(cx),
            (true, "s") if !self.edits.is_empty() => self.review(win, cx),
            (false, "insert") if editable => self.insert_row(win, cx),
            (false, "delete") if editable => self.delete_row(cx),
            (false, "pageup") => self.page(false, win, cx),
            (false, "pagedown") => self.page(true, win, cx),
            (false, "f2" | "enter") => self.edit_cell(win, cx),
            (false, "escape") => self.select_cell(current, false, win, cx),
            _ => {
                let Some(active) = navigate(current, last, &key.key, ctrl, shift) else {
                    return false;
                };
                let anchor = delegate
                    .selected
                    .filter(|_| shift && key.key != "tab")
                    .map_or(active, |s| s.anchor);
                self.select_range(Selection { anchor, active }, true, win, cx);
            }
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[::core::prelude::v1::test]
    fn right_click_keeps_only_selections_containing_the_whole_target() {
        let selection = Selection {
            anchor: (3, 2),
            active: (1, 1),
        };
        let target = |row, col| Selection::for_menu(Some(selection), row, col, 4).unwrap();
        assert_eq!(target(2, Some(1)), selection);
        assert_eq!(target(2, Some(3)).dimensions(), (1, 1));
        assert_eq!(target(2, Some(3)).active, (2, 3));
        assert_eq!(target(1, None).dimensions(), (1, 4));
        let rows = Selection {
            anchor: (1, 0),
            active: (3, 3),
        };
        assert_eq!(Selection::for_menu(Some(rows), 2, None, 4), Some(rows));
        assert_eq!(Selection::for_menu(None, 0, None, 0), None);
        assert_eq!(Selection::for_menu(Some(rows), 1, Some(4), 4), None);
    }
    #[::core::prelude::v1::test]
    fn ranges_extend_backwards_and_keyboard_navigation_stays_on_page() {
        let range = Selection {
            anchor: (7, 3),
            active: (2, 5),
        };
        assert_eq!(range.dimensions(), (6, 3));
        assert!(range.contains((3, 4)));
        assert!(!range.contains((1, 4)));
        assert_eq!(navigate((1, 0), (7, 4), "tab", false, true), Some((0, 4)));
        assert_eq!(navigate((7, 4), (7, 4), "tab", false, false), Some((7, 4)));
        assert_eq!(navigate((3, 2), (7, 4), "home", true, false), Some((0, 0)));
        assert_eq!(navigate((3, 2), (7, 4), "right", true, true), Some((3, 4)));
    }
}

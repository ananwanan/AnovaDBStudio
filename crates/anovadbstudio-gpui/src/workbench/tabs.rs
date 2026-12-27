use super::ui::{accent, bar, button, context_menu, line, menu_item};
use super::*;
use gpui_component::{
    Disableable,
    button::{Button, ButtonVariants},
};

#[derive(Clone, Copy)]
pub(super) enum TabAction {
    Select,
    New,
    Copy,
    Save,
    Close,
}

#[derive(Clone)]
struct DraggedTab {
    editor: EntityId,
    label: String,
}

impl Render for DraggedTab {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .px_3()
            .py_1()
            .rounded_md()
            .bg(cx.theme().muted)
            .text_color(accent(cx))
            .text_sm()
            .child(self.label.clone())
    }
}

impl Workspace {
    pub(super) fn move_tab(&mut self, editor: EntityId, target: usize) {
        let Some(from) = self.tabs.iter().position(|t| t.input.entity_id() == editor) else {
            return;
        };
        if target == from || target >= self.tabs.len() {
            return;
        }
        let active = self.editor().input.entity_id();
        let tab = self.tabs.remove(from);
        self.tabs.insert(target, tab);
        if let Some(ix) = self.tabs.iter().position(|t| t.input.entity_id() == active) {
            self.tab = ix;
        }
    }
    // Only keep three inactive pages of results per connection. Always free
    // driver handles on eviction or tab close. The active tab owns ws.output.
    fn take_output(&mut self, id: EntityId) -> Output {
        self.parked
            .iter()
            .position(|(entry, _)| *entry == id)
            .and_then(|i| self.parked.remove(i))
            .map(|(_, out)| out)
            .unwrap_or_default()
    }
    pub(super) fn switch_tab(&mut self, ix: usize) {
        if self.tab == ix {
            return;
        }
        let old = self.editor().input.entity_id();
        let next = self.take_output(self.tabs[ix].input.entity_id());
        let output = std::mem::replace(&mut self.output, next);
        if !output.sets.is_empty() || !output.summary.is_empty() {
            self.parked.push_front((old, output));
        }
        if self.parked.len() > 3
            && let Some((_, expired)) = self.parked.pop_back()
        {
            expired.release(self.db.backend());
        }
        self.tab = ix;
    }
    pub(super) fn prepare_for_query(&mut self) {
        for (_, out) in &mut self.parked {
            // SQL can invalidate previously opened table sessions. A remote
            // connection owns one captured job. Preserve visible cells only.
            let table = out.table.take().is_some();
            for set in &mut out.sets {
                if table || matches!(set.grid.source, Source::Remote { .. }) {
                    self.db.backend().release(&set.grid.source);
                    let grid = Arc::make_mut(&mut set.grid);
                    grid.source = Source::Preview;
                    grid.next = None;
                    grid.originals = None;
                    grid.writable.fill(false);
                    grid.read_only = Some("历史页 · 请重新浏览或查询以刷新".into());
                    set.previous.clear();
                }
            }
        }
    }
}

impl Workbench {
    pub(super) fn tab_action(
        &mut self,
        editor: EntityId,
        action: TabAction,
        win: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // A menu can outlive a reorder, a tab close or a connection switch.
        let Some(ws) = self.active() else { return };
        let Some(ix) = ws
            .tabs
            .iter()
            .position(|tab| tab.input.entity_id() == editor)
        else {
            return;
        };
        match action {
            TabAction::Select => self.select_tab(ix, win, cx),
            TabAction::New => self.add_tab(None, String::new(), win, cx),
            TabAction::Copy => {
                let text = ws.tabs[ix].input.read(cx).text().to_string();
                cx.write_to_clipboard(ClipboardItem::new_string(text));
                self.status = "已复制整页 SQL".into();
            }
            TabAction::Save => self.save_tab(ix, win, cx),
            TabAction::Close => self.close_tab(ix, win, cx),
        }
    }

    pub(super) fn select_tab(&mut self, ix: usize, win: &mut Window, cx: &mut Context<Self>) {
        if !self.ready() {
            return;
        }
        let Some(ws) = self.sessions.get_mut(self.current) else {
            return;
        };
        if ix >= ws.tabs.len() {
            return;
        }
        self.maximize = false;
        self.prefs.reveal(dock::Pane::Sql);
        ws.switch_tab(ix);
        self.tab_scroll.scroll_to_item(ix);
        ws.editor()
            .input
            .update(cx, |input, cx| input.focus(win, cx));
        self.sync_table(win, cx);
        cx.notify();
    }

    pub(super) fn close_tab(&mut self, ix: usize, win: &mut Window, cx: &mut Context<Self>) {
        if self.dialog.is_some() || !self.ready() {
            return;
        }
        let Some(tab) = self.active().and_then(|ws| ws.tabs.get(ix)) else {
            return;
        };
        let id = tab.input.entity_id();
        let close = move |this: &mut Self, win: &mut Window, cx: &mut Context<Self>| {
            let Some(ws) = this.sessions.get_mut(this.current) else {
                return;
            };
            if ws
                .tabs
                .get(ix)
                .is_none_or(|tab| tab.input.entity_id() != id)
            {
                return;
            }
            let closing_active = ws.tab == ix;
            if closing_active {
                ws.reset_results();
            } else {
                ws.take_output(id).release(ws.db.backend());
            }
            ws.tabs.remove(ix);
            if ws.tabs.is_empty() {
                this.add_tab(None, String::new(), win, cx);
            } else {
                let active = remaining_tab(ws.tab, ix, ws.tabs.len());
                ws.tab = active;
                if closing_active {
                    ws.output = ws.take_output(ws.editor().input.entity_id());
                }
                this.select_tab(active, win, cx);
            }
            cx.notify();
        };
        if tab.dirty(cx) {
            self.confirm(
                "关闭 SQL 页签",
                format!("“{}”有尚未保存的内容。关闭后将丢弃这些修改。", tab.title),
                "丢弃并关闭",
                close,
                win,
                cx,
            );
        } else {
            close(self, win, cx);
        }
    }

    pub(super) fn editor_view(&self, ws: &Workspace, cx: &Context<Self>) -> Div {
        let mut tabs = h_flex()
            .id("sql-tabs")
            .track_scroll(&self.tab_scroll)
            .flex_1()
            .min_w_0()
            .h_full()
            .overflow_x_scroll()
            .gap_1();
        let enabled = self.can_interact();
        let full = ws.tabs.len() >= MAX_TABS;
        for (ix, tab) in ws.tabs.iter().enumerate() {
            let active = ws.tab == ix;
            let editor = tab.input.entity_id();
            let owner = cx.weak_entity();
            let mut title = tab.title.chars().take(22).collect::<String>();
            if title.len() < tab.title.len() {
                title.push('…');
            }
            if tab.dirty_indicator {
                title.push_str(" •");
            }
            tabs = tabs.child(
                h_flex()
                    .id(("sql-drag", ix))
                    .on_drag(
                        DraggedTab {
                            editor,
                            label: title.clone(),
                        },
                        |drag, _, _, cx| {
                            cx.stop_propagation();
                            cx.new(|_| drag.clone())
                        },
                    )
                    .drag_over::<DraggedTab>(|el, _, _, cx| {
                        el.bg(cx.theme().accent)
                            .border_l_2()
                            .border_color(accent(cx))
                    })
                    .on_drop(cx.listener(move |this, drag: &DraggedTab, _, cx| {
                        if this.busy.is_none()
                            && this.dialog.is_none()
                            && let Some(ws) = this.sessions.get_mut(this.current)
                        {
                            ws.move_tab(drag.editor, ix);
                            this.tab_scroll.scroll_to_item(ws.tab);
                            cx.notify();
                        }
                    }))
                    .flex_shrink_0()
                    .h_full()
                    .pr_1()
                    .border_b_2()
                    .border_color(if active {
                        accent(cx)
                    } else {
                        transparent_black()
                    })
                    .when(active, |div| div.bg(accent(cx).opacity(0.08)))
                    .child(
                        button(cx, ("sql-tab", ix), title, move |this, win, cx| {
                            this.select_tab(ix, win, cx);
                        })
                        .tooltip(tab.title.clone()),
                    )
                    .child(
                        button(cx, ("sql-close", ix), "", move |this, win, cx| {
                            this.close_tab(ix, win, cx);
                        })
                        .icon(IconName::Close)
                        .compact()
                        .tooltip("关闭页签 · Ctrl+W"),
                    )
                    .map(|item| {
                        let target = context_menu(item, move |menu| {
                            if !enabled {
                                return menu;
                            }
                            let action = |label, kind| {
                                menu_item(&owner, label, move |this, win, cx| {
                                    this.tab_action(editor, kind, win, cx)
                                })
                            };
                            menu.when(!active, |m| {
                                m.item(action("切换到此页签", TabAction::Select))
                            })
                            .item(action("新建查询", TabAction::New).disabled(full))
                            .separator()
                            .item(action("复制整页 SQL", TabAction::Copy))
                            .item(action("另存 SQL 文件…", TabAction::Save))
                            .separator()
                            .item(action("关闭页签", TabAction::Close))
                        });
                        div()
                            .id(("sql-tab-menu", editor))
                            .flex_shrink_0()
                            .h_full()
                            .child(target)
                    }),
            );
        }
        let tab_bar = bar(cx).child(tabs).child(
            button(cx, "sql-add", "", |this, win, cx| {
                this.add_tab(None, String::new(), win, cx);
            })
            .icon(IconName::Plus)
            .tooltip("新建查询 · Ctrl+N"),
        );

        let mut tools = h_flex()
            .id("sql-toolbar")
            .overflow_x_scroll()
            .w_full()
            .flex_shrink_0()
            .h(px(40.))
            .px_2()
            .gap_1()
            .border_b_1()
            .border_color(cx.theme().border)
            .child(
                button(cx, "sql-run", self.nav("执行", "Run"), |this, win, cx| {
                    this.run_sql(false, win, cx)
                })
                .primary()
                .icon(IconName::SquareTerminal)
                .tooltip(format!("执行选区或整页 · {}", self.run_shortcut())),
            );
        if let Some(cancel) = &self.cancel {
            let sent = cancel.load(Ordering::Acquire);
            tools = tools.child(
                Button::new("sql-stop")
                    .small()
                    .danger()
                    .icon(IconName::CircleX)
                    .label(if sent { "已请求取消" } else { "取消" })
                    .disabled(sent)
                    .tooltip("请求停止 SQL · Esc")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.cancel_job();
                        cx.notify();
                    })),
            );
        }
        tools = tools
            .child(button(
                cx,
                "sql-explain",
                self.nav("执行计划", "Explain"),
                |this, win, cx| this.run_sql(true, win, cx),
            ))
            .child(
                button(
                    cx,
                    "sql-format",
                    self.nav("格式化", "Format"),
                    Self::format_sql,
                )
                .tooltip("在新页签预览格式化结果"),
            )
            .child(line(cx))
            .child(
                button(cx, "sql-open", self.nav("打开", "Open"), Self::open_sql)
                    .icon(IconName::FolderOpen)
                    .tooltip("打开 SQL 文件 · Ctrl+O"),
            )
            .child(
                button(cx, "sql-save", self.nav("另存", "Save as"), Self::save_sql)
                    .tooltip("另存 SQL 文件 · Ctrl+S"),
            )
            .child(button(
                cx,
                "sql-snippet",
                self.nav("片段", "Snippets"),
                Self::snippets,
            ))
            .child(div().flex_1())
            .child(line(cx));
        tools = match ws.db {
            Database::Local(_) => tools.child(
                button(
                    cx,
                    "sql-capture",
                    if self.prefs.capture {
                        "完整快照"
                    } else {
                        "仅预览"
                    },
                    |this, _, cx| {
                        this.prefs.capture = !this.prefs.capture;
                        cx.notify();
                    },
                )
                .outline()
                .tooltip("切换 SQLite 查询结果模式。下一次执行生效，完整快照会使用临时磁盘。"),
            ),
            Database::Server(_) => tools.child(
                button(
                    cx,
                    "sql-script",
                    if ws.script {
                        "脚本模式"
                    } else {
                        "单语句"
                    },
                    |this, _, cx| {
                        if let Some(ws) = this.sessions.get_mut(this.current) {
                            ws.script = !ws.script;
                        }
                        cx.notify();
                    },
                )
                .outline()
                .tooltip("切换单语句与多语句脚本模式。PostgreSQL 脚本使用文本结果。"),
            ),
        };
        v_flex()
            .size_full()
            .overflow_hidden()
            .child(tab_bar)
            .child(tools)
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .min_w_0()
                    .overflow_hidden()
                    .font_family(cx.theme().mono_font_family.clone())
                    .child(Input::new(&ws.editor().input).appearance(false).h_full()),
            )
    }
}

fn remaining_tab(active: usize, removed: usize, remaining: usize) -> usize {
    active
        .saturating_sub(usize::from(removed < active))
        .min(remaining.saturating_sub(1))
}

#[cfg(test)]
mod tests {
    #[test]
    fn closing_a_tab_keeps_the_active_editor_or_selects_its_neighbour() {
        assert_eq!(super::remaining_tab(2, 0, 3), 1);
        assert_eq!(super::remaining_tab(0, 2, 3), 0);
        assert_eq!(super::remaining_tab(1, 1, 3), 1);
        assert_eq!(super::remaining_tab(3, 3, 3), 2);
    }
}

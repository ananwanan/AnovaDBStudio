use super::*;
use gpui_component::{
    Disableable,
    button::{Button, ButtonVariants},
    menu::{ContextMenuExt, PopupMenu, PopupMenuItem},
};
use std::ops::Range;

pub(super) fn accent(cx: &App) -> Hsla {
    if cx.theme().is_dark() {
        rgb(0x54d6be).into()
    } else {
        rgb(0x067b71).into()
    }
}
pub(super) fn line(cx: &App) -> Div {
    div()
        .w(px(1.))
        .h(px(16.))
        .bg(cx.theme().border)
        .flex_shrink_0()
}
fn mark() -> Div {
    h_flex()
        .justify_center()
        .gap(px(3.))
        .size(px(30.))
        .rounded_lg()
        .bg(rgb(0x147e72))
        .children([9., 18., 13.].map(|h| div().rounded_sm().w(px(4.)).h(px(h)).bg(white())))
}
pub(super) fn button(
    cx: &Context<Workbench>,
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    action: impl Fn(&mut Workbench, &mut Window, &mut Context<Workbench>) + 'static,
) -> Button {
    let label = label.into();
    Button::new(id)
        .small()
        .ghost()
        .when(!label.is_empty(), |b| b.label(label))
        .on_click(cx.listener(move |this, _, win, cx| {
            if this.busy.is_none() && this.dialog.is_none() && this.palette.is_none() {
                this.failure = false;
                action(this, win, cx);
                cx.notify();
            }
        }))
}

// ContextMenuExt tests raw bounds, even for content clipped by a scroll
// container or covered by another pane. Require a hit on the element too.
pub(super) fn context_menu<E>(
    element: E,
    build: impl Fn(PopupMenu) -> PopupMenu + 'static,
) -> impl IntoElement
where
    E: InteractiveElement + ParentElement + Styled + IntoElement + 'static,
{
    let hit = std::rc::Rc::new(std::cell::Cell::new(false));
    let clicked = hit.clone();
    element
        .on_mouse_down(MouseButton::Right, move |_, _, _| clicked.set(true))
        .context_menu(move |menu, win, cx| {
            if hit.replace(false) {
                build(menu.when_some(win.focused(cx), |m, focus| m.action_context(focus)))
            } else {
                menu
            }
        })
}

pub(super) fn menu_item(
    owner: &WeakEntity<Workbench>,
    label: &'static str,
    action: impl Fn(&mut Workbench, &mut Window, &mut Context<Workbench>) + 'static,
) -> PopupMenuItem {
    let owner = owner.clone();
    let action = std::rc::Rc::new(action);
    PopupMenuItem::new(label).on_click(move |_, win, cx| {
        // Let the popup restore focus before a command focuses a new tab or form.
        let owner = owner.clone();
        let action = action.clone();
        win.defer(cx, move |win, cx| {
            let _ = owner.update(cx, |this, cx| {
                if this.can_interact() {
                    this.failure = false;
                    action(this, win, cx);
                    cx.notify();
                }
            });
        });
    })
}

fn note(text: impl Into<SharedString>, cx: &App) -> Div {
    div()
        .text_xs()
        .text_color(cx.theme().muted_foreground)
        .child(text.into())
}
pub(super) fn bar(cx: &App) -> Div {
    h_flex()
        .px_3()
        .gap_1()
        .w_full()
        .flex_shrink_0()
        .h(px(42.))
        .border_b_1()
        .border_color(cx.theme().border)
}

impl Workbench {
    pub(super) fn nav(&self, zh: &'static str, en: &'static str) -> &'static str {
        if self.prefs.language == 1 { en } else { zh }
    }

    pub(super) fn run_shortcut(&self) -> &'static str {
        ["Ctrl+Enter", "Ctrl+Shift+Enter", "F9"][self.prefs.run_key]
    }

    pub(super) fn toggle_results(&mut self, win: &mut Window, cx: &mut Context<Self>) {
        self.maximize = !self.maximize;
        if self.maximize {
            self.focus_grid(win, cx);
        } else {
            self.focus_pane(dock::Pane::Sql, win, cx);
        }
        cx.notify();
    }

    pub(super) fn keyboard(
        &mut self,
        event: &KeyDownEvent,
        win: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let key = &event.keystroke;
        let ctrl = key.modifiers.control || key.modifiers.platform;
        if self.dragging_pane.is_some() && key.key == "escape" {
            cx.stop_active_drag(win);
            self.dragging_pane = None;
            cx.stop_propagation();
            cx.notify();
            return;
        }
        if self.toolbox.is_some() {
            return;
        }
        if self.palette.is_some() {
            if key.key == "escape" {
                self.palette = None;
                self.focus.focus(win);
                cx.notify();
                cx.stop_propagation();
            }
            return;
        }
        if self.dialog.is_some() {
            if key.key == "escape" {
                self.dismiss(win, cx);
                cx.stop_propagation();
            }
            return;
        }
        if self.hub.is_some() && self.busy.is_none() {
            if key.key == "escape" {
                self.leave_hub(win, cx);
                cx.stop_propagation();
            }
            return;
        }
        if self.busy.is_some() {
            if key.key == "escape" {
                self.cancel_job();
                cx.notify();
                cx.stop_propagation();
            }
            return;
        }
        let palette_key = match self.prefs.command_key {
            0 => key.key == "p",
            1 => key.key == "k" && !key.modifiers.shift,
            _ => false,
        };
        if self.analysis.is_none() && ctrl && !key.modifiers.alt && palette_key {
            self.open_palette(win, cx);
            cx.stop_propagation();
            return;
        }
        if self.active().is_none() || self.analysis.is_some() {
            return;
        }
        if self.grid_key(event, win, cx) {
            cx.stop_propagation();
            cx.notify();
            return;
        }
        match (ctrl, key.key.as_str()) {
            (true, "enter")
                if self.prefs.run_key == usize::from(key.modifiers.shift)
                    && self.pane_visible(dock::Pane::Sql) =>
            {
                self.run_sql(false, win, cx)
            }
            (false, "f9") if self.prefs.run_key == 2 && self.pane_visible(dock::Pane::Sql) => {
                self.run_sql(false, win, cx)
            }
            (false, "f6") => self.toggle_results(win, cx),
            (true, "0") if key.modifiers.shift => self.reset_layout(win, cx),
            (true, "tab") => {
                let ws = &self.sessions[self.current];
                let n = ws.tabs.len();
                self.select_tab(
                    (ws.tab + if key.modifiers.shift { n - 1 } else { 1 }) % n,
                    win,
                    cx,
                )
            }
            (true, "n") => self.add_tab(None, String::new(), win, cx),
            (true, "s") if self.pane_visible(dock::Pane::Sql) => self.save_sql(win, cx),
            (true, "o") => self.open_sql(win, cx),
            (true, "l") => {
                self.maximize = false;
                self.focus_pane(dock::Pane::Explorer, win, cx);
            }
            (true, "w") if self.pane_visible(dock::Pane::Sql) => {
                self.close_tab(self.sessions[self.current].tab, win, cx)
            }
            (false, "f2") if self.pane_visible(dock::Pane::Results) => self.edit_cell(win, cx),
            (false, "f5") => self.refresh(win, cx),
            (true, "c")
                if self
                    .table
                    .as_ref()
                    .is_some_and(|table| table.focus_handle(cx).is_focused(win)) =>
            {
                self.copy_cell(cx)
            }
            _ => return,
        }
        cx.stop_propagation();
        cx.notify();
    }
    fn header(&self, compact: bool, cx: &Context<Self>) -> Div {
        let mut head = bar(cx)
            .h(px(dock::view::HEADER))
            .px_4()
            .gap_2()
            .child(mark())
            .child(
                div()
                    .text_base()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("AnovaDBStudio"),
            );
        if let Some(ws) = self.active() {
            let tools_label = if matches!(ws.db, Database::Local(_)) {
                self.nav("SQLite 工具", "SQLite tools")
            } else {
                self.nav("结构设计", "Schema")
            };
            head = head
                .child(line(cx))
                .child(
                    button(cx, "sidebar", "", |this, win, cx| {
                        this.maximize = false;
                        this.prefs.show_sidebar = !this.prefs.show_sidebar;
                        if this.prefs.show_sidebar {
                            this.focus_pane(dock::Pane::Explorer, win, cx);
                        } else {
                            this.focus.focus(win);
                        }
                    })
                    .icon(IconName::PanelLeft)
                    .tooltip("侧栏"),
                )
                .child(
                    button(
                        cx,
                        "connect",
                        if compact {
                            ""
                        } else {
                            self.nav("新连接", "Connect")
                        },
                        Self::connect_menu,
                    )
                    .icon(IconName::Plus)
                    .tooltip(self.nav("新连接", "Connect"))
                    .outline(),
                )
                .child(
                    button(
                        cx,
                        "tools",
                        if compact { "" } else { tools_label },
                        Self::tools,
                    )
                    .icon(IconName::Settings2)
                    .tooltip(tools_label),
                )
                .child(
                    button(
                        cx,
                        "diagram",
                        if compact {
                            ""
                        } else {
                            self.nav("关系与比较", "Diagram")
                        },
                        Self::analyze,
                    )
                    .icon(IconName::Frame)
                    .tooltip(self.nav("关系与比较", "Diagram and comparison")),
                )
                .child(
                    button(cx, "history", "", Self::show_history)
                        .icon(IconName::BookOpen)
                        .tooltip(self.nav("历史与片段", "History and snippets")),
                )
                .child(
                    button(cx, "layout", "", Self::toggle_split)
                        .icon(if self.prefs.split {
                            IconName::PanelBottom
                        } else {
                            IconName::PanelRight
                        })
                        .tooltip(self.nav("切换分栏", "Toggle split")),
                )
                .child(
                    button(cx, "reset-layout", "", Self::reset_layout)
                        .icon(IconName::Undo)
                        .tooltip(self.nav(
                            "重置停靠布局 · Ctrl+Shift+0",
                            "Reset docking · Ctrl+Shift+0",
                        )),
                )
                .child(
                    button(cx, "maximize", "", Self::toggle_results)
                        .icon(IconName::Maximize)
                        .tooltip(self.nav("最大化或还原结果 · F6", "Toggle results · F6")),
                );
        }
        head.child(div().flex_1())
            .child(
                button(
                    cx,
                    "profiles",
                    self.nav("连接管理", "Profiles"),
                    Self::profiles,
                )
                .outline(),
            )
            .child(
                Button::new("activity")
                    .small()
                    .ghost()
                    .icon(IconName::LayoutDashboard)
                    .tooltip(self.nav("活动", "Activity"))
                    .on_click(cx.listener(|this, _, win, cx| {
                        if this.dialog.is_none() && this.palette.is_none() {
                            this.activity(win, cx);
                        }
                    })),
            )
            .child(
                button(cx, "palette", "", Self::open_palette)
                    .icon(IconName::Search)
                    .tooltip(format!(
                        "{} · {}",
                        self.nav("快速打开", "Quick open"),
                        self.prefs.command_shortcut()
                    )),
            )
            .child(
                button(cx, "theme", "", |this, win, cx| {
                    this.prefs.dark = !cx.theme().is_dark();
                    crate::apply_theme(this.prefs.dark, Some(win), cx);
                })
                .icon(if cx.theme().is_dark() {
                    IconName::Sun
                } else {
                    IconName::Moon
                })
                .tooltip(self.nav("切换主题", "Theme")),
            )
            .child(
                button(cx, "prefs", "", Self::settings)
                    .icon(IconName::Settings)
                    .tooltip(self.nav("偏好设置", "Preferences")),
            )
            .child(
                button(cx, "about", "", Self::about)
                    .icon(IconName::Info)
                    .tooltip(self.nav("快捷键与驱动", "Shortcuts and drivers")),
            )
    }

    pub(super) fn connect_menu(&mut self, win: &mut Window, cx: &mut Context<Self>) {
        if !self.ready() {
            return;
        }
        self.form(
            "新建连接",
            "SQLite 默认以只读方式打开。仅在需要修改数据时选择读写模式。",
            vec![
                Field::Choice(
                    "数据库",
                    vec!["SQLite", "PostgreSQL", "MySQL", "MariaDB"],
                    0,
                ),
                Field::Choice("SQLite 打开方式", vec!["只读", "读写", "新建文件"], 0),
            ],
            ("继续", Form::Choose),
            win,
            cx,
        )
    }

    fn welcome(&self, cx: &Context<Self>) -> impl IntoElement {
        let color = accent(cx);
        let border = cx.theme().border;
        let bg = cx.theme().background;
        let panel = cx.theme().muted.opacity(0.38);
        let mut servers = v_flex().w_full().gap_2();
        for (ix, (name, dialect, tag, tint)) in [
            ("PostgreSQL", Dialect::PostgreSql, "PG", 0x4589cc),
            ("MySQL", Dialect::MySql, "MY", 0xc2903d),
            ("MariaDB", Dialect::MariaDb, "MA", 0x9271ca),
        ]
        .into_iter()
        .enumerate()
        {
            servers = servers.child(
                h_flex()
                    .id(("engine", ix))
                    .w_full()
                    .h(px(58.))
                    .px_3()
                    .gap_3()
                    .rounded_lg()
                    .border_1()
                    .border_color(border)
                    .bg(bg)
                    .hover(move |s| s.border_color(color).bg(panel))
                    .cursor_pointer()
                    .child(
                        h_flex()
                            .justify_center()
                            .size(px(32.))
                            .rounded_md()
                            .bg(Hsla::from(rgb(tint)).opacity(0.13))
                            .text_color(rgb(tint))
                            .text_xs()
                            .font_weight(FontWeight::BOLD)
                            .child(tag),
                    )
                    .child(div().font_weight(FontWeight::MEDIUM).child(name))
                    .child(div().flex_1())
                    .child(Icon::new(IconName::ChevronRight).small())
                    .on_click(
                        cx.listener(move |this, _, win, cx| this.connection_form(dialect, win, cx)),
                    ),
            );
        }
        let local = v_flex()
            .flex_1()
            .h(px(210.))
            .rounded_xl()
            .p_5()
            .gap_3()
            .border_1()
            .border_color(color.opacity(0.3))
            .bg(color.opacity(0.06))
            .child(
                h_flex()
                    .gap_3()
                    .child(Icon::new(IconName::FolderOpen).size_6().text_color(color))
                    .child(
                        div()
                            .text_xl()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("SQLite"),
                    ),
            )
            .child(
                div()
                    .text_color(cx.theme().muted_foreground)
                    .child(self.nav(
                        "可拖入多个 SQLite 库（只读）或 SQL 文件。",
                        "Drop SQLite files (read-only) or SQL scripts here.",
                    )),
            )
            .child(div().flex_1())
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        button(
                            cx,
                            "ro",
                            self.nav("只读打开", "Read only"),
                            |this, w, c| this.open_local(true, false, w, c),
                        )
                        .primary(),
                    )
                    .child(
                        button(
                            cx,
                            "rw",
                            self.nav("读写打开", "Read/write"),
                            |this, w, c| this.open_local(false, false, w, c),
                        )
                        .outline(),
                    )
                    .child(
                        button(cx, "new", self.nav("新建", "New"), |this, w, c| {
                            this.open_local(false, true, w, c)
                        })
                        .icon(IconName::Plus),
                    ),
            );
        let center = v_flex()
            .w(px(792.))
            .gap_5()
            .child(
                div()
                    .text_color(color)
                    .text_xs()
                    .font_weight(FontWeight::BOLD)
                    .child("ANOVADBSTUDIO   /   WORKSPACE"),
            )
            .child(
                div()
                    .text_3xl()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(self.nav("连接数据库", "Connect to a database")),
            )
            .child(
                h_flex().gap_5().items_start().child(local).child(
                    v_flex()
                        .w(px(325.))
                        .gap_2()
                        .child(note(
                            self.nav("远程服务器   ·   TLS / SSH", "Servers   ·   TLS / SSH"),
                            cx,
                        ))
                        .child(servers),
                ),
            )
            .child(
                h_flex()
                    .gap_3()
                    .rounded_lg()
                    .p_4()
                    .bg(panel)
                    .child(
                        Icon::new(IconName::SquareTerminal)
                            .text_color(color)
                            .size_5(),
                    )
                    .child(
                        v_flex()
                            .gap_1()
                            .child(self.nav("试用商店示例库", "Explore a sample store"))
                            .child(note(
                                self.nav(
                                    "包含客户、订单和销售视图，断开连接后自动清理。",
                                    "Temporary customers, orders and sales data.",
                                ),
                                cx,
                            )),
                    )
                    .child(div().flex_1())
                    .child(
                        button(cx, "demo", self.nav("打开示例", "Try sample"), Self::demo)
                            .icon(IconName::ArrowRight)
                            .outline(),
                    ),
            );
        let welcome = div()
            .size_full()
            .flex()
            .justify_center()
            .items_center()
            .child(center);
        let owner = cx.weak_entity();
        context_menu(welcome, move |menu| {
            menu.item(menu_item(&owner, "只读打开 SQLite…", |w, win, cx| {
                w.open_local(true, false, win, cx)
            }))
            .item(menu_item(&owner, "读写打开 SQLite…", |w, win, cx| {
                w.open_local(false, false, win, cx)
            }))
            .item(menu_item(&owner, "新建连接…", Self::connect_menu))
            .separator()
            .item(menu_item(&owner, "连接管理…", Self::profiles))
            .item(menu_item(&owner, "打开示例", Self::demo))
        })
    }

    fn select_session(&mut self, ix: usize, win: &mut Window, cx: &mut Context<Self>) -> bool {
        if !self.can_interact() || !self.ready() || ix >= self.sessions.len() {
            return false;
        }
        self.current = ix;
        self.activate(win, cx);
        self.status = "连接已切换".into();
        self.failure = false;
        true
    }

    pub(super) fn sidebar(&self, ws: &Workspace, cx: &Context<Self>) -> Div {
        let mut connections = v_flex()
            .id("connections")
            .w_full()
            .max_h(px(166.))
            .overflow_y_scroll()
            .track_scroll(&self.session_scroll)
            .px_2()
            .gap_1();
        for (ix, session) in self.sessions.iter().enumerate() {
            let active = self.current == ix;
            let row = h_flex()
                .id(("session", ix))
                .w_full()
                .gap_2()
                .px_2()
                .rounded_md()
                .h(px(39.))
                .flex_shrink_0()
                .when(active, |d| d.bg(accent(cx).opacity(0.1)))
                .hover(|s| s.bg(cx.theme().accent))
                .cursor_pointer()
                .child(
                    div()
                        .size(px(7.))
                        .rounded_full()
                        .bg(if session.transaction {
                            cx.theme().warning
                        } else {
                            accent(cx)
                        }),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_ellipsis()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .child(session.label.clone()),
                )
                .child(note(session.db.name(), cx))
                .on_click(cx.listener(move |this, _, win, cx| {
                    this.select_session(ix, win, cx);
                    cx.notify();
                }));
            let owner = cx.weak_entity();
            let snapshot = Arc::downgrade(&session.schema);
            let menu = context_menu(row, move |menu| {
                let command =
                    |label, run: fn(&mut Workbench, &mut Window, &mut Context<Workbench>)| {
                        let snapshot = snapshot.clone();
                        menu_item(&owner, label, move |this, win, cx| {
                            if this.sessions.get(ix).is_some_and(|ws| {
                                std::sync::Weak::ptr_eq(&snapshot, &Arc::downgrade(&ws.schema))
                            }) && (this.current == ix || this.select_session(ix, win, cx))
                            {
                                run(this, win, cx);
                            }
                        })
                    };
                menu.when(!active, |m| m.item(command("切换到此连接", |_, _, _| {})))
                    .item(command("新建查询", |this, win, cx| {
                        this.add_tab(None, String::new(), win, cx)
                    }))
                    .item(command("打开 SQL 文件…", Self::open_sql))
                    .separator()
                    .item(command("刷新对象目录", Self::refresh))
                    .item(command("连接详情", Self::connection_details))
                    .separator()
                    .item(command("断开连接…", Self::disconnect))
            });
            connections =
                connections.child(div().id(("session-menu", ix)).flex_shrink_0().child(menu));
        }
        v_flex()
            .size_full()
            .border_r_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().muted.opacity(0.24))
            .child(
                h_flex()
                    .px_3()
                    .h(px(40.))
                    .justify_between()
                    .child(note(
                        format!("{}   {}", self.nav("连接", "Sessions"), self.sessions.len()),
                        cx,
                    ))
                    .child(
                        button(cx, "server-info", "", Self::connection_details)
                            .icon(IconName::Info)
                            .tooltip(self.nav("连接详情", "Server information")),
                    )
                    .child(button(
                        cx,
                        "disconnect",
                        self.nav("断开", "Close"),
                        Self::disconnect,
                    )),
            )
            .child(connections)
            .child(
                h_flex()
                    .px_3()
                    .pt_3()
                    .gap_2()
                    .justify_between()
                    .child(note(
                        format!(
                            "对象   {} / {}",
                            self.objects.len(),
                            ws.schema.objects.len()
                        ),
                        cx,
                    ))
                    .child(button(cx, "refresh", "刷新", Self::refresh).tooltip("F5")),
            )
            .child(
                h_flex().w_full().px_3().py_2().child(
                    div()
                        .flex_1()
                        .min_w(px(142.))
                        .child(Input::new(&self.search).small().cleanable(true)),
                ),
            )
            .child(
                div().flex_1().min_h_0().child(
                    uniform_list(
                        "objects",
                        self.objects.len(),
                        cx.processor(Self::render_objects),
                    )
                    .size_full(),
                ),
            )
            .when(self.objects.is_empty(), |d| {
                d.child(div().px_3().pb_3().child(note("暂无匹配对象", cx)))
            })
    }

    fn render_objects(
        &mut self,
        range: Range<usize>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let Some(ws) = self.active() else {
            return vec![];
        };
        let has_peer = self
            .sessions
            .iter()
            .enumerate()
            .any(|(n, s)| n != self.current && s.db.name() == ws.db.name());
        range
            .filter_map(|n| {
                let ix = *self.objects.get(n)?;
                let o = ws.schema.objects.get(ix)?;
                let (label, col) = match o.kind {
                    Kind::Table => ("T", accent(cx)),
                    Kind::View | Kind::MaterializedView => ("V", cx.theme().info),
                    Kind::Index => ("I", cx.theme().warning),
                    Kind::Trigger => ("TR", cx.theme().danger),
                    _ => ("·", cx.theme().muted_foreground),
                };
                let selected = ws
                    .output
                    .table
                    .as_ref()
                    .is_some_and(|req| req.table == o.name && req.namespace == o.namespace);
                let name = if matches!(ws.db, Database::Server(_)) {
                    format!("{}.{}", o.namespace, o.name)
                } else {
                    o.name.clone()
                };
                let owner = cx.weak_entity();
                let snapshot = Arc::downgrade(&ws.schema);
                let can_design = o.kind == Kind::Table && !ws.db.read_only();
                Some(
                    div()
                        .id(("object-menu", ix))
                        .child(context_menu(
                            h_flex()
                                .id(("object", ix))
                                .h(px(34.))
                                .w_full()
                                .pl_3()
                                .pr_1()
                                .gap_1()
                                .when(selected, |d| d.bg(accent(cx).opacity(0.1)))
                                .hover(|s| s.bg(cx.theme().accent))
                                .child(
                                    h_flex()
                                        .id(("open", ix))
                                        .h_full()
                                        .flex_1()
                                        .min_w_0()
                                        .gap_2()
                                        .cursor_pointer()
                                        .child(
                                            div()
                                                .w(px(22.))
                                                .text_xs()
                                                .text_color(col)
                                                .font_weight(FontWeight::BOLD)
                                                .child(label),
                                        )
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .overflow_hidden()
                                                .text_ellipsis()
                                                .whitespace_nowrap()
                                                .child(name),
                                        )
                                        .on_click(cx.listener(move |this, _, win, cx| {
                                            this.open_object(ix, win, cx);
                                            cx.notify();
                                        })),
                                )
                                .when(has_peer, |d| {
                                    d.child(
                                        button(cx, ("sync", ix), "", move |this, win, cx| {
                                            this.sync_form(ix, win, cx)
                                        })
                                        .icon(IconName::ArrowRight)
                                        .tooltip("同步 SQL 预览"),
                                    )
                                })
                                .child(
                                    button(cx, ("detail", ix), "", move |this, win, cx| {
                                        this.definition(ix, win, cx)
                                    })
                                    .icon(IconName::Info)
                                    .tooltip("列、外键和定义"),
                                ),
                            move |menu| {
                                let action = |label: &'static str,
                                              run: fn(
                                    &mut Workbench,
                                    usize,
                                    &mut Window,
                                    &mut Context<Workbench>,
                                )| {
                                    let snapshot = snapshot.clone();
                                    menu_item(&owner, label, move |this, win, cx| {
                                        if this.active().is_some_and(|ws| {
                                            std::sync::Weak::ptr_eq(
                                                &snapshot,
                                                &Arc::downgrade(&ws.schema),
                                            )
                                        }) {
                                            run(this, ix, win, cx);
                                        }
                                    })
                                };
                                menu.item(action("打开", Self::open_object))
                                    .item(action("查看列、外键与 DDL", Self::definition))
                                    .item(action("复制对象名称", |this, ix, _, cx| {
                                        let o = &this.sessions[this.current].schema.objects[ix];
                                        cx.write_to_clipboard(ClipboardItem::new_string(
                                            o.name.clone(),
                                        ));
                                        this.status = "已复制对象名称".into();
                                    }))
                                    .when(can_design, |m| {
                                        m.separator().item(action(
                                            "设计表",
                                            |this, ix, win, cx| {
                                                let o =
                                                    &this.sessions[this.current].schema.objects[ix];
                                                this.open_tools(
                                                    Some((o.namespace.clone(), o.name.clone())),
                                                    win,
                                                    cx,
                                                );
                                            },
                                        ))
                                    })
                                    .when(has_peer, |m| {
                                        m.item(action("预览同步 SQL", Self::sync_form))
                                    })
                            },
                        ))
                        .into_any_element(),
                )
            })
            .collect()
    }
    pub(super) fn results(&self, ws: &Workspace, cx: &Context<Self>) -> Div {
        let mut body = v_flex()
            .size_full()
            .overflow_hidden()
            .border_t_1()
            .border_color(cx.theme().border);
        let (Some(set), Some(table)) = (self.result(), self.table.as_ref()) else {
            let message = if self.busy.is_some() {
                self.status.clone()
            } else if ws.output.summary.is_empty() {
                "运行 SQL 或选择表，结果将显示在这里".into()
            } else {
                ws.output.summary.clone()
            };
            return body.child(bar(cx).child(note("查询结果", cx))).child(
                div()
                    .id("message")
                    .flex_1()
                    .min_h_0()
                    .p_5()
                    .overflow_y_scroll()
                    .text_color(cx.theme().muted_foreground)
                    .child(message),
            );
        };
        let grid = &set.grid;
        let mut tabs = h_flex()
            .id("sets")
            .flex_1()
            .min_w_0()
            .overflow_x_scroll()
            .gap_1();
        for (i, result) in ws.output.sets.iter().enumerate() {
            tabs = tabs.child(
                button(
                    cx,
                    ("set", i),
                    result.name.chars().take(70).collect::<String>(),
                    move |this, w, c| {
                        if !this.ready() {
                            return;
                        }
                        this.sessions[this.current].output.index = i;
                        this.sync_table(w, c);
                    },
                )
                .when(i == ws.output.index, |b| b.outline()),
            );
        }
        let rows = if grid.rows.is_empty() {
            "0 行".into()
        } else {
            format!("{}–{} 行", grid.offset + 1, grid.offset + grid.rows.len())
        };
        let count = grid.total.map(|n| format!("{rows} / {n}")).unwrap_or(rows);
        body = body.child(
            bar(cx)
                .gap_2()
                .child(tabs)
                .when(self.reference.is_some(), |row| {
                    row.child(button(cx, "compare-result", "比较", Self::compare_result).outline())
                        .child(
                            button(cx, "unpin", "", |this, _, _| this.reference = None)
                                .icon(IconName::Close)
                                .tooltip("取消固定"),
                        )
                })
                .when(self.reference.is_none(), |r| {
                    r.child(
                        button(cx, "pin", "固定本页", Self::pin_result)
                            .tooltip("固定当前页以对比其他结果"),
                    )
                })
                .child(note(count, cx))
                .child(
                    button(cx, "prev", "", |this, w, c| this.page(false, w, c))
                        .icon(IconName::ChevronLeft)
                        .disabled(set.previous.is_empty())
                        .tooltip("上一页"),
                )
                .child(
                    button(cx, "next", "", |this, w, c| this.page(true, w, c))
                        .icon(IconName::ChevronRight)
                        .disabled(grid.next.is_none())
                        .tooltip("下一页"),
                ),
        );
        let mut row = h_flex()
            .id("grid-actions")
            .overflow_x_scroll()
            .flex_shrink_0()
            .w_full()
            .h(px(37.))
            .px_2()
            .gap_1()
            .border_b_1()
            .border_color(cx.theme().border);
        if let Some(request) = &ws.output.table {
            row = row
                .child(button(cx, "refresh-table", "重载", |this, w, c| {
                    this.change_table(|_| {}, w, c)
                }))
                .child(button(cx, "filter", "筛选", Self::filter));
            if request.filter.is_some() || ws.output.sqlite_filter.is_some() {
                row =
                    row.child(button(cx, "clear-filter", "清除筛选", Self::clear_filter).outline());
            }
            row = row.child(line(cx));
        }
        row = row
            .child(
                button(cx, "copy", "", |this, _, cx| this.copy_cell(cx))
                    .icon(IconName::Copy)
                    .disabled(self.selection.is_none())
                    .tooltip("复制选区 · Shift+单击扩选"),
            )
            .child(
                button(cx, "export-selection", "导出选区", Self::export_selection)
                    .disabled(self.selection.is_none()),
            )
            .child(
                button(
                    cx,
                    "edit",
                    if grid.read_only.is_none() {
                        "编辑"
                    } else {
                        "查看"
                    },
                    Self::edit_cell,
                )
                .disabled(self.selection.is_none())
                .tooltip("双击或按 F2"),
            );
        if grid.read_only.is_none() {
            row = row
                .child(button(cx, "insert", "新增", Self::insert_row))
                .child(
                    button(cx, "paste-range", "填入选区", Self::paste_selection)
                        .disabled(self.selection.is_none())
                        .tooltip("预览替换选区 · Ctrl+Shift+V"),
                )
                .child(
                    button(cx, "paste", "粘贴", Self::paste_rows).tooltip("从剪贴板预览 TSV 新行"),
                )
                .child(
                    button(cx, "delete-row", "删除", |this, _, cx| {
                        this.delete_row(cx)
                    })
                    .disabled(self.selection.is_none()),
                )
                .child(line(cx));
            if !self.edits.is_empty() {
                row = row
                    .child(button(cx, "discard", "放弃全部", Self::discard_edits))
                    .child(button(cx, "undo", "撤销一行", |this, _, cx| {
                        this.undo_edit(cx)
                    }))
                    .child(
                        button(
                            cx,
                            "save-edits",
                            format!("审阅提交 · {}", self.edits.len()),
                            Self::review,
                        )
                        .primary(),
                    );
            }
        } else if let Some(reason) = &grid.read_only {
            row = row.child(note(reason.chars().take(32).collect::<String>(), cx));
        }
        row = row.child(div().flex_1());
        match &grid.source {
            Source::Table(_) if grid.read_only.is_none() => {
                row = row.child(button(cx, "upload", "导入 JSONL", |this, w, c| {
                    this.remote_preview(None, w, c)
                }))
            }
            Source::Remote { .. } => {
                row = row.child(button(cx, "download", "导出", |this, w, c| {
                    this.form(
                        "导出查询结果",
                        "仅导出保留的完整结果，不会重新执行 SQL。请选择新文件名。",
                        vec![Field::Choice(
                            "格式",
                            vec!["CSV", "TSV", "JSON", "JSONL"],
                            0,
                        )],
                        ("另存", Form::Export),
                        w,
                        c,
                    )
                }))
            }
            Source::Sqlite(_) => row = row.child(button(cx, "export", "导入 / 导出", Self::tools)),
            _ => {}
        }
        body.child(row).child(
            div()
                .flex_1()
                .min_h_0()
                .track_focus(&table.read(cx).delegate().focus)
                .child(Table::new(table).small().bordered(false).stripe(true)),
        )
    }

    fn status_bar(&self, cx: &Context<Self>) -> Div {
        let mut status = h_flex()
            .w_full()
            .px_3()
            .gap_2()
            .h(px(dock::view::STATUS))
            .flex_shrink_0()
            .text_xs()
            .border_t_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().muted.opacity(0.35))
            .text_color(cx.theme().muted_foreground)
            .child(div().size(px(7.)).rounded_full().bg(if self.failure {
                cx.theme().danger
            } else if self.busy.is_some() {
                cx.theme().warning
            } else {
                accent(cx)
            }))
            .child(
                div()
                    .id("status")
                    .flex_1()
                    .min_w_0()
                    .text_ellipsis()
                    .whitespace_nowrap()
                    .overflow_hidden()
                    .cursor_pointer()
                    .when(self.failure, |d| d.text_color(cx.theme().danger))
                    .child(self.status.chars().take(280).collect::<String>())
                    .on_click(cx.listener(|this, _, win, cx| {
                        if this.busy.is_none() && this.toolbox.is_none() && this.analysis.is_none()
                        {
                            this.info("任务详情", this.status.clone(), win, cx);
                        }
                    })),
            );
        if let Some(ws) = self.active() {
            status = status
                .child(line(cx))
                .child(ws.db.name())
                .child(if ws.transaction {
                    "● 手动事务中"
                } else if ws._scratch.is_some() {
                    "临时库 · 读写"
                } else if ws.db.read_only() {
                    "只读"
                } else if matches!(ws.db, Database::Server(_)) {
                    "远程会话"
                } else {
                    "读写"
                })
                .child(line(cx))
                .child(format!("{} s", self.prefs.timeout / 1000));
        }
        status.child(line(cx)).child("UTF-8")
    }
}

impl Render for Workbench {
    fn render(&mut self, win: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !cx.has_active_drag() {
            self.dragging_pane = None;
        }
        let accept_files = self.can_interact() && self.edits.is_empty();
        let mut root = v_flex()
            .size_full()
            .relative()
            .track_focus(&self.focus)
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .text_sm();
        let content = if let Some(page) = self.hub {
            self.hub_view(page, cx).into_any_element()
        } else if let Some(panel) = &self.toolbox {
            panel.clone().into_any_element()
        } else if let Some(view) = &self.analysis {
            view.clone().into_any_element()
        } else {
            root = root.child(self.header(win.viewport_size().width < px(1060.), cx));
            if let Some(ws) = self.active() {
                self.workspace(ws, win, cx)
            } else {
                self.welcome(cx).into_any_element()
            }
        };
        root.child(
            div()
                .flex_1()
                .min_h_0()
                .min_w_0()
                .overflow_hidden()
                .child(content),
        )
        .child(self.status_bar(cx))
        // Above floating panes, but transparent to clicks and internal drags.
        .child(
            div()
                .absolute()
                .inset_0()
                .drag_over::<ExternalPaths>(move |style, _, _, cx| {
                    let color = if accept_files {
                        accent(cx)
                    } else {
                        cx.theme().danger
                    };
                    style.border_2().border_color(color).bg(color.opacity(0.08))
                })
                .on_drop(cx.listener(|this, files: &ExternalPaths, win, cx| {
                    this.open_dropped(files.paths(), win, cx)
                })),
        )
        .when_some(self.palette.clone(), |root, palette| {
            root.child(
                div()
                    .absolute()
                    .inset_0()
                    .occlude()
                    .bg(black().opacity(0.55))
                    .child(palette),
            )
        })
        .when(self.dialog.is_some(), |d| d.child(self.render_form(cx)))
    }
}

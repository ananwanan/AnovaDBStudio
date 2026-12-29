//! Search only open workspace metadata. SQL text and credentials are never indexed.
use super::*;
use gpui::EntityInputHandler;
use std::ops::Range;

#[derive(Clone, Copy)]
enum Target {
    Command(fn(&mut Workbench, &mut Window, &mut Context<Workbench>)),
    Session(usize),
    Tab(usize, usize),
    Object(usize, usize),
    Snippet(&'static str),
    Saved(usize),
}

struct Entry {
    kind: &'static str,
    title: String,
    detail: String,
    search: String,
    target: Target,
}

impl Entry {
    fn new(kind: &'static str, title: &str, detail: &str, aliases: &str, target: Target) -> Self {
        Self {
            kind,
            title: title.to_owned(),
            detail: detail.to_owned(),
            search: format!("{title} {kind} {detail} {aliases}").to_lowercase(),
            target,
        }
    }
}

pub(super) struct Palette {
    owner: WeakEntity<Workbench>,
    input: Entity<InputState>,
    entries: Vec<Entry>,
    matches: Vec<usize>,
    selected: usize,
    scroll: UniformListScrollHandle,
}

impl Workbench {
    pub(super) fn open_palette(&mut self, win: &mut Window, cx: &mut Context<Self>) {
        if self.palette.is_some()
            || self.dialog.is_some()
            || self.analysis.is_some()
            || !self.ready()
        {
            return;
        }
        let owner = cx.weak_entity();
        let entries = self.palette_entries();
        self.palette = Some(cx.new(|cx| {
            let input = cx.new(|cx| {
                InputState::new(win, cx).placeholder("搜索命令、连接、页签、对象或 SQL 片段…")
            });
            cx.subscribe_in(
                &input,
                win,
                |this: &mut Palette, input, ev: &InputEvent, win, cx| match ev {
                    InputEvent::Change => {
                        this.matches = search(&this.entries, &input.read(cx).value());
                        this.selected = 0;
                        if !this.matches.is_empty() {
                            this.scroll.scroll_to_item(0, ScrollStrategy::Top);
                        }
                        cx.notify();
                    }
                    InputEvent::PressEnter { .. } => this.choose(this.selected, win, cx),
                    _ => {}
                },
            )
            .detach();
            input.update(cx, |input, cx| input.focus(win, cx));
            Palette {
                owner,
                input,
                matches: (0..entries.len()).collect(),
                entries,
                selected: 0,
                scroll: UniformListScrollHandle::default(),
            }
        }));
        cx.notify();
    }

    fn palette_entries(&self) -> Vec<Entry> {
        type Command = fn(&mut Workbench, &mut Window, &mut Context<Workbench>);
        let mut items = Vec::new();
        let mut command = |name, shortcut, aliases, action: Command| {
            items.push(Entry::new(
                "命令",
                name,
                shortcut,
                aliases,
                Target::Command(action),
            ));
        };
        if self.active().is_some() {
            command("新建查询", "Ctrl+N", "new sql tab", |w, win, cx| {
                w.add_tab(None, String::new(), win, cx)
            });
            command("打开 SQL 文件", "Ctrl+O", "open file", Self::open_sql);
            command("另存 SQL 文件", "Ctrl+S", "save file", Self::save_sql);
            command("格式化 SQL", "新页签预览", "format", Self::format_sql);
            command("查询历史", "", "history", Self::show_history);
            command("按编号恢复 SQL", "", "restore", Self::history);
            command("保存 SQL 片段", "", "snippet favorite", Self::new_snippet);
            command("切换分栏方向", "", "layout split", Self::toggle_split);
            command(
                "重置停靠布局",
                "Ctrl+Shift+0",
                "reset dock layout",
                Self::reset_layout,
            );
            command("最大化或还原结果区", "F6", "maximize", Self::toggle_results);
            command("结构设计与工具", "", "schema tools", Self::tools);
            command("关系图与结构比较", "", "er diagram compare", Self::analyze);
            command("刷新对象目录", "F5", "refresh", Self::refresh);
            command(
                "连接详情",
                "",
                "version capabilities details",
                Self::connection_details,
            );
        }
        command("只读打开 SQLite", "", "open database", |w, win, cx| {
            w.open_local(true, false, win, cx)
        });
        command("连接 PostgreSQL", "", "postgres", |w, win, cx| {
            w.connection_form(Dialect::PostgreSql, win, cx)
        });
        command("连接 MySQL", "", "", |w, win, cx| {
            w.connection_form(Dialect::MySql, win, cx)
        });
        command("连接 MariaDB", "", "", |w, win, cx| {
            w.connection_form(Dialect::MariaDb, win, cx)
        });
        command("连接管理", "", "profiles connections", Self::profiles);
        command("活动", "", "activity", Self::activity);
        command("SQL 片段", "", "snippet", Self::snippets);
        command("打开示例库", "", "demo", Self::demo);
        command("工作台偏好", "", "settings", Self::settings);
        command(
            "检查签名更新",
            "",
            "signed update upgrade",
            Self::check_update,
        );
        command(
            "导入原版配置",
            "",
            "migrate import webview tauri",
            Self::import_legacy,
        );
        command("关于与快捷键", "", "about shortcuts", Self::about);

        if self.active().is_some() {
            for (i, s) in self.library.items.iter().enumerate() {
                items.push(Entry::new(
                    "片段",
                    &s.name,
                    if s.favorite { "★ 收藏" } else { "本机" },
                    "snippet",
                    Target::Saved(i),
                ));
            }
            for (name, sql) in [
                (
                    "分页查询",
                    "SELECT *\nFROM table_name\nORDER BY id\nLIMIT 50 OFFSET 0;",
                ),
                (
                    "分组统计",
                    "SELECT category, COUNT(*) AS total\nFROM table_name\nGROUP BY category\nORDER BY total DESC;",
                ),
                (
                    "左连接",
                    "SELECT a.id, b.name\nFROM table_a AS a\nLEFT JOIN table_b AS b ON b.id = a.b_id\nLIMIT 50;",
                ),
                (
                    "公共表表达式",
                    "WITH sample AS (\n    SELECT 1 AS id\n)\nSELECT * FROM sample;",
                ),
            ] {
                items.push(Entry::new(
                    "片段",
                    name,
                    "新建 SQL 页签",
                    sql,
                    Target::Snippet(sql),
                ));
            }
        }
        for (s, ws) in self.sessions.iter().enumerate() {
            let label = format!("{} · {}", s + 1, ws.label);
            items.push(Entry::new(
                "连接",
                &label,
                ws.db.name(),
                "connection",
                Target::Session(s),
            ));
            for (i, tab) in ws.tabs.iter().enumerate() {
                items.push(Entry::new(
                    "页签",
                    &tab.title,
                    &label,
                    "tab",
                    Target::Tab(s, i),
                ));
            }
            for (i, obj) in ws.schema.objects.iter().enumerate() {
                let kind = match obj.kind {
                    Kind::Table => "表",
                    Kind::View | Kind::MaterializedView => "视图",
                    Kind::Index => "索引",
                    Kind::Trigger => "触发器",
                    _ => "对象",
                };
                items.push(Entry::new(
                    kind,
                    &format!("{}.{}", obj.namespace, obj.name),
                    &label,
                    &format!("{:?}", obj.kind),
                    Target::Object(s, i),
                ));
            }
        }
        items
    }
}

fn search(entries: &[Entry], query: &str) -> Vec<usize> {
    let normalized = query.trim().to_lowercase();
    let terms = normalized.split_whitespace().collect::<Vec<_>>();
    let mut prefix = Vec::new();
    let mut other = Vec::new();
    for (i, entry) in entries.iter().enumerate() {
        if entry.search.starts_with(&normalized) {
            prefix.push(i);
        } else if terms.iter().all(|term| entry.search.contains(term)) {
            other.push(i);
        }
    }
    prefix.extend(other);
    prefix
}

impl Palette {
    fn choose(&self, row: usize, win: &mut Window, cx: &mut Context<Self>) {
        let Some(&index) = self.matches.get(row) else {
            return;
        };
        let entry = &self.entries[index];
        let palette = cx.entity_id();
        let _ = self.owner.update(cx, |w, cx| {
            if w.palette.as_ref().is_none_or(|p| p.entity_id() != palette) {
                return;
            }
            w.palette = None;
            w.focus.focus(win);
            cx.notify();
            if !w.ready() || w.dialog.is_some() {
                return;
            }
            match entry.target {
                Target::Command(action) => action(w, win, cx),
                Target::Saved(i) => w.use_snippet(i, win, cx),
                Target::Snippet(sql) => w.add_tab(Some(entry.title.clone()), sql.into(), win, cx),
                Target::Session(s) | Target::Object(s, _) | Target::Tab(s, _) => {
                    let Some(ws) = w.sessions.get_mut(s) else {
                        return;
                    };
                    if let Target::Tab(_, ix) = entry.target {
                        if ix >= ws.tabs.len() {
                            return;
                        }
                        ws.switch_tab(ix);
                        w.prefs.reveal(dock::Pane::Sql);
                    }
                    w.current = s;
                    w.activate(win, cx);
                    if let Target::Object(_, ix) = entry.target {
                        w.open_object(ix, win, cx);
                    }
                }
            }
        });
    }

    fn navigate(&mut self, event: &KeyDownEvent, win: &mut Window, cx: &mut Context<Self>) {
        let count = self.matches.len();
        let key = event.keystroke.key.as_str();
        if count == 0
            || !matches!(key, "up" | "down")
            || self
                .input
                .update(cx, |input, cx| input.marked_text_range(win, cx).is_some())
        {
            return;
        }
        self.selected = (self.selected + if key == "up" { count - 1 } else { 1 }) % count;
        self.scroll
            .scroll_to_item(self.selected, ScrollStrategy::Center);
        cx.stop_propagation();
        cx.notify();
    }

    fn rows(
        &mut self,
        range: Range<usize>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        range
            .filter_map(|row| {
                let entry = self.entries.get(*self.matches.get(row)?)?;
                Some(
                    h_flex()
                        .id(("quick-item", row))
                        .w_full()
                        .h(px(38.))
                        .gap_3()
                        .px_3()
                        .rounded_md()
                        .cursor_pointer()
                        .hover(|el| el.bg(cx.theme().list_hover))
                        .when(row == self.selected, |el| el.bg(cx.theme().list_active))
                        .child(
                            div()
                                .w(px(52.))
                                .text_xs()
                                .text_color(super::ui::accent(cx))
                                .child(entry.kind),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .child(entry.title.clone()),
                        )
                        .child(
                            div()
                                .max_w(px(230.))
                                .text_xs()
                                .truncate()
                                .text_color(cx.theme().muted_foreground)
                                .child(entry.detail.clone()),
                        )
                        .on_click(cx.listener(move |this, _, win, cx| this.choose(row, win, cx)))
                        .into_any_element(),
                )
            })
            .collect()
    }
}

impl Render for Palette {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let list = uniform_list("quick-list", self.matches.len(), cx.processor(Self::rows))
            .size_full()
            .track_scroll(self.scroll.clone());
        v_flex()
            .size_full()
            .items_center()
            .justify_center()
            .capture_key_down(cx.listener(Self::navigate))
            .child(
                v_flex()
                    .w(px(650.))
                    .max_h(relative(0.9))
                    .p_3()
                    .gap_2()
                    .rounded_xl()
                    .shadow_xl()
                    .bg(cx.theme().background)
                    .border_1()
                    .border_color(cx.theme().border)
                    .child(Input::new(&self.input))
                    .child(div().h(px(304.)).min_h_0().when_else(
                        self.matches.is_empty(),
                        |el| el.p_3().child("未找到匹配项"),
                        |el| el.child(list),
                    ))
                    .child(
                        h_flex()
                            .justify_between()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(format!("{} 项", self.matches.len()))
                            .child("↑ ↓ 选择     Enter 打开     Esc 关闭"),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::{Entry, Target, search};

    #[test]
    fn prefix_first_and_tokens_match_across_categories_and_connections() {
        let entries = [
            Entry::new(
                "表",
                "public.logs",
                "SQLite 商店",
                "table",
                Target::Object(0, 0),
            ),
            Entry::new("页签", "Logs", "PG 商店", "tab", Target::Tab(1, 0)),
        ];
        assert_eq!(search(&entries, "LOGS"), [1, 0]);
        assert_eq!(search(&entries, "表 商店 logs"), [0]);
        assert_eq!(search(&entries, "  "), [0, 1]);
        assert!(search(&entries, "missing").is_empty());
    }
}

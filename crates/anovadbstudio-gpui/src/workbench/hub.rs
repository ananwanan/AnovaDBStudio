//! Activity and snippets have separate lifetimes. Only an explicit Save writes SQL.
use super::ui::{accent, bar, button};
use super::*;
use gpui_component::{
    Disableable,
    button::{Button, ButtonVariants},
};
use serde::{Deserialize, Serialize};
use std::io::{Read, Write};
use time::OffsetDateTime;

pub(super) const MAX_BYTES: usize = 256 * 1024;

pub(super) fn read_bounded(path: &Path) -> std::io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    std::fs::File::open(path)?
        .take(MAX_BYTES as u64 + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() > MAX_BYTES {
        return Err(std::io::Error::other("Invalid configuration size"));
    }
    Ok(bytes)
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
#[serde(deny_unknown_fields)]
pub(super) struct Snippet {
    pub name: String,
    pub sql: String,
    pub favorite: bool,
}

#[derive(Default)]
pub(super) struct Library {
    pub items: Vec<Snippet>,
    unreadable: bool,
}
impl Library {
    fn path() -> Outcome<PathBuf> {
        Preferences::path()
            .map(|p| p.with_file_name("native-snippets.json"))
            .ok_or_else(|| "无法定位片段存储".into())
    }
    pub(super) fn validate(items: &[Snippet]) -> Outcome<()> {
        if items.len() > 100 {
            return Err("最多保存 100 个片段".into());
        }
        if items.iter().any(|s| {
            s.name.trim().is_empty()
                || s.name.chars().count() > 80
                || s.name.contains(char::is_control)
                || s.sql.trim().is_empty()
                || s.sql.contains('\0')
                || s.sql.chars().count() > 16_384
        }) {
            return Err("名称应为 1 至 80 个字符，SQL 应为 1 至 16,384 个字符".into());
        }
        Ok(())
    }
    fn read(path: &Path) -> Outcome<Vec<Snippet>> {
        let bytes = match read_bounded(path) {
            Ok(data) => data,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(vec![]),
            Err(_) => return Err("无法读取片段文件".into()),
        };
        let items: Vec<Snippet> = serde_json::from_slice(&bytes).map_err(|_| "无效的片段文件")?;
        Self::validate(&items)?;
        Ok(items)
    }
    pub fn load() -> Self {
        match Self::path().and_then(|p| Self::read(&p)) {
            Ok(items) => Self {
                items,
                unreadable: false,
            },
            Err(_) => Self {
                unreadable: true,
                ..Default::default()
            },
        }
    }
    fn replace(&mut self, path: &Path, items: Vec<Snippet>) -> Outcome<()> {
        Self::validate(&items)?;
        let dir = path.parent().ok_or("无效的片段目录")?;
        std::fs::create_dir_all(dir).map_err(|_| "无法创建片段目录")?;
        let _lock = config_lock(path).map_err(|_| "无法锁定片段文件")?;
        if self.unreadable || Self::read(path)? != self.items {
            return Err("片段文件损坏或已被其他窗口修改，请重新加载".into());
        }
        let bytes = serde_json::to_vec(&items).map_err(|_| "无法序列化片段")?;
        if bytes.len() > MAX_BYTES {
            return Err("片段文件超过 256 KiB".into());
        }
        let write = || -> std::io::Result<()> {
            let mut file = tempfile::NamedTempFile::new_in(dir)?;
            file.write_all(&bytes)?;
            file.as_file().sync_all()?;
            file.persist(path)?;
            Ok(())
        };
        write().map_err(|_| "无法保存片段文件")?;
        self.items = items;
        Ok(())
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Summary {
    time: i64,
    ok: bool,
    ms: u64,
    statements: usize,
}
impl Summary {
    pub fn from_report(report: &Report) -> Self {
        Self {
            time: OffsetDateTime::now_utc().unix_timestamp(),
            ok: report.error.is_none(),
            ms: report.elapsed_ms,
            statements: report.statements,
        }
    }
}

pub(super) struct Activity {
    action: &'static str,
    ok: bool,
    ms: u64,
    time: i64,
}

#[derive(PartialEq, Eq, Copy, Clone)]
pub(super) enum Page {
    Activity,
    Snippets,
    History,
}

fn timestamp(unix: i64) -> String {
    OffsetDateTime::from_unix_timestamp(unix)
        .map(|t| {
            format!(
                "{}  {:02}:{:02}:{:02} UTC",
                t.date(),
                t.hour(),
                t.minute(),
                t.second()
            )
        })
        .unwrap_or_else(|_| "—".into())
}

impl Workbench {
    pub(super) fn record_activity(
        &mut self,
        action: &'static str,
        ok: bool,
        ms: u64,
        _: &mut Context<Self>,
    ) {
        if action == "执行 SQL" && self.prefs.history == 0 {
            return;
        }
        self.activity.insert(
            0,
            Activity {
                action,
                ok,
                ms,
                time: OffsetDateTime::now_utc().unix_timestamp(),
            },
        );
        self.activity.truncate(100);
    }
    pub(super) fn update_settings(
        &mut self,
        history: usize,
        run_key: usize,
        language: usize,
        cx: &mut Context<Self>,
    ) {
        self.prefs.history = history;
        self.prefs.run_key = run_key;
        self.prefs.language = language;
        gpui_component::set_locale(if language == 1 { "en" } else { "zh-CN" });
        if history != 2 {
            self.prefs.summaries.clear();
        }
        if history == 0 {
            for ws in &mut self.sessions {
                ws.history.clear();
            }
            self.activity.retain(|a| a.action != "执行 SQL");
        }
        cx.notify();
    }
    pub(super) fn activity(&mut self, win: &mut Window, cx: &mut Context<Self>) {
        self.hub = Some(Page::Activity);
        self.focus.focus(win);
        cx.notify();
    }
    pub(super) fn snippets(&mut self, win: &mut Window, cx: &mut Context<Self>) {
        self.hub = Some(Page::Snippets);
        self.focus.focus(win);
        cx.notify();
    }
    pub(super) fn show_history(&mut self, win: &mut Window, cx: &mut Context<Self>) {
        self.hub = Some(Page::History);
        self.focus.focus(win);
        cx.notify();
    }
    pub(super) fn leave_hub(&mut self, win: &mut Window, cx: &mut Context<Self>) {
        self.hub = None;
        self.focus.focus(win);
        cx.notify();
    }
    pub(super) fn new_snippet(&mut self, win: &mut Window, cx: &mut Context<Self>) {
        let Some(ws) = self.active() else {
            return;
        };
        let (sql, _) = ws.editor().selected_sql(win, cx);
        self.form(
            "保存 SQL 片段",
            "选区或整页会以明文保存在本机。请先移除密码及敏感数据。",
            vec![
                Field::Text("名称", ws.editor().title.clone()),
                Field::Long("SQL", sql),
                Field::Choice("收藏", vec!["普通", "星标"], 0),
            ],
            ("保存片段", Form::SaveSnippet),
            win,
            cx,
        );
    }
    pub(super) fn save_snippet(
        &mut self,
        values: &[String],
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Outcome<()> {
        let mut items = self.library.items.clone();
        items.push(Snippet {
            name: values[0].trim().to_string(),
            sql: values[1].clone(),
            favorite: values[2] == "星标",
        });
        self.library.replace(&Library::path()?, items)?;
        self.status = "片段已保存，可用命令面板按名称搜索".into();
        Ok(())
    }
    fn modify_snippet(&mut self, index: usize, remove: bool) {
        let mut items = self.library.items.clone();
        let Some(item) = items.get_mut(index) else {
            return;
        };
        if remove {
            items.remove(index);
        } else {
            item.favorite = !item.favorite;
        }
        if let Err(error) = Library::path().and_then(|p| self.library.replace(&p, items)) {
            self.error(error);
        }
    }
    pub(super) fn use_snippet(&mut self, index: usize, win: &mut Window, cx: &mut Context<Self>) {
        let Some(item) = self.library.items.get(index) else {
            return;
        };
        self.hub = None;
        self.add_tab(Some(item.name.clone()), item.sql.clone(), win, cx);
    }
    pub(super) fn hub_view(&self, page: Page, cx: &Context<Self>) -> Div {
        let header = bar(cx)
            .h(px(55.))
            .child(
                Button::new("hub-close")
                    .small()
                    .outline()
                    .label("返回 · Esc")
                    .on_click(cx.listener(|this, _, win, cx| this.leave_hub(win, cx))),
            )
            .child(
                button(cx, "hub-activity", "活动", Self::activity)
                    .when(page == Page::Activity, |b| b.primary()),
            )
            .child(
                button(cx, "hub-history", "查询历史", Self::show_history)
                    .when(page == Page::History, |b| b.primary()),
            )
            .child(
                button(cx, "hub-library", "SQL 片段", Self::snippets)
                    .when(page == Page::Snippets, |b| b.primary()),
            )
            .child(div().flex_1())
            .child(button(cx, "hub-prefs", "偏好设置", Self::settings));
        let mut body = v_flex()
            .id("hub-body")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .p_6()
            .gap_2();
        let section = |title: &'static str| {
            div()
                .mt_3()
                .mb_1()
                .text_base()
                .text_color(accent(cx))
                .font_weight(FontWeight::SEMIBOLD)
                .child(title)
        };
        let row = || {
            h_flex()
                .flex_shrink_0()
                .gap_3()
                .px_3()
                .py_2()
                .rounded_md()
                .bg(cx.theme().muted.opacity(0.36))
        };
        let label = |s: String| div().flex_1().min_w_0().truncate().child(s);
        let hint = |s: String| {
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(s)
        };
        let status = |ok: bool| {
            div()
                .text_color(if ok { accent(cx) } else { cx.theme().danger })
                .child(if ok { "完成" } else { "失败或取消" })
        };
        match page {
            Page::Activity => {
                body = body
                    .child(
                        row()
                            .child(label(format!(
                                "AnovaDBStudio · GPUI {}",
                                env!("CARGO_PKG_VERSION")
                            )))
                            .child(
                                button(cx, "activity-import", "导入原版配置", Self::import_legacy)
                                    .outline(),
                            )
                            .child(
                                button(cx, "activity-update", "检查签名更新", Self::check_update)
                                    .outline(),
                            ),
                    )
                    .child(section("当前连接"));
                if self.sessions.is_empty() {
                    body = body.child("暂无打开的连接");
                }
                for (i, ws) in self.sessions.iter().enumerate() {
                    let state = match &ws.db {
                        Database::Server(db) if !db.is_connected() => "已断开",
                        _ if ws.transaction => "手动事务中",
                        _ if ws.db.read_only() => "只读",
                        _ => "已打开",
                    };
                    let dirty = ws.tabs.iter().filter(|t| t.dirty(cx)).count();
                    body = body.child(
                        row()
                            .child(ws.db.name())
                            .child(label(ws.label.clone()))
                            .child(state)
                            .child(hint(format!(
                                "{} 个对象  ·  {} 个页签  ·  {dirty} 未保存  ·  {} 组结果",
                                ws.schema.objects.len(),
                                ws.tabs.len(),
                                ws.output.sets.len()
                            )))
                            .child(
                                button(cx, ("activate", i), "切换", move |this, win, cx| {
                                    if this.ready() {
                                        this.hub = None;
                                        this.current = i;
                                        this.activate(win, cx);
                                    }
                                })
                                .outline(),
                            ),
                    );
                }
                body = body.child(section("本次会话 · 最近 100 项任务"));
                if let Some(name) = self.busy {
                    body = body.child(row().child(label(format!("{name} · 进行中"))).when(
                        self.cancel.is_some(),
                        |r| {
                            r.child(
                                Button::new("hub-cancel")
                                    .small()
                                    .danger()
                                    .label("请求取消")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.cancel_job();
                                        cx.notify();
                                    })),
                            )
                        },
                    ));
                }
                for item in &self.activity {
                    body = body.child(
                        row()
                            .child(hint(timestamp(item.time)))
                            .child(label(item.action.into()))
                            .child(format!("{} ms", item.ms))
                            .child(status(item.ok)),
                    );
                }
            }
            Page::History => {
                body = body.child(section("当前连接 · 最近 40 次执行")).child(hint(
                    match self.prefs.history {
                        0 => "已停用历史记录",
                        2 => "退出时只保存最近 100 条匿名摘要，SQL 仅在当前连接可恢复",
                        _ => "仅本次会话保存 SQL，断开后清除",
                    }
                    .into(),
                ));
                if let Some(ws) = self.active() {
                    for (i, (summary, sql)) in ws.history.iter().enumerate() {
                        body = body.child(
                            row()
                                .child(label(sql.chars().take(160).collect()))
                                .child(label(summary.chars().take(100).collect()))
                                .child(
                                    button(cx, ("recall", i), "新建页签", move |this, w, c| {
                                        this.hub = None;
                                        if let Err(e) =
                                            this.restore_history(&(i + 1).to_string(), w, c)
                                        {
                                            this.error(e);
                                        }
                                    })
                                    .outline(),
                                ),
                        );
                    }
                }
                if !self.prefs.summaries.is_empty() {
                    body = body.child(section("本机执行摘要 · 所有连接"));
                    for item in &self.prefs.summaries {
                        body = body.child(
                            row()
                                .child(hint(timestamp(item.time)))
                                .child(label(format!("{} 条语句", item.statements)))
                                .child(format!("{} ms", item.ms))
                                .child(status(item.ok)),
                        );
                    }
                }
                body = body.child(button(
                    cx,
                    "clear-history",
                    "清空所有连接的历史和摘要",
                    |this, win, cx| {
                        this.confirm(
                            "清空查询历史",
                            "所有连接的会话历史和本机摘要都将清除，已保存的片段会保留。",
                            "清空",
                            |this, _, _| {
                                for ws in &mut this.sessions {
                                    ws.history.clear();
                                }
                                this.prefs.summaries.clear();
                                this.activity.retain(|a| a.action != "执行 SQL");
                                if this.prefs.save().is_err() {
                                    this.error("本地历史文件清理失败");
                                }
                            },
                            win,
                            cx,
                        )
                    },
                ));
            }
            Page::Snippets => {
                body = body.child(section("我的 SQL 片段")).child(
                    h_flex()
                        .gap_2()
                        .child(
                            button(cx, "new-snippet", "保存编辑器选区或整页", Self::new_snippet)
                                .primary()
                                .disabled(self.active().is_none()),
                        )
                        .child(button(
                            cx,
                            "reload-snippets",
                            "重新加载",
                            |this, _, _| this.library = Library::load(),
                        ))
                        .child(hint("只保存主动添加的内容 · 可在命令面板搜索名称".into())),
                );
                if self.library.unreadable {
                    body = body.child("片段文件读取失败，已阻止覆盖。");
                }
                for (i, s) in self
                    .library
                    .items
                    .iter()
                    .enumerate()
                    .filter(|(_, s)| s.favorite)
                    .chain(
                        self.library
                            .items
                            .iter()
                            .enumerate()
                            .filter(|(_, s)| !s.favorite),
                    )
                {
                    body = body.child(
                        row()
                            .child(button(
                                cx,
                                ("favorite", i),
                                if s.favorite { "★" } else { "☆" },
                                move |this, _, _| this.modify_snippet(i, false),
                            ))
                            .child(label(s.name.clone()))
                            .child(label(s.sql.chars().take(120).collect()))
                            .child(
                                button(
                                    cx,
                                    ("paste-snippet", i),
                                    "新建页签",
                                    move |this, w, c| this.use_snippet(i, w, c),
                                )
                                .outline()
                                .disabled(self.active().is_none()),
                            )
                            .child(button(
                                cx,
                                ("remove-snippet", i),
                                "删除",
                                move |this, w, c| {
                                    this.confirm(
                                        "删除片段",
                                        format!("将从本机移除 “{}”", this.library.items[i].name),
                                        "删除",
                                        move |this, _, _| this.modify_snippet(i, true),
                                        w,
                                        c,
                                    );
                                },
                            )),
                    );
                }
            }
        }
        v_flex().size_full().child(header).child(body)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[::core::prelude::v1::test]
    fn bad_or_changed_snippets_are_never_overwritten() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("snippets.json");
        let item = Snippet {
            name: "统计".into(),
            sql: "SELECT 1".into(),
            favorite: true,
        };
        let mut library = Library::default();
        library.replace(&path, vec![item.clone()]).unwrap();
        assert_eq!(Library::read(&path).unwrap(), vec![item.clone()]);
        assert!(Library::default().replace(&path, vec![]).is_err());
        assert!(library.replace(&path, vec![item; 101]).is_err());
        std::fs::write(&path, b"bad").unwrap();
        assert!(library.replace(&path, vec![]).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), b"bad");
        std::fs::write(&path, vec![0; MAX_BYTES + 1]).unwrap();
        assert!(Library::read(&path).is_err());
    }
    #[::core::prelude::v1::test]
    fn summaries_never_serialize_errors_or_sql() {
        let report = Report {
            statements: 2,
            error_offset: Some(19),
            sets: vec![],
            message: "SELECT private".into(),
            error: Some("path".into()),
            transaction_open: true,
            elapsed_ms: 73,
        };
        let v = serde_json::to_value(Summary::from_report(&report)).unwrap();
        assert_eq!(v.as_object().unwrap().len(), 4);
        assert_eq!(v["ok"], false);
        assert_eq!(v["statements"], 2);
        assert_eq!(v["ms"], 73);
        assert!(v["time"].is_number());
    }
}

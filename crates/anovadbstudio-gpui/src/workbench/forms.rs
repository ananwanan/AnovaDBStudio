mod connections;
mod designer;
pub(super) mod profiles;

use super::*;
use anovadbstudio_core::ConnectionConfig;
use anovadbstudio_query::ExportFormat;
use anovadbstudio_ssh::{SshAuthentication, SshConfig};
use gpui_component::button::{Button, ButtonVariants};
use zeroize::Zeroizing;

pub(super) enum Field {
    Text(&'static str, String),
    Secret(&'static str),
    Long(&'static str, String),
    Choice(&'static str, Vec<&'static str>, usize),
    File(&'static str),
}
pub(super) enum Form {
    Confirm(Action),
    Info,
    Choose,
    Connect(Dialect, Option<Box<profiles::Profile>>),
    Profiles(Vec<profiles::Profile>),
    LocalProfile(PathBuf, Option<Box<profiles::Profile>>),
    SelectionExport,
    SaveSnippet,
    ChooseDesign(Option<(String, String)>),
    Design(&'static str),
    Settings,
    Filter(String),
    Modify(usize, usize),
    Insert,
    Schema,
    Export,
    History,
    Sync(usize),
}

struct Entry {
    label: &'static str,
    input: Entity<InputState>,
    kind: Field,
    selected: Option<PathBuf>,
}
pub(super) struct Dialog {
    title: String,
    content: Option<SharedString>,
    fields: Vec<Entry>,
    submit: &'static str,
    form: Form,
    notice: Option<String>,
    previous: Option<Box<Dialog>>,
}

impl Dialog {
    fn choice(&self, ix: usize) -> usize {
        match self.fields[ix].kind {
            Field::Choice(_, _, n) => n,
            _ => 0,
        }
    }

    fn values(&self, cx: &App, include_secrets: bool) -> Zeroizing<Vec<String>> {
        Zeroizing::new(
            self.fields
                .iter()
                .map(|entry| match &entry.kind {
                    Field::Choice(_, choices, n) => choices[*n].to_owned(),
                    Field::Secret(_) if !include_secrets => String::new(),
                    _ => entry.input.read(cx).value().to_string(),
                })
                .collect(),
        )
    }
}

impl Entry {
    fn new(kind: Field, window: &mut Window, cx: &mut Context<Workbench>) -> Self {
        let (label, default) = match &kind {
            Field::Text(label, v) | Field::Long(label, v) => (*label, v.clone()),
            Field::Secret(label) | Field::Choice(label, ..) | Field::File(label) => {
                (*label, String::new())
            }
        };
        let input = cx.new(|cx| {
            let i = InputState::new(window, cx)
                .masked(matches!(kind, Field::Secret(_)))
                .default_value(default);
            if matches!(kind, Field::Long(..)) {
                i.multi_line(true).rows(7)
            } else {
                i
            }
        });
        Entry {
            label,
            input,
            kind,
            selected: None,
        }
    }
}

impl Workbench {
    pub(super) fn form(
        &mut self,
        title: impl Into<String>,
        description: impl Into<String>,
        fields: Vec<Field>,
        (submit, form): (&'static str, Form),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let fields: Vec<_> = fields
            .into_iter()
            .map(|kind| Entry::new(kind, window, cx))
            .collect();
        if matches!(
            form,
            Form::Profiles(_) | Form::LocalProfile(..) | Form::Connect(..)
        ) {
            for entry in &fields {
                cx.subscribe(&entry.input, |this, _, event: &InputEvent, cx| {
                    if matches!(event, InputEvent::Change)
                        && let Some(d) = this.dialog.as_mut()
                    {
                        let refresh =
                            d.notice.take().is_some() || matches!(d.form, Form::Profiles(_));
                        if refresh {
                            cx.notify();
                        }
                    }
                })
                .detach();
            }
        }
        let description = description.into();
        let content = (!description.is_empty()).then(|| SharedString::from(description));
        self.dialog = Some(Dialog {
            title: title.into(),
            content,
            fields,
            submit,
            form,
            notice: None,
            previous: None,
        });
        self.failure = false;
        self.focus.focus(window);
        if let Some(entry) = self.dialog.as_ref().and_then(|d| d.fields.first())
            && !matches!(entry.kind, Field::Choice(..))
        {
            entry.input.update(cx, |input, cx| input.focus(window, cx));
        }
        cx.notify();
    }

    pub(super) fn confirm(
        &mut self,
        title: &str,
        description: impl Into<String>,
        submit: &'static str,
        action: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>) + 'static,
        win: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.form(
            title,
            description,
            vec![],
            (submit, Form::Confirm(Box::new(action))),
            win,
            cx,
        )
    }
    pub(super) fn info(
        &mut self,
        title: &str,
        description: impl Into<String>,
        win: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.form(title, description, vec![], ("关闭", Form::Info), win, cx)
    }

    pub(super) fn dismiss(&mut self, win: &mut Window, cx: &mut Context<Self>) {
        if self.busy.is_some() {
            return;
        }
        let Some(dialog) = self.dialog.take() else {
            return;
        };
        self.dialog = dialog.previous.map(|d| *d);
        let grid = matches!(dialog.form, Form::Modify(..) | Form::Insert);
        if grid {
            self.focus_grid(win, cx);
        } else {
            self.focus.focus(win);
        }
        cx.notify();
    }

    pub(super) fn submit_form(&mut self, win: &mut Window, cx: &mut Context<Self>) {
        if self.busy.is_some() {
            return;
        }
        let Some(dialog) = self.dialog.take() else {
            return;
        };
        let mut values = dialog.values(cx, true);
        let grid = matches!(dialog.form, Form::Modify(..) | Form::Insert);
        let retry = matches!(
            dialog.form,
            Form::Design(..) | Form::Schema | Form::Connect(..) | Form::LocalProfile(..)
        );
        self.focus.focus(win);
        let result = match dialog.form {
            Form::Confirm(action) => {
                action(self, win, cx);
                cx.notify();
                return;
            }
            Form::Info | Form::Profiles(_) => Ok(()),
            Form::SelectionExport => self.save_selection(&values[0], win, cx),
            Form::SaveSnippet => self.save_snippet(&values, win, cx),
            Form::LocalProfile(ref path, _) => {
                self.open_profile_file(path.clone(), &values, win, cx);
                Ok(())
            }
            Form::ChooseDesign(ref target) => {
                self.design_fields(&values[0], target.as_ref(), win, cx)
            }
            Form::Design(kind) => self.design_preview(kind, &values, win, cx),
            Form::History => self.restore_history(&values[0], win, cx),
            Form::Sync(ix) => self.preview_sync(ix, &values, win, cx),
            Form::Choose => {
                match values[0].as_str() {
                    "SQLite" => {
                        self.open_local(values[1] == "只读", values[1] == "新建文件", win, cx)
                    }
                    "PostgreSQL" => self.connection_form(Dialect::PostgreSql, win, cx),
                    "MySQL" => self.connection_form(Dialect::MySql, win, cx),
                    _ => self.connection_form(Dialect::MariaDb, win, cx),
                }
                Ok(())
            }
            Form::Connect(dialect, _) => {
                connections::request(dialect, &dialog, &mut values).map(|request| {
                    let label = if values[0].trim().is_empty() {
                        format!("{} @ {}", request.config.database, request.config.host)
                    } else {
                        values[0].trim().to_owned()
                    };
                    self.connect(
                        move || {
                            Ok((
                                Database::Server(Arc::new(Remote::connect(request)?)),
                                label,
                                None,
                            ))
                        },
                        win,
                        cx,
                    );
                })
            }
            Form::Settings => match values[0].parse::<u64>() {
                Ok(s @ 1..=300) => {
                    self.prefs.timeout = s * 1000;
                    self.prefs.capture = values[1] == "完整快照";
                    self.prefs.command_key = dialog.choice(5);
                    self.update_settings(dialog.choice(2), dialog.choice(3), dialog.choice(4), cx);
                    self.status = "偏好已更新".into();
                    self.prefs
                        .save()
                        .map_err(|_| "已应用设置，但写入偏好文件失败".to_owned())
                }
                _ => Err("超时应为 1 至 300 秒的整数".into()),
            },
            Form::Filter(ref column) if values.len() == 3 => {
                self.sqlite_filter(column.clone(), &values, win, cx)
            }
            Form::Filter(ref column) => {
                let filter = match values[0].as_str() {
                    "清除" => None,
                    op => Some(BrowseFilter {
                        column: column.clone(),
                        value: (op == "等于").then(|| values[1].clone()),
                    }),
                };
                self.change_table(move |request| request.filter = filter, win, cx);
                Ok(())
            }
            Form::Modify(r, c) => self.stage_cell(r, c, &values[0], &values[1], cx),
            Form::Insert => self.stage_insert(&values[0], cx),
            Form::Schema => {
                self.remote_preview(Some(values[0].clone()), win, cx);
                Ok(())
            }
            Form::Export => {
                self.remote_export(&values[0], win, cx);
                Ok(())
            }
        };
        if let Err(error) = result {
            self.dialog = Some(dialog);
            self.error(error);
        } else if retry && (self.busy.is_some() || self.failure) {
            self.dialog = Some(dialog);
        } else if grid {
            self.focus_grid(win, cx);
        }
        cx.notify();
    }

    pub(super) fn render_form(&self, cx: &Context<Self>) -> impl IntoElement {
        let Some(d) = self.dialog.as_ref() else {
            return div();
        };
        let mut body = v_flex().w_full().gap_3().p_5();
        if let Some(content) = &d.content {
            body = body.child(
                div()
                    .w_full()
                    .id("review-text")
                    .max_h(px(300.))
                    .overflow_y_scroll()
                    .bg(cx.theme().muted)
                    .rounded_md()
                    .p_3()
                    .child(content.clone()),
            );
        }
        for (ix, entry) in d.fields.iter().enumerate() {
            if matches!(d.form, Form::Connect(..)) && !connections::visible(d, ix) {
                continue;
            }
            let mut row = h_flex().w_full().flex_wrap().gap_2().child(
                div()
                    .w(px(136.))
                    .flex_shrink_0()
                    .text_color(cx.theme().muted_foreground)
                    .child(entry.label),
            );
            match &entry.kind {
                Field::Choice(_, choices, current) => {
                    for (index, label) in choices.iter().enumerate() {
                        row = row.child(
                            Button::new(("opt", ix * 100 + index))
                                .small()
                                .label(*label)
                                .when_else(*current == index, |b| b.primary(), |b| b.outline())
                                .on_click(cx.listener(move |this, _, win, cx| {
                                    if let Some(d) = this.dialog.as_mut()
                                        && let Field::Choice(_, _, selected) =
                                            &mut d.fields[ix].kind
                                        && *selected != index
                                    {
                                        *selected = index;
                                        d.notice = None;
                                        if matches!(d.form, Form::Connect(..)) {
                                            connections::selection_changed(d, ix, index, win, cx);
                                        }
                                        cx.notify();
                                    }
                                })),
                        );
                    }
                }
                Field::File(_) => row = row.child(self.ssh_file(ix, entry, cx)),
                kind => {
                    row = row.child(
                        div().min_w_0().flex_1().child(
                            Input::new(&entry.input)
                                .small()
                                .when(matches!(kind, Field::Long(..)), |i| i.h(px(155.)))
                                .when(matches!(kind, Field::Secret(_)), |i| i.mask_toggle()),
                        ),
                    );
                }
            }
            body = body.child(row);
        }
        if let Form::Profiles(items) = &d.form {
            let search = d
                .fields
                .first()
                .map(|e| e.input.read(cx).value().trim().to_lowercase())
                .unwrap_or_default();
            body = body.child(self.profile_list(items, &search, cx));
        }
        let mut footer = h_flex()
            .p_4()
            .border_t_1()
            .border_color(cx.theme().border)
            .gap_2()
            .justify_end();
        if matches!(
            d.form,
            Form::Connect(..) | Form::LocalProfile(..) | Form::Choose | Form::Profiles(_)
        ) {
            footer = footer.child(self.connection_actions(d, cx));
        } else if let Form::Design(kind) = d.form {
            footer = footer.child(self.designer_actions(kind, d, cx));
        } else if matches!(d.form, Form::Settings) {
            footer = footer
                .child(
                    Button::new("import-legacy")
                        .small()
                        .ghost()
                        .label("导入原版配置")
                        .on_click(cx.listener(|this, _, win, cx| {
                            this.dismiss(win, cx);
                            this.import_legacy(win, cx);
                        })),
                )
                .child(
                    Button::new("check-update")
                        .small()
                        .ghost()
                        .label("检查签名更新")
                        .on_click(cx.listener(|this, _, win, cx| {
                            this.dismiss(win, cx);
                            this.check_update(win, cx);
                        })),
                );
        } else if let Some(content) = d.content.clone() {
            footer = footer.child(
                Button::new("copy-detail")
                    .small()
                    .ghost()
                    .icon(IconName::Copy)
                    .label("复制内容")
                    .on_click(move |_, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(content.to_string()))
                    }),
            );
        }
        footer = footer.child(div().flex_1());
        if !matches!(d.form, Form::Info | Form::Profiles(_)) {
            footer = footer.child(
                Button::new("dismiss")
                    .small()
                    .outline()
                    .label("取消")
                    .on_click(cx.listener(|this, _, win, cx| this.dismiss(win, cx))),
            );
        }
        footer = footer.child(
            Button::new("submit")
                .small()
                .primary()
                .label(d.submit)
                .on_click(cx.listener(|this, _, win, cx| this.submit_form(win, cx))),
        );
        div()
            .absolute()
            .inset_0()
            .occlude()
            .bg(black().opacity(0.54))
            .flex()
            .items_center()
            .justify_center()
            .child(
                v_flex()
                    .w(px(780.))
                    .max_h(relative(0.89))
                    .rounded_xl()
                    .shadow_xl()
                    .border_1()
                    .border_color(cx.theme().border)
                    .bg(cx.theme().background)
                    .child(
                        h_flex()
                            .px_5()
                            .h(px(54.))
                            .flex_shrink_0()
                            .border_b_1()
                            .border_color(cx.theme().border)
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_base()
                            .child(d.title.clone()),
                    )
                    .child(
                        div()
                            .id("dialog-scroll")
                            .min_h_0()
                            .overflow_y_scroll()
                            .child(body),
                    )
                    .when(self.failure, |v| {
                        v.child(
                            div()
                                .px_5()
                                .pb_2()
                                .text_color(cx.theme().danger)
                                .child(self.status.clone()),
                        )
                    })
                    .when(!self.failure, |v| {
                        v.when_some(d.notice.clone(), |v, note| {
                            v.child(
                                div()
                                    .px_5()
                                    .pb_2()
                                    .text_color(cx.theme().success)
                                    .child(note),
                            )
                        })
                    })
                    .child(footer.flex_shrink_0()),
            )
            .when(self.busy.is_some(), |el| {
                el.child(
                    div()
                        .absolute()
                        .inset_0()
                        .occlude()
                        .bg(black().opacity(0.45))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(
                            div()
                                .p_4()
                                .rounded_lg()
                                .bg(cx.theme().background)
                                .child(self.status.clone()),
                        ),
                )
            })
    }

    pub(super) fn settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let message = "完整快照在原始执行期间占用临时磁盘。匿名摘要不含 SQL、连接地址或结果内容。导航语言仅影响主导航。";
        self.form(
            "工作台偏好",
            message,
            vec![
                Field::Text("超时（秒）", self.prefs.timeout.div_ceil(1000).to_string()),
                Field::Choice(
                    "SQLite 查询",
                    vec!["仅预览", "完整快照"],
                    usize::from(self.prefs.capture),
                ),
                Field::Choice(
                    "执行历史",
                    vec!["停用", "仅本次会话", "保存匿名摘要"],
                    self.prefs.history,
                ),
                Field::Choice(
                    "执行 SQL 快捷键",
                    vec!["Ctrl+Enter", "Ctrl+Shift+Enter", "F9"],
                    self.prefs.run_key,
                ),
                Field::Choice(
                    "导航语言 / Navigation",
                    vec!["简体中文", "English"],
                    self.prefs.language,
                ),
                Field::Choice(
                    "命令面板快捷键",
                    vec!["Ctrl+P / Ctrl+Shift+P", "Ctrl+K", "禁用"],
                    self.prefs.command_key,
                ),
            ],
            ("应用", Form::Settings),
            window,
            cx,
        )
    }

    pub(super) fn tools(&mut self, win: &mut Window, cx: &mut Context<Self>) {
        self.open_tools(None, win, cx);
    }

    pub(super) fn open_tools(
        &mut self,
        target: Option<(String, String)>,
        win: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.ready() {
            return;
        }
        let Some(ws) = self.active() else { return };
        if ws.transaction {
            self.error("请先在 SQL 页签中提交或回滚手动事务");
            return;
        }
        match &ws.db {
            Database::Local(db) => {
                let design = target.is_some();
                let table = target
                    .map(|(_, name)| name)
                    .or_else(|| ws.output.table.as_ref().map(|req| req.table.clone()));
                let result_id = self.result().and_then(|set| match &set.grid.source {
                    Source::Sqlite(info) if table.is_none() => Some(info.id.clone()),
                    _ => None,
                });
                let panel = cx.new(|cx| {
                    let panel =
                        Toolbox::new(db.worker.clone(), db.read_only, table, result_id, win, cx);
                    if design {
                        panel
                            .with_context(ws.label.clone(), None, None)
                            .with_designer()
                    } else {
                        panel.with_context(
                            ws.label.clone(),
                            ws.output.table.clone(),
                            ws.output.sqlite_filter.clone(),
                        )
                    }
                });
                cx.subscribe_in(&panel, win, |this, _, event: &ToolboxEvent, win, cx| {
                    match event {
                        ToolboxEvent::Activity {
                            action,
                            success,
                            elapsed_ms,
                        } => this.record_activity(action, *success, *elapsed_ms, cx),
                        ToolboxEvent::OpenRestored(path) => {
                            this.toolbox = None;
                            this.open_restored(path.clone(), win, cx);
                        }
                        ToolboxEvent::Close => {
                            this.toolbox = None;
                            this.refresh(win, cx);
                            this.focus.focus(win);
                        }
                        ToolboxEvent::Changed => {
                            this.sessions[this.current].reset_results();
                            this.sessions[this.current].prepare_for_query();
                            this.sync_table(win, cx);
                        }
                    }
                    cx.notify();
                })
                .detach();
                self.toolbox = Some(panel);
            }
            Database::Server(_) => {
                if let Some((namespace, table)) = target {
                    self.design_object(namespace, table, win, cx);
                } else {
                    self.design_menu(win, cx)
                }
            }
        }
    }

    pub(super) fn remote_preview(
        &mut self,
        json: Option<String>,
        win: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.ready() {
            return;
        }
        if json.is_some() {
            self.remote_preview_file(json, None, win, cx);
        } else {
            self.pick_file(
                rfd::AsyncFileDialog::new().add_filter("JSON Lines", &["jsonl"]),
                false,
                |this, path, win, cx| this.remote_preview_file(None, Some(path), win, cx),
                win,
                cx,
            );
        }
    }

    fn remote_preview_file(
        &mut self,
        json: Option<String>,
        path: Option<PathBuf>,
        win: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.ready() {
            return;
        }
        let Some(ws) = self.active() else { return };
        let Database::Server(db) = ws.db.clone() else {
            return;
        };
        let import = if json.is_none() {
            let Some(req) = ws.output.table.clone() else {
                return;
            };
            let Some(path) = path else {
                return;
            };
            Some((req, path))
        } else {
            None
        };
        let worker = db.clone();
        self.task(
            "生成预览",
            move || match (json, import) {
                (Some(json), _) => worker.preview_schema(json),
                (None, Some((req, path))) => worker.preview_import(req, path),
                _ => Err("未选择文件".into()),
            },
            move |this, preview: remote::Preview, win, cx| {
                let previous = this.dialog.take();
                this.confirm(
                    "核对变更并确认已备份",
                    preview.description.clone(),
                    "应用变更",
                    move |this, win, cx| {
                        this.task(
                            "应用变更",
                            move || db.apply(preview),
                            |this, msg, win, cx| {
                                this.sessions[this.current].reset_results();
                                this.sessions[this.current].prepare_for_query();
                                this.sessions[this.current].output.summary = msg;
                                this.sync_table(win, cx);
                                this.refresh(win, cx);
                            },
                            win,
                            cx,
                        );
                    },
                    win,
                    cx,
                );
                if let Some(dialog) = this.dialog.as_mut() {
                    dialog.previous = previous.map(Box::new);
                }
            },
            win,
            cx,
        );
    }

    fn remote_export(&mut self, format: &str, win: &mut Window, cx: &mut Context<Self>) {
        let Some(Database::Server(db)) = self.active().map(|ws| ws.db.clone()) else {
            return;
        };
        let Some(Source::Remote { job, set }) = self.result().map(|set| set.grid.source.clone())
        else {
            return;
        };
        let format = match format {
            "CSV" => ExportFormat::Csv,
            "TSV" => ExportFormat::Tsv,
            "JSON" => ExportFormat::Json,
            _ => ExportFormat::JsonLines,
        };
        self.pick_file(
            rfd::AsyncFileDialog::new().set_file_name(format!("result.{}", format.extension())),
            true,
            move |this, path, win, cx| {
                this.task(
                    "导出结果",
                    move || db.export(&job, set, format, path),
                    |this, msg, _, _| this.status = msg,
                    win,
                    cx,
                );
            },
            win,
            cx,
        )
    }
}

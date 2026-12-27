//! Native SQLite schema, transfer, backup and maintenance panel.
mod constraints;
mod designer;
#[cfg(test)]
mod tests;
mod transfer;
mod work;

use std::{
    path::PathBuf,
    sync::{Arc, atomic::Ordering},
    time::{Duration, Instant},
};

use anovadbstudio_driver_sqlite::{
    tools::{Maintenance, ToolRequest},
    worker::ConnectionWorker,
};
use gpui::{prelude::*, *};
use gpui_component::{
    ActiveTheme, Disableable, Sizable,
    button::{Button, ButtonVariants},
    h_flex,
    input::{Input, InputState},
    v_flex,
};

use self::{
    designer::Designer,
    transfer::Transfer,
    work::{Progress, Report, Review, Work},
};
use crate::model::Outcome;

pub(crate) enum ToolboxEvent {
    Changed,
    Close,
    Activity {
        action: &'static str,
        success: bool,
        elapsed_ms: u64,
    },
    OpenRestored(PathBuf),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Panel {
    Files,
    Designer,
    Recovery,
    Maintenance,
}

pub(crate) struct Toolbox {
    focus: FocusHandle,
    label: String,
    worker: Arc<ConnectionWorker>,
    read_only: bool,
    panel: Panel,
    table: Entity<InputState>,
    designer: Designer,
    transfer: Transfer,
    picking: bool,
    running: Option<Arc<Progress>>,
    review: Option<Box<Review>>,
    restored: Option<PathBuf>,
    status: String,
    error: bool,
}

impl EventEmitter<ToolboxEvent> for Toolbox {}

fn field(
    value: String,
    hint: &'static str,
    rows: usize,
    window: &mut Window,
    cx: &mut App,
) -> Entity<InputState> {
    cx.new(|cx| {
        let input = InputState::new(window, cx).placeholder(hint);
        let input = if rows > 1 {
            input.multi_line(true).rows(rows)
        } else {
            input
        };
        input.default_value(value)
    })
}

fn entry(label: &'static str, state: &Entity<InputState>) -> Div {
    h_flex()
        .w_full()
        .gap_3()
        .child(div().w(px(88.)).flex_shrink_0().child(label))
        .child(div().flex_1().min_w_0().child(Input::new(state).small()))
}

fn choice(
    cx: &Context<Toolbox>,
    id: impl Into<ElementId>,
    label: &'static str,
    selected: bool,
    action: impl Fn(&mut Toolbox) + 'static,
) -> Button {
    Button::new(id)
        .small()
        .label(label)
        .when_else(selected, |b| b.primary(), |b| b.outline())
        .on_click(cx.listener(move |this, _, _, cx| {
            action(this);
            this.clear_status();
            cx.notify();
        }))
}

fn hint(text: impl Into<SharedString>, cx: &App) -> Div {
    div()
        .text_sm()
        .text_color(cx.theme().muted_foreground)
        .child(text.into())
}

impl Toolbox {
    pub(crate) fn new(
        worker: Arc<ConnectionWorker>,
        read_only: bool,
        table: Option<String>,
        result_id: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus = cx.focus_handle();
        focus.focus(window);
        Self {
            focus,
            label: String::new(),
            worker,
            read_only,
            panel: Panel::Files,
            table: field(table.unwrap_or_default(), "main 中的表名", 1, window, cx),
            designer: Designer::new(window, cx),
            transfer: Transfer::new(result_id, window, cx),
            picking: false,
            running: None,
            review: None,
            restored: None,
            status: String::new(),
            error: false,
        }
    }

    pub(crate) fn with_context(
        mut self,
        label: String,
        request: Option<crate::model::BrowseRequest>,
        filter: Option<anovadbstudio_driver_sqlite::browse::Filter>,
    ) -> Self {
        self.label = label;
        if let Some(request) = request {
            self.transfer.set_source(request, filter);
        }
        self
    }

    pub(crate) fn is_busy(&self) -> bool {
        self.picking || self.running.is_some()
    }

    fn clear_status(&mut self) {
        self.error = false;
        self.status.clear();
    }

    fn run(&mut self, request: Outcome<Work>, cx: &mut Context<Self>) {
        if self.is_busy() {
            return;
        }
        self.clear_status();
        let work = match request {
            Ok(work) => work,
            Err(message) => {
                self.error = true;
                self.status = message;
                cx.notify();
                return;
            }
        };
        let action = work.label();
        let started = Instant::now();
        let restored = match &work {
            Work::RestoreCopy { target, .. } => {
                self.restored = None;
                Some(target.clone())
            }
            _ => None,
        };
        let progress = Arc::new(Progress::new(&work));
        self.running = Some(progress.clone());
        let task = cx
            .background_executor()
            .spawn(work.run(self.worker.clone(), progress.clone()));
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |view, cx| {
                view.running = None;
                cx.emit(ToolboxEvent::Activity {
                    action,
                    success: result.is_ok(),
                    elapsed_ms: started.elapsed().as_millis() as u64,
                });
                match result {
                    Ok(Report::Preview(review)) => view.review = Some(review),
                    Ok(Report::Finished { text, changed }) => {
                        if restored.is_some() {
                            view.restored = restored;
                        }
                        view.status = text;
                        if changed {
                            view.transfer.clear_result();
                            cx.emit(ToolboxEvent::Changed);
                        }
                    }
                    Err(message) => {
                        view.status = message;
                        view.error = true;
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.spawn(async move |this, cx| {
            loop {
                Timer::after(Duration::from_millis(150)).await;
                if !this
                    .update(cx, |view, cx| {
                        let active = view
                            .running
                            .as_ref()
                            .is_some_and(|r| Arc::ptr_eq(r, &progress));
                        if active {
                            cx.notify();
                        }
                        active
                    })
                    .unwrap_or(false)
                {
                    break;
                }
            }
        })
        .detach();
        cx.notify();
    }

    fn pick(
        &mut self,
        save: bool,
        ext: &'static str,
        title: &'static str,
        cx: &mut Context<Self>,
        selected: impl FnOnce(&mut Self, PathBuf, &mut Context<Self>) + 'static,
    ) {
        if self.is_busy() {
            return;
        }
        self.picking = true;
        let mut dialog = rfd::AsyncFileDialog::new()
            .set_title(title)
            .add_filter(ext, &[ext])
            .add_filter("全部文件", &["*"]);
        if save {
            dialog = dialog.set_file_name(format!("anova.{ext}"));
        }
        cx.spawn(async move |this, cx| {
            let result = if save {
                dialog.save_file().await
            } else {
                dialog.pick_file().await
            };
            let _ = this.update(cx, |view, cx| {
                view.picking = false;
                if let Some(handle) = result {
                    selected(view, handle.path().to_owned(), cx);
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn confirm(&mut self, backup: Option<PathBuf>, cx: &mut Context<Self>) {
        if self.read_only {
            return;
        }
        if let Some(review) = self.review.take() {
            self.run(Ok(Work::Confirm(*review, backup)), cx);
        }
    }

    fn render_review(&self, review: &Review, cx: &Context<Self>) -> Div {
        v_flex()
            .size_full()
            .gap_3()
            .child(
                h_flex().gap_2().justify_between().child("确认变更").child(
                    Button::new("copy-preview")
                        .small()
                        .outline()
                        .label("复制预览")
                        .on_click(cx.listener(|this, _, _, cx| {
                            if let Some(review) = &this.review {
                                cx.write_to_clipboard(ClipboardItem::new_string(
                                    review.text.clone(),
                                ));
                            }
                        })),
                ),
            )
            .child(
                div()
                    .id("sqlite-review")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .p_3()
                    .bg(cx.theme().muted)
                    .rounded_md()
                    .child(review.text.clone()),
            )
            .child(
                h_flex()
                    .gap_2()
                    .justify_end()
                    .child(
                        Button::new("back")
                            .label("返回修改")
                            .outline()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.review = None;
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("apply")
                            .label(if review.backup {
                                "选择备份位置并提交"
                            } else {
                                "确认执行"
                            })
                            .disabled(self.read_only)
                            .when_else(review.destructive, |b| b.danger(), |b| b.primary())
                            .on_click(cx.listener(|this, _, _, cx| {
                                if this.review.as_ref().is_some_and(|r| r.backup) {
                                    this.pick(
                                        true,
                                        "sqlite",
                                        "选择新的重建备份文件",
                                        cx,
                                        |this, path, cx| this.confirm(Some(path), cx),
                                    );
                                } else {
                                    this.confirm(None, cx);
                                }
                            })),
                    ),
            )
    }

    fn render_running(&self, progress: &Arc<Progress>, cx: &Context<Self>) -> Div {
        let message = progress
            .message
            .lock()
            .map(|s| s.clone())
            .unwrap_or_default();
        let cancelled = progress.cancelled.load(Ordering::Relaxed);
        v_flex()
            .size_full()
            .items_center()
            .justify_center()
            .gap_3()
            .child(if cancelled {
                "已请求取消，正在等待数据库返回最终状态…"
            } else {
                "正在处理…"
            })
            .child(message)
            .when(progress.cancellable, |view| {
                view.child(
                    Button::new("cancel-tool")
                        .outline()
                        .label("取消任务")
                        .disabled(cancelled)
                        .on_click(cx.listener(|this, _, _, cx| {
                            if let Some(progress) = &this.running {
                                progress.cancelled.store(true, Ordering::Relaxed);
                                if let Some(id) = &progress.migration {
                                    let _ = this.worker.cancel_edit(id);
                                }
                            }
                            cx.notify();
                        })),
                )
            })
    }

    fn render_recovery(&self, cx: &Context<Self>) -> Div {
        v_flex()
            .gap_3()
            .child("在线备份")
            .child(hint(
                "备份当前数据库中已提交的数据，包含 WAL 中的变更。验证成功后才创建新文件。",
                cx,
            ))
            .child(
                h_flex().child(
                    Button::new("backup")
                        .primary()
                        .label("选择备份位置")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.pick(
                                true,
                                "sqlite",
                                "备份至新文件",
                                cx,
                                |this, path, cx| {
                                    this.run(Ok(Work::Tool(ToolRequest::Backup(path))), cx)
                                },
                            );
                        })),
                ),
            )
            .child(div().mt_4().child("从备份恢复"))
            .child(hint(
                "选择来源备份和新的目标文件。恢复到独立数据库，保留当前连接及已有文件。",
                cx,
            ))
            .child(
                h_flex().child(
                    Button::new("recover")
                        .outline()
                        .label("从备份恢复至新文件")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.pick(
                                false,
                                "sqlite",
                                "选择备份文件",
                                cx,
                                |this, source, cx| {
                                    this.pick(
                                        true,
                                        "sqlite",
                                        "恢复到新文件",
                                        cx,
                                        move |this, target, cx| {
                                            this.run(Ok(Work::RestoreCopy { source, target }), cx)
                                        },
                                    );
                                },
                            );
                        })),
                ),
            )
            .when(self.restored.is_some(), |view| {
                view.child(
                    h_flex().child(
                        Button::new("open-restored")
                            .primary()
                            .label("只读打开刚恢复的数据库")
                            .on_click(cx.listener(|this, _, _, cx| {
                                if let Some(path) = this.restored.clone() {
                                    cx.emit(ToolboxEvent::OpenRestored(path));
                                }
                            })),
                    ),
                )
            })
    }

    fn render_maintenance(&self, cx: &Context<Self>) -> Div {
        use Maintenance::*;
        v_flex().gap_2().children(
            [
                ("快速检查", "检查数据库文件中的常见问题", QuickCheck),
                (
                    "完整性检查",
                    "验证索引及记录，最多返回 100 条问题",
                    IntegrityCheck,
                ),
                ("检查外键", "检查未满足的外键约束", ForeignKeyCheck),
                ("空间统计", "页大小、空闲页、对象大小及日志信息", Statistics),
                ("ANALYZE", "收集统计信息，供查询规划器使用", Analyze),
                ("OPTIMIZE", "根据 SQLite 的建议更新统计信息", Optimize),
                ("VACUUM", "重建数据库并回收空闲空间", Vacuum),
            ]
            .into_iter()
            .map(|(label, description, op)| {
                h_flex()
                    .gap_4()
                    .child(
                        Button::new(label)
                            .label(label)
                            .w(px(118.))
                            .outline()
                            .disabled(self.read_only && op.writes())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.run(Ok(Work::Tool(ToolRequest::Maintenance(op))), cx)
                            })),
                    )
                    .child(hint(description, cx))
            }),
        )
    }
}

impl Render for Toolbox {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let header = h_flex()
            .w_full()
            .justify_between()
            .child(div().min_w_0().flex_1().truncate().child(format!(
                "SQLite 工具  /  {}  /  main  ·  {}",
                self.label,
                if self.read_only { "只读" } else { "读写" }
            )))
            .child(
                Button::new("close-tools")
                    .label("返回工作台")
                    .small()
                    .outline()
                    .disabled(self.is_busy())
                    .on_click(cx.listener(|this, _, _, cx| {
                        if !this.is_busy() {
                            cx.emit(ToolboxEvent::Close);
                        }
                    })),
            );
        let body = if self.picking {
            v_flex()
                .size_full()
                .items_center()
                .justify_center()
                .child("请选择文件…")
        } else if let Some(progress) = &self.running {
            self.render_running(progress, cx)
        } else if let Some(review) = &self.review {
            self.render_review(review, cx)
        } else {
            let tabs = h_flex().gap_2().flex_wrap().children(
                [
                    (Panel::Files, "导入与导出"),
                    (Panel::Designer, "结构设计"),
                    (Panel::Recovery, "备份与恢复"),
                    (Panel::Maintenance, "维护与检查"),
                ]
                .into_iter()
                .map(|(panel, name)| {
                    choice(cx, name, name, self.panel == panel, move |this| {
                        this.panel = panel
                    })
                }),
            );
            let content = match self.panel {
                Panel::Files => self.render_transfer(cx),
                Panel::Designer => self.render_designer(cx),
                Panel::Recovery => self.render_recovery(cx),
                Panel::Maintenance => self.render_maintenance(cx),
            };
            v_flex()
                .size_full()
                .gap_4()
                .child(tabs)
                .when(!self.status.is_empty(), |view| {
                    view.child(
                        div()
                            .id("tool-report")
                            .max_h(px(140.))
                            .overflow_y_scroll()
                            .bg(cx.theme().muted)
                            .when(self.error, |view| view.text_color(cx.theme().danger))
                            .rounded_md()
                            .p_3()
                            .child(self.status.clone()),
                    )
                })
                .child(
                    div()
                        .id("tool-options")
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scroll()
                        .child(content),
                )
        };
        v_flex()
            .size_full()
            .track_focus(&self.focus)
            .capture_key_down(cx.listener(|this, event: &KeyDownEvent, win, cx| {
                if this.is_busy() {
                    return;
                }
                let key = &event.keystroke;
                if key.key == "escape" && this.review.is_some() {
                    this.review = None;
                    this.focus.focus(win);
                    cx.stop_propagation();
                    cx.notify();
                } else if key.key == "enter"
                    && (key.modifiers.control || key.modifiers.platform)
                    && this.review.is_none()
                    && this.panel == Panel::Designer
                {
                    this.focus.focus(win);
                    this.preview_design(cx);
                    cx.stop_propagation();
                }
            }))
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .text_sm()
            .p_5()
            .gap_4()
            .child(header)
            .child(div().flex_1().min_h_0().child(body))
    }
}

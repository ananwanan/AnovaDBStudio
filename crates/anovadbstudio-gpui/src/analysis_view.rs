//! Read-only visual inspection of the driver's bounded metadata snapshots.

mod catalog;
mod compare;
mod diagram;
mod files;
mod graph;

use crate::workbench::Database;
use anovadbstudio_core::SchemaSnapshot;
use gpui::{prelude::*, *};
use gpui_component::{
    ActiveTheme, Disableable, Sizable,
    button::{Button, ButtonVariants},
    h_flex,
    input::{Input, InputEvent, InputState},
    scroll::{ScrollableElement, ScrollbarAxis},
    v_flex,
};
use std::collections::BTreeMap;
use std::{ops::Range, sync::Arc};

use catalog::{Difference, Entry};
use diagram::{Diagram, Link};
type Source = (String, Arc<SchemaSnapshot>, Database);

pub struct AnalysisView {
    sources: Vec<Source>,
    target: usize,
    comparing: bool,
    reversed: bool,
    include_equal: bool,
    search: Entity<InputState>,
    entries: Vec<Entry>,
    visible: Vec<usize>,
    selected: Option<usize>,
    loaded_definitions: [Option<String>; 2],
    list_scroll: UniformListScrollHandle,
    diagram: Diagram,
    positions: BTreeMap<String, (f32, f32)>,
    manual: Vec<Link>,
    drawing: bool,
    origin: Option<(usize, usize)>,
    graph_scope: Option<String>,
    zoom: f32,
    scopes: [Option<String>; 2],
    sync: Option<compare::Preview>,
    remove_indexes: bool,
    graph_scroll: ScrollHandle,
    drag: Option<(usize, Point<Pixels>)>,
    details: bool,
    exporting: bool,
    status: String,
}

/// Source catalog index. A refresh may have reordered the workbench's snapshot.
pub(crate) struct OpenTable {
    pub object: usize,
    pub design: bool,
}

impl EventEmitter<OpenTable> for AnalysisView {}
impl EventEmitter<DismissEvent> for AnalysisView {}

impl AnalysisView {
    pub fn new(sources: Vec<Source>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("搜索对象或列…")
                .clean_on_escape()
        });
        cx.subscribe(&search, |this, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                this.filter(cx);
                cx.notify();
            }
        })
        .detach();
        let target = usize::from(sources.len() > 1);
        let scopes = compare::defaults(&sources, target);
        let mut view = Self {
            sources,
            target,
            comparing: false,
            reversed: false,
            include_equal: false,
            search,
            entries: Vec::new(),
            visible: Vec::new(),
            selected: None,
            loaded_definitions: [None, None],
            list_scroll: UniformListScrollHandle::new(),
            diagram: Diagram::default(),
            positions: BTreeMap::new(),
            manual: Vec::new(),
            drawing: false,
            origin: None,
            graph_scope: None,
            zoom: 1.,
            scopes,
            sync: None,
            remove_indexes: false,
            graph_scroll: ScrollHandle::new(),
            drag: None,
            details: false,
            exporting: false,
            status: String::new(),
        };
        view.rebuild(cx);
        view
    }

    pub(crate) fn table(&self, index: usize) -> Option<&anovadbstudio_core::SchemaObject> {
        self.sources
            .first()?
            .1
            .objects
            .get(index)
            .filter(|o| o.kind == anovadbstudio_core::SchemaObjectKind::Table)
    }

    fn sides(&self) -> (usize, usize) {
        if self.comparing && self.reversed {
            (self.target, 0)
        } else {
            (0, self.target)
        }
    }

    fn rebuild(&mut self, cx: &App) {
        self.sync = None;
        self.remove_indexes = false;
        self.details = false;
        let (a, b) = self.sides();
        self.entries = self
            .sources
            .get(a)
            .map(|(_, schema, db)| {
                if self.comparing {
                    if !self.can_compare() {
                        return vec![];
                    }
                    let scopes = self.scopes.each_ref().map(|s| s.as_deref());
                    catalog::entries(
                        schema,
                        Some(self.sources[b].1.as_ref()),
                        scopes,
                        matches!(db, Database::Local(_)),
                    )
                } else {
                    catalog::entries(schema, None, [self.graph_scope.as_deref(), None], false)
                }
            })
            .unwrap_or_default();
        if !self.comparing {
            self.relayout();
        }
        self.filter(cx);
    }

    fn filter(&mut self, cx: &App) {
        let query = self.search.read(cx).value().trim().to_lowercase();
        self.visible = self
            .entries
            .iter()
            .enumerate()
            .filter_map(|(i, item)| {
                ((self.include_equal || item.difference != Difference::Unchanged)
                    && item.search.contains(&query))
                .then_some(i)
            })
            .collect();
        self.selected = self.visible.first().copied();
        if self.selected.is_some() {
            self.list_scroll.scroll_to_item(0, ScrollStrategy::Top);
        }
        self.locate();
    }

    fn locate(&mut self) {
        self.loaded_definitions = [None, None];
        self.sync = None;
        self.status.clear();
        self.drag = None;
        if !self.comparing {
            self.center_table();
        }
    }

    fn sidebar(&self, cx: &Context<Self>) -> Div {
        let list = uniform_list(
            "analysis-objects",
            self.visible.len(),
            cx.processor(|this, range: Range<usize>, _, cx| {
                range
                    .filter_map(|row| {
                        let i = *this.visible.get(row)?;
                        let entry = this.entries.get(i)?;
                        let (label, color) = match entry.difference {
                            Difference::Relation => ("", cx.theme().muted_foreground),
                            Difference::Modified => ("已变化", cx.theme().warning),
                            Difference::OnlySource => ("仅来源", cx.theme().success),
                            Difference::OnlyTarget => ("仅目标", cx.theme().danger),
                            Difference::Unchanged => ("一致", cx.theme().muted_foreground),
                        };
                        Some(
                            v_flex()
                                .id(("analysis-item", i))
                                .h(px(54.))
                                .w_full()
                                .px_3()
                                .justify_center()
                                .cursor_pointer()
                                .hover(|el| el.bg(cx.theme().list_hover))
                                .when(this.selected == Some(i), |el| el.bg(cx.theme().list_active))
                                .child(div().truncate().child(entry.title.clone()))
                                .child(
                                    h_flex()
                                        .justify_between()
                                        .text_xs()
                                        .text_color(cx.theme().muted_foreground)
                                        .child(entry.kind.clone())
                                        .child(div().text_color(color).child(label)),
                                )
                                .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                                    this.selected = Some(i);
                                    this.locate();
                                    if event.click_count() == 2 && !this.drawing {
                                        this.open_selected(true, cx);
                                    }
                                    cx.notify();
                                })),
                        )
                    })
                    .collect()
            }),
        )
        .size_full()
        .track_scroll(self.list_scroll.clone());
        v_flex()
            .h_full()
            .w(px(220.))
            .flex_shrink_0()
            .bg(cx.theme().sidebar)
            .border_r_1()
            .border_color(cx.theme().border)
            .child(div().p_3().child(Input::new(&self.search).small()))
            .child(
                div()
                    .text_xs()
                    .px_3()
                    .pb_2()
                    .text_color(cx.theme().muted_foreground)
                    .child(format!(
                        "已显示 {} / {} 个对象",
                        self.visible.len(),
                        self.entries.len()
                    )),
            )
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(list)
                    .vertical_scrollbar(&self.list_scroll),
            )
    }

    fn read_definition(&mut self, slot: usize, side: usize, object: usize, cx: &mut Context<Self>) {
        if self.exporting {
            return;
        }
        let (_, schema, Database::Server(db)) = &self.sources[side] else {
            return;
        };
        let db = db.clone();
        let Some(object) = schema.objects.get(object).cloned() else {
            return;
        };
        let original = self.selected;
        self.exporting = true;
        self.status = "正在读取对象定义…".into();
        let task = cx.background_spawn(async move { db.definition(&object) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |view, cx| {
                view.exporting = false;
                if view.selected == original {
                    view.status = match result {
                        Ok(Some(sql)) => {
                            view.loaded_definitions[slot] = Some(sql);
                            "已读取实时对象定义，差异列表仍按目录快照计算。".into()
                        }
                        Ok(None) => "无法读取此类型的对象定义或没有相应权限。".into(),
                        Err(message) => message,
                    };
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn detail(&self, slot: usize, side: usize, object: Option<usize>, cx: &Context<Self>) -> Div {
        let (label, schema, db) = &self.sources[side];
        let item = object.and_then(|i| schema.objects.get(i));
        let available =
            item.is_some_and(|o| o.definition.is_some()) || self.loaded_definitions[slot].is_some();
        let copy = Button::new(("copy-definition", slot))
            .small()
            .outline()
            .label(if available {
                "复制定义"
            } else {
                "读取定义"
            })
            .disabled(
                !available
                    && (self.exporting || item.is_none() || matches!(db, Database::Local(_))),
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                let Some(i) = object else { return };
                if let Some(ddl) = this.loaded_definitions[slot]
                    .as_ref()
                    .or_else(|| this.sources[side].1.objects.get(i)?.definition.as_ref())
                {
                    cx.write_to_clipboard(ClipboardItem::new_string(ddl.clone()));
                    this.status = "已复制定义".into();
                    cx.notify();
                } else {
                    this.read_definition(slot, side, i, cx);
                }
            }));
        let mut text = item
            .map(catalog::describe)
            .unwrap_or_else(|| "此连接中没有该对象".into());
        if let Some(ddl) = &self.loaded_definitions[slot] {
            text.push_str("\n\n实时对象定义\n");
            text.push_str(ddl);
        }
        v_flex()
            .flex_1()
            .min_w_0()
            .h_full()
            .border_r_1()
            .border_color(cx.theme().border)
            .child(
                h_flex()
                    .px_3()
                    .py_2()
                    .gap_2()
                    .bg(cx.theme().muted)
                    .child(div().flex_1().min_w_0().truncate().child(label.clone()))
                    .child(copy),
            )
            .child(
                div()
                    .id(("object-detail", slot))
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .p_4()
                    .child(text),
            )
    }

    fn body(&self, cx: &Context<Self>) -> Div {
        if self.sources.is_empty() {
            return empty("没有可用目录");
        }
        if self.comparing && !self.can_compare() {
            return empty("请选择同一远程连接中的两个不同模式，或打开另一个同引擎连接。");
        }
        if self.comparing
            && let Some(preview) = &self.sync
        {
            return self.preview_panel(preview, cx);
        }
        if !self.comparing && self.drawing {
            return self.manual_panel(cx);
        }
        let Some(item) = self.selected.and_then(|i| self.entries.get(i)) else {
            return empty(if self.comparing {
                "没有符合条件的对象。可切换到全部对象查看。"
            } else {
                "没有匹配的表。"
            });
        };
        if self.comparing || self.details {
            let (a, b) = self.sides();
            let panels = h_flex()
                .flex_1()
                .min_h_0()
                .child(self.detail(0, a, item.left, cx))
                .when(self.comparing, |el| {
                    el.child(self.detail(1, b, item.right, cx))
                });
            return v_flex()
                .flex_1()
                .min_h_0()
                .when(self.comparing, |el| {
                    el.child(
                        div()
                            .px_3()
                            .py_2()
                            .bg(cx.theme().info.opacity(0.1))
                            .child(item.summary.clone()),
                    )
                })
                .child(panels);
        }
        self.graph(cx)
    }

    fn tools(&self, cx: &Context<Self>) -> Div {
        if self.comparing {
            self.compare_tools(cx)
        } else {
            self.graph_tools(cx)
        }
    }
}

fn empty(text: &'static str) -> Div {
    v_flex()
        .flex_1()
        .p_4()
        .items_center()
        .justify_center()
        .child(text)
}

impl Render for AnalysisView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let bar = h_flex()
            .h(px(54.))
            .flex_shrink_0()
            .px_3()
            .gap_2()
            .border_b_1()
            .border_color(cx.theme().border)
            .children([(false, "关系图"), (true, "结构比较")].into_iter().map(
                |(compare, label)| {
                    Button::new(label)
                        .small()
                        .label(label)
                        .when_else(compare == self.comparing, |b| b.primary(), |b| b.outline())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if this.exporting {
                                return;
                            }
                            this.comparing = compare;
                            this.rebuild(cx);
                            cx.notify();
                        }))
                },
            ))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .px_3()
                    .truncate()
                    .text_color(cx.theme().muted_foreground)
                    .child(
                        self.sources
                            .first()
                            .map(|(label, _, _)| label.clone())
                            .unwrap_or_default(),
                    ),
            )
            .child(
                Button::new("close-analysis")
                    .label("返回工作台")
                    .small()
                    .outline()
                    .disabled(self.exporting)
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(DismissEvent))),
            );
        let hint = if !self.status.is_empty() {
            self.status.as_str()
        } else if self.comparing {
            "按架构、类型、所属对象和名称比较已加载的目录快照。仅供审阅，不执行 SQL。"
        } else {
            "单击选表，双击设计表，拖动表头调整布局。实线为数据库外键，虚线为本次会话的逻辑关系。"
        };
        v_flex()
            .size_full()
            .text_sm()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .child(bar)
            .child(
                h_flex().flex_1().min_h_0().child(self.sidebar(cx)).child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .h_full()
                        .child(self.tools(cx))
                        .child(self.body(cx)),
                ),
            )
            .child(
                div()
                    .px_3()
                    .py_2()
                    .text_xs()
                    .border_t_1()
                    .border_color(cx.theme().border)
                    .text_color(cx.theme().muted_foreground)
                    .truncate()
                    .child(hint.to_owned()),
            )
    }
}

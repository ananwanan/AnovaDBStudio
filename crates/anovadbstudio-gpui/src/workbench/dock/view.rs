use super::*;
use crate::workbench::ui::{accent, button};
use std::cell::Cell;

pub(in crate::workbench) const HEADER: f32 = 54.;
pub(in crate::workbench) const STATUS: f32 = 30.;
const HANDLE: f32 = 5.;

pub(super) fn workspace_size(win: &Window) -> (f32, f32) {
    let viewport = win.viewport_size();
    (
        f32::from(viewport.width).max(1.),
        (f32::from(viewport.height) - HEADER - STATUS).max(1.),
    )
}

struct DragPane(Pane, &'static str);

impl Render for DragPane {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .px_3()
            .py_1()
            .rounded_md()
            .bg(cx.theme().muted)
            .text_sm()
            .text_color(accent(cx))
            .child(self.1)
    }
}

struct Adjust;
impl Render for Adjust {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        Empty
    }
}

struct Divider(Pane, Pane);

struct AdjustFloat {
    resize: bool,
    initial: Floating,
    start: Cell<Point<Pixels>>,
}

impl AdjustFloat {
    fn handle(initial: Floating, resize: bool) -> Stateful<Div> {
        let drag = Self {
            resize,
            initial,
            start: Cell::default(),
        };
        let (id, cursor) = if resize {
            ("float-size", CursorStyle::ResizeUpLeftDownRight)
        } else {
            ("float-move", CursorStyle::OpenHand)
        };
        div()
            .id(id)
            .cursor(cursor)
            .on_drag(drag, |drag, _, win, cx| {
                drag.start.set(win.mouse_position());
                cx.new(|_| Adjust)
            })
    }
}

impl Node {
    fn minimum(&self, across: bool) -> f32 {
        match self {
            Node::Group { tabs, .. } => {
                if !across {
                    150.
                } else if tabs == &[Pane::Explorer] {
                    195.
                } else {
                    250.
                }
            }
            Node::Split {
                horizontal,
                children,
                ..
            } => {
                let a = children[0].minimum(across);
                let b = children[1].minimum(across);
                if *horizontal == across {
                    a + b + HANDLE
                } else {
                    a.max(b)
                }
            }
        }
    }
}

impl Layout {
    fn visible_tree(&self, sidebar: bool) -> Option<Node> {
        let mut root = self.root.clone();
        if !sidebar {
            root = root.without(Pane::Explorer)?;
        }
        if let Some(f) = self.floating {
            root = root.without(f.pane)?;
        }
        Some(root)
    }
}

impl Workbench {
    #[cfg(all(test, any(target_os = "windows", target_os = "linux")))]
    pub(in crate::workbench) fn dock_step(
        &mut self,
        step: usize,
        win: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match step {
            37 => {
                self.dragging_pane = Some(Pane::Explorer);
                self.drop_pane(Pane::Explorer, Pane::Sql, DropAt::Merge, win, cx);
            }
            38 => {
                self.dragging_pane = Some(Pane::Sql);
                self.drop_pane(Pane::Sql, Pane::Explorer, DropAt::Left, win, cx);
            }
            39 => {
                self.prefs
                    .dock
                    .as_mut()
                    .unwrap()
                    .root
                    .resize(Pane::Sql, Pane::Explorer, 0.38);
            }
            40 => {
                if let Some(f) = &mut self.prefs.dock.as_mut().unwrap().floating {
                    *f = f.adjust(point(px(36.), px(-12.)), false, workspace_size(win));
                }
            }
            42 => self.drop_pane(Pane::Sql, Pane::Explorer, DropAt::Top, win, cx),
            43 => self.dragging_pane = Some(Pane::Sql),
            _ => (),
        }
    }

    pub(in crate::workbench) fn pane_visible(&self, pane: Pane) -> bool {
        if self.maximize {
            return pane == Pane::Results;
        }
        let Some(layout) = &self.prefs.dock else {
            return true;
        };
        if layout.floating.is_some_and(|f| f.pane == pane) {
            return pane != Pane::Explorer || self.prefs.show_sidebar;
        }
        layout.visible_tree(self.prefs.show_sidebar).is_some_and(|mut tree| {
            matches!(tree.group_mut(pane), Some(Node::Group { active, .. }) if *active == pane)
        })
    }

    pub(in crate::workbench) fn workspace(
        &self,
        ws: &Workspace,
        win: &Window,
        cx: &Context<Self>,
    ) -> AnyElement {
        let Some(layout) = self.prefs.dock.as_ref().filter(|_| !self.maximize) else {
            return self.results(ws, cx).into_any_element();
        };
        let bounds = workspace_size(win);
        let mut area = div().relative().size_full().overflow_hidden();
        if let Some(root) = layout.visible_tree(self.prefs.show_sidebar) {
            area = area.child(self.node_view(&root, bounds, ws, cx));
        }
        if let Some(float) = layout
            .floating
            .filter(|_| self.dragging_pane.is_none())
            .filter(|f| self.prefs.show_sidebar || f.pane != Pane::Explorer)
        {
            let f = float.fit(bounds.0, bounds.1);
            area = area
                .child(
                    div()
                        .absolute()
                        .left(px(f.x))
                        .top(px(f.y))
                        .w(px(f.width))
                        .h(px(f.height))
                        .occlude()
                        .shadow_xl()
                        .rounded_md()
                        .overflow_hidden()
                        .bg(cx.theme().background)
                        .border_1()
                        .border_color(accent(cx))
                        .child(self.group_view(&[f.pane], f.pane, Some(f), ws, cx))
                        .child(
                            AdjustFloat::handle(f, true)
                                .absolute()
                                .right_0()
                                .bottom_0()
                                .size(px(18.))
                                .bg(cx.theme().muted)
                                .child(Icon::new(IconName::ResizeCorner).small()),
                        ),
                )
                .on_drag_move(
                    cx.listener(|this, event: &DragMoveEvent<AdjustFloat>, _, cx| {
                        let drag = event.drag(cx);
                        let delta = event.event.position - drag.start.get();
                        let width = f32::from(event.bounds.size.width);
                        let height = f32::from(event.bounds.size.height);
                        if let Some(layout) = &mut this.prefs.dock {
                            layout.floating =
                                Some(drag.initial.adjust(delta, drag.resize, (width, height)));
                            cx.notify();
                        }
                    }),
                );
        }
        area.into_any_element()
    }

    fn node_view(
        &self,
        node: &Node,
        bounds: (f32, f32),
        ws: &Workspace,
        cx: &Context<Self>,
    ) -> Div {
        let Node::Split {
            horizontal,
            ratio,
            children,
        } = node
        else {
            let Node::Group { tabs, active } = node else {
                return div();
            };
            return self.group_view(tabs, *active, None, ws, cx);
        };
        let across = *horizontal;
        let (container, length, cursor) = if across {
            (h_flex(), bounds.0, CursorStyle::ResizeLeftRight)
        } else {
            (v_flex(), bounds.1, CursorStyle::ResizeUpDown)
        };
        let available = (length - HANDLE).max(1.);
        let [a, b] = children.as_ref();
        let min = a.minimum(across);
        let max = available - b.minimum(across);
        let first = if min <= max {
            (available * ratio).clamp(min, max)
        } else {
            available * 0.5
        };
        let sizes = |n| if across { (n, bounds.1) } else { (bounds.0, n) };
        let item = |child, len| {
            let size = sizes(len);
            div()
                .w(px(size.0))
                .h(px(size.1))
                .flex_none()
                .overflow_hidden()
                .child(self.node_view(child, size, ws, cx))
        };
        let (left, right) = (a.first(), b.first());
        container
            .size_full()
            .child(item(a, first))
            .child(
                div()
                    .id(("dock-divider", (left as usize) * 4 + right as usize))
                    .flex_none()
                    .w(px(sizes(HANDLE).0))
                    .h(px(sizes(HANDLE).1))
                    .cursor(cursor)
                    .bg(cx.theme().border)
                    .hover(|s| s.bg(accent(cx)))
                    .on_drag(Divider(left, right), |_, _, _, cx| cx.new(|_| Adjust)),
            )
            .child(item(b, available - first))
            .on_drag_move(
                cx.listener(move |this, event: &DragMoveEvent<Divider>, _, cx| {
                    let drag = event.drag(cx);
                    if drag.0 == left
                        && drag.1 == right
                        && min <= max
                        && let Some(layout) = &mut this.prefs.dock
                    {
                        let offset = event.event.position - event.bounds.origin;
                        let pos = f32::from(if across { offset.x } else { offset.y }) - HANDLE / 2.;
                        layout
                            .root
                            .resize(left, right, pos.clamp(min, max) / available);
                        cx.notify();
                    }
                }),
            )
    }

    fn group_view(
        &self,
        tabs: &[Pane],
        active: Pane,
        float: Option<Floating>,
        ws: &Workspace,
        cx: &Context<Self>,
    ) -> Div {
        let mut row = h_flex().flex_1().min_w_0().h_full();
        for &pane in tabs {
            let label = match pane {
                Pane::Explorer => self.nav("对象", "Explorer"),
                Pane::Sql => self.nav("查询", "SQL"),
                Pane::Results => self.nav("结果", "Results"),
            };
            let owner = cx.weak_entity();
            row = row.child(
                h_flex()
                    .id(("pane", pane as usize))
                    .gap_1()
                    .px_2()
                    .h_full()
                    .min_w_0()
                    .text_xs()
                    .cursor(CursorStyle::OpenHand)
                    .border_b_2()
                    .border_color(transparent_black())
                    .when(active == pane, |s| {
                        s.text_color(accent(cx))
                            .border_color(accent(cx))
                            .bg(cx.theme().background)
                    })
                    .hover(|s| s.bg(cx.theme().accent))
                    .child(Icon::new(IconName::EllipsisVertical).xsmall())
                    .child(div().truncate().child(label))
                    .on_click(cx.listener(move |this, _, win, cx| this.focus_pane(pane, win, cx)))
                    .on_drag(DragPane(pane, label), move |drag, _, _, cx| {
                        let _ = owner.update(cx, |this, cx| {
                            this.dragging_pane = Some(pane);
                            cx.notify();
                        });
                        cx.new(|_| DragPane(drag.0, drag.1))
                    })
                    .when(float.is_none(), |tab| {
                        tab.drag_over::<DragPane>(|s, _, _, cx| {
                            s.border_l_2().border_color(accent(cx))
                        })
                        .on_drop(cx.listener(
                            move |this, drag: &DragPane, win, cx| {
                                this.drop_pane(drag.0, pane, DropAt::Before, win, cx);
                            },
                        ))
                    }),
            );
        }
        if let Some(f) = float {
            row = row.child(
                AdjustFloat::handle(f, false)
                    .flex_1()
                    .h_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_xs()
                    .child(self.nav("拖动浮窗", "Move")),
            );
        }
        let header = h_flex()
            .h(px(30.))
            .w_full()
            .flex_none()
            .pr_1()
            .bg(cx.theme().muted.opacity(0.58))
            .child(row)
            .child(
                button(cx, ("float", active as usize), "", move |this, win, cx| {
                    this.toggle_float(active, win, cx);
                })
                .compact()
                .icon(if float.is_some() {
                    IconName::PanelBottomOpen
                } else {
                    IconName::WindowRestore
                })
                .tooltip(if float.is_some() {
                    self.nav("停靠回原位", "Dock in place")
                } else {
                    self.nav("浮动此面板", "Float pane")
                }),
            );
        let mut body = div()
            .relative()
            .flex_1()
            .min_h_0()
            .w_full()
            .overflow_hidden()
            .child(match active {
                Pane::Explorer => self.sidebar(ws, cx),
                Pane::Sql => self.editor_view(ws, cx),
                Pane::Results => self.results(ws, cx),
            });
        if float.is_none()
            && let Some(drag) = self.dragging_pane
            && let Some(&target) = tabs
                .iter()
                .find(|&&p| p != drag && p == active)
                .or_else(|| tabs.iter().find(|&&p| p != drag))
        {
            body = body.child(self.drop_zones(target, cx));
        }
        v_flex().size_full().child(header).child(body)
    }

    fn drop_zones(&self, target: Pane, cx: &Context<Self>) -> Div {
        let zone = |at, label: &'static str| {
            h_flex()
                .justify_center()
                .text_xs()
                .text_color(accent(cx))
                .border_1()
                .border_color(accent(cx).opacity(0.5))
                .drag_over::<DragPane>(|s, _, _, cx| {
                    s.bg(accent(cx).opacity(0.25)).border_color(accent(cx))
                })
                .on_drop(cx.listener(move |this, drag: &DragPane, win, cx| {
                    this.drop_pane(drag.0, target, at, win, cx)
                }))
                .child(label)
        };
        v_flex()
            .absolute()
            .inset_0()
            .occlude()
            .bg(cx.theme().background.opacity(0.9))
            .child(zone(DropAt::Top, "↑").h(relative(0.25)))
            .child(
                h_flex()
                    .flex_1()
                    .child(zone(DropAt::Left, "←").h_full().w(relative(0.25)))
                    .child(
                        zone(DropAt::Merge, self.nav("合并页签", "Group"))
                            .h_full()
                            .flex_1(),
                    )
                    .child(zone(DropAt::Right, "→").h_full().w(relative(0.25))),
            )
            .child(zone(DropAt::Bottom, "↓").h(relative(0.25)))
    }

    fn drop_pane(
        &mut self,
        pane: Pane,
        target: Pane,
        at: DropAt,
        win: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.dragging_pane.take() != Some(pane) || pane == target {
            cx.notify();
            return;
        }
        if let Some(layout) = &mut self.prefs.dock {
            if layout.floating.is_some_and(|f| f.pane == pane) {
                layout.floating = None;
            }
            layout.root.place(pane, target, at);
            if let Some((horizontal, _)) = layout.root.divider(Pane::Sql, Pane::Results) {
                self.prefs.split = *horizontal;
            }
        }
        self.focus_pane(pane, win, cx);
    }

    pub(in crate::workbench) fn toggle_float(
        &mut self,
        pane: Pane,
        win: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(layout) = &mut self.prefs.dock {
            let (w, h) = workspace_size(win);
            layout.floating = if layout.floating.is_some_and(|f| f.pane == pane) {
                None
            } else {
                Some(Floating {
                    pane,
                    x: w * 0.19,
                    y: h * 0.19,
                    width: w * 0.62,
                    height: h * 0.62,
                })
            };
        }
        self.focus_pane(pane, win, cx);
    }
}

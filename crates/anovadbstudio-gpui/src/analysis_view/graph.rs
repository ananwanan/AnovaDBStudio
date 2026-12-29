use super::*;
use diagram::{HEADER, MAX_POSITION, ROW, WIDTH};
use gpui_component::menu::{DropdownMenu, PopupMenuItem};

#[derive(Clone, Copy)]
enum FileAction {
    Svg,
    Png,
    Save,
    Load,
}

impl AnalysisView {
    pub(super) fn relayout(&mut self) {
        let Some((_, schema, _)) = self.sources.first() else {
            return;
        };
        self.diagram = Diagram::new(schema, self.graph_scope.as_deref(), &self.manual);
        self.diagram.apply_layout(&self.positions);
        self.center_table();
    }

    fn selected_table(&self) -> Option<usize> {
        self.selected.and_then(|n| self.entries.get(n)?.left)
    }

    pub(super) fn open_selected(&self, design: bool, cx: &mut Context<Self>) {
        if !self.comparing
            && !self.exporting
            && let Some(object) = self.selected_table()
            && self.table(object).is_some()
        {
            cx.emit(OpenTable { object, design });
        }
    }

    pub(super) fn center_table(&self) {
        let Some(index) = self.selected_table() else {
            return;
        };
        if let Some(card) = self.diagram.cards.iter().find(|card| card.index == index) {
            let size = self.graph_scroll.bounds().size;
            let x = (card.x + WIDTH / 2.) * self.zoom - (f32::from(size.width) / 2.).max(200.);
            let y = card.y * self.zoom - 24.;
            self.graph_scroll
                .set_offset(point(px(-x.max(0.)), px(-y.max(0.))));
        }
    }

    fn zoom(&mut self, step: f32, cx: &mut Context<Self>) {
        self.zoom = if step == 0. {
            1.
        } else {
            (self.zoom + step).clamp(0.55, 1.6)
        };
        self.center_table();
        cx.notify();
    }

    fn graph_file(&mut self, action: FileAction, cx: &mut Context<Self>) {
        if self.exporting {
            return;
        }
        let ext = match action {
            FileAction::Svg => "svg",
            FileAction::Png => "png",
            _ => "json",
        };
        self.exporting = true;
        self.status = "正在处理图表…".into();
        let graph = self.diagram.clone();
        cx.spawn(async move |this, cx| {
            let dialog = rfd::AsyncFileDialog::new().add_filter(ext, &[ext]);
            let handle = if matches!(action, FileAction::Load) {
                dialog.pick_file().await
            } else {
                dialog
                    .set_file_name(format!("relations.{ext}"))
                    .save_file()
                    .await
            };
            let result = if let Some(handle) = handle {
                let path = handle.path().to_owned();
                cx.background_spawn(async move {
                    match action {
                        FileAction::Load => return files::load_layout(&path).map(Some),
                        FileAction::Save => files::save_layout(&path, graph.layout())?,
                        FileAction::Svg => files::save(&path, ext, graph.svg()?.as_bytes())?,
                        FileAction::Png => files::save(&path, ext, &files::png(&graph)?)?,
                    }
                    Ok(None)
                })
                .await
            } else {
                Err(String::new())
            };
            let _ = this.update(cx, |view, cx| {
                view.exporting = false;
                view.status = match result {
                    Ok(Some(saved)) => {
                        let count = view.diagram.apply_layout(&saved);
                        view.positions.extend(view.diagram.layout());
                        view.center_table();
                        format!("已恢复 {count} 张表的位置")
                    }
                    Ok(None) => format!("已保存 {} 文件", ext.to_uppercase()),
                    Err(msg) => msg,
                };
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(super) fn graph_tools(&self, cx: &Context<Self>) -> Div {
        let mut row = h_flex()
            .px_3()
            .py_2()
            .gap_2()
            .flex_wrap()
            .flex_shrink_0()
            .border_b_1()
            .border_color(cx.theme().border);
        if let Some(source) = self.sources.first()
            && source.1.namespaces.len() > 1
        {
            let weak = cx.weak_entity();
            let schema = source.1.clone();
            row = row.child(
                Button::new("namespace")
                    .small()
                    .outline()
                    .label(format!(
                        "{} ▾",
                        self.graph_scope
                            .as_deref()
                            .unwrap_or("全部模式")
                            .chars()
                            .take(18)
                            .collect::<String>()
                    ))
                    .dropdown_menu(move |menu, _, _| {
                        let mut menu = menu.scrollable(true).max_w(px(360.));
                        for ns in std::iter::once(None).chain(schema.namespaces.iter().map(Some)) {
                            let name = ns.cloned();
                            let weak = weak.clone();
                            menu = menu.item(
                                PopupMenuItem::new(
                                    name.clone().unwrap_or_else(|| "全部模式".into()),
                                )
                                .on_click(move |_, _, cx| {
                                    let _ = weak.update(cx, |this, cx| {
                                        if !this.exporting {
                                            this.graph_scope = name.clone();
                                            this.rebuild(cx);
                                            cx.notify();
                                        }
                                    });
                                }),
                            );
                        }
                        menu
                    }),
            );
        }
        row =
            row.children([(false, "浏览数据"), (true, "设计表")].into_iter().map(
                |(design, label)| {
                    Button::new(label)
                        .small()
                        .outline()
                        .label(label)
                        .disabled(self.exporting || self.selected_table().is_none())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.open_selected(design, cx);
                        }))
                },
            ))
            .child(
                Button::new("detail")
                    .small()
                    .outline()
                    .label(if self.details {
                        "返回关系图"
                    } else {
                        "表结构与外键"
                    })
                    .disabled(self.exporting)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.details = !this.details;
                        this.drawing = false;
                        this.origin = None;
                        this.locate();
                        cx.notify();
                    })),
            )
            .child(
                Button::new("logical")
                    .small()
                    .outline()
                    .label(if self.drawing {
                        "完成连线".into()
                    } else {
                        format!("逻辑关系 · {}", self.manual.len())
                    })
                    .disabled(self.exporting)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.drawing = !this.drawing;
                        this.details = false;
                        this.origin = None;
                        this.locate();
                        cx.notify();
                    })),
            );
        if self.drawing || self.details || self.diagram.cards.is_empty() {
            return row;
        }
        row.child(
            Button::new("reset-layout")
                .small()
                .outline()
                .label("自动布局")
                .disabled(self.exporting)
                .on_click(cx.listener(|this, _, _, cx| {
                    for card in &this.diagram.cards {
                        this.positions.remove(&card.key);
                    }
                    this.relayout();
                    this.status.clear();
                    cx.notify();
                })),
        )
        .child(
            Button::new("zoom-out")
                .small()
                .ghost()
                .label("−")
                .on_click(cx.listener(|this, _, _, cx| this.zoom(-0.15, cx))),
        )
        .child(
            Button::new("zoom-reset")
                .small()
                .ghost()
                .label(format!("{:.0}%", 100. * self.zoom))
                .on_click(cx.listener(|this, _, _, cx| this.zoom(0., cx))),
        )
        .child(
            Button::new("zoom-in")
                .small()
                .ghost()
                .label("+")
                .on_click(cx.listener(|this, _, _, cx| this.zoom(0.15, cx))),
        )
        .children(
            [
                (FileAction::Save, "保存布局"),
                (FileAction::Load, "恢复布局"),
                (FileAction::Svg, "导出 SVG"),
                (FileAction::Png, "导出 PNG"),
            ]
            .into_iter()
            .map(|(action, text)| {
                Button::new(text)
                    .small()
                    .outline()
                    .label(text)
                    .disabled(self.exporting)
                    .on_click(cx.listener(move |this, _, _, cx| this.graph_file(action, cx)))
            }),
        )
    }

    fn link_column(&mut self, table: usize, column: usize, cx: &mut Context<Self>) {
        let to = (table, column);
        if let Some(from) = self.origin {
            match (Link { from, to }).add(&self.sources[0].1, &mut self.manual) {
                Ok(()) => {
                    self.origin = None;
                    self.relayout();
                    self.status = "已添加逻辑关系，仅在当前图表中生效。".into();
                }
                Err(message) => self.status = message,
            }
        } else {
            self.origin = Some(to);
            self.status = "请选择目标表和目标列".into();
        }
        cx.notify();
    }

    pub(super) fn manual_panel(&self, cx: &Context<Self>) -> Div {
        let schema = &self.sources[0].1;
        let label = |(table, column): (usize, usize)| {
            let o = &schema.objects[table];
            format!("{}.{}", catalog::name(o), o.columns[column].name)
        };
        let mut panel = v_flex()
            .size_full()
            .p_4()
            .gap_3()
            .child("逻辑关系仅保留在当前图表中，不写入数据库。可从左侧搜索或切换表。")
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .child(self.origin.map_or_else(
                                || "1  选择源列".to_string(),
                                |from| format!("2  选择目标列    {}  →", label(from)),
                            )),
                    )
                    .child(
                        Button::new("reset-link")
                            .small()
                            .outline()
                            .label("重新选择")
                            .disabled(self.origin.is_none())
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.origin = None;
                                this.status.clear();
                                cx.notify();
                            })),
                    ),
            );
        if let Some(table) = self.selected_table() {
            panel = panel
                .child(
                    div()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(catalog::name(&schema.objects[table])),
                )
                .child(
                    div().flex_1().min_h_0().child(
                        uniform_list(
                            ("logical-columns", table),
                            schema.objects[table].columns.len(),
                            cx.processor(move |this, range: Range<usize>, _, cx| {
                                let object = &this.sources[0].1.objects[table];
                                range
                                    .filter_map(|i| {
                                        object.columns.get(i).map(|c| {
                                            h_flex()
                                                .id(("choose-column", i))
                                                .px_3()
                                                .h(px(30.))
                                                .gap_4()
                                                .cursor_pointer()
                                                .hover(|e| e.bg(cx.theme().list_hover))
                                                .child(
                                                    div().flex_1().truncate().child(c.name.clone()),
                                                )
                                                .child(
                                                    div()
                                                        .text_color(cx.theme().muted_foreground)
                                                        .child(c.type_name.clone()),
                                                )
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.link_column(table, i, cx)
                                                }))
                                        })
                                    })
                                    .collect()
                            }),
                        )
                        .size_full(),
                    ),
                );
        }
        panel
            .child(
                div()
                    .text_color(cx.theme().muted_foreground)
                    .child(format!("{} / 256 条手工关系", self.manual.len())),
            )
            .child(
                div()
                    .id("manual-list")
                    .max_h(px(180.))
                    .overflow_y_scroll()
                    .children(self.manual.iter().enumerate().map(|(i, link)| {
                        h_flex()
                            .h(px(32.))
                            .gap_3()
                            .child(div().flex_1().min_w_0().truncate().child(format!(
                                "{} → {}",
                                label(link.from),
                                label(link.to)
                            )))
                            .child(
                                Button::new(("remove-link", i))
                                    .small()
                                    .outline()
                                    .label("移除")
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        if i < this.manual.len() {
                                            this.manual.remove(i);
                                            this.relayout();
                                            cx.notify();
                                        }
                                    })),
                            )
                    })),
            )
    }

    pub(super) fn graph(&self, cx: &Context<Self>) -> Div {
        let (w, h) = self.diagram.extent();
        let zoom = self.zoom;
        let offset = self.graph_scroll.offset();
        let size = self.graph_scroll.bounds().size;
        let left = -f32::from(offset.x) / zoom;
        let top = -f32::from(offset.y) / zoom;
        let right = left + f32::from(size.width).max(1100.) / zoom;
        let bottom = top + f32::from(size.height).max(800.) / zoom;
        let mut paths = [Vec::new(), Vec::new()];
        for (manual, points) in self.diagram.arrows() {
            // Cull off-screen edges before GPUI tessellates the path.
            if points.iter().all(|p| p.0 < left - 80.)
                || points.iter().all(|p| p.0 > right + 80.)
                || points.iter().all(|p| p.1 < top - 80.)
                || points.iter().all(|p| p.1 > bottom + 80.)
            {
                continue;
            }
            paths[usize::from(manual)].push(points);
        }
        let colors = [cx.theme().info, cx.theme().warning];
        let lines = canvas(
            |_, _, _| (),
            move |bounds, _, window, _| {
                for (i, lines) in paths.into_iter().enumerate() {
                    if lines.is_empty() {
                        continue;
                    }
                    let mut path = PathBuilder::stroke(px(1.8));
                    if i == 1 {
                        path = path.dash_array(&[px(6.), px(4.)]);
                    }
                    for points in lines {
                        for (n, (x, y)) in points.into_iter().enumerate() {
                            let point = bounds.origin + point(px(x * zoom), px(y * zoom));
                            if n == 0 {
                                path.move_to(point);
                            } else {
                                path.line_to(point);
                            }
                        }
                    }
                    if let Ok(path) = path.build() {
                        window.paint_path(path, colors[i]);
                    }
                }
            },
        )
        .absolute()
        .size_full();
        let selected = self.selected_table();
        let cards = self
            .diagram
            .cards
            .iter()
            .enumerate()
            .filter(|(_, c)| {
                c.x + WIDTH >= left - 300.
                    && c.x <= right + 300.
                    && c.y + c.height() >= top - 320.
                    && c.y <= bottom + 320.
            })
            .map(|(i, card)| {
                let index = card.index;
                let active = selected == Some(index);
                let header = h_flex()
                    .h(px(HEADER * zoom))
                    .flex_shrink_0()
                    .px(px(12. * zoom))
                    .cursor_grab()
                    .when_else(
                        active,
                        |e| {
                            e.bg(cx.theme().primary)
                                .text_color(cx.theme().primary_foreground)
                        },
                        |e| {
                            e.bg(cx.theme().secondary)
                                .text_color(cx.theme().secondary_foreground)
                        },
                    )
                    .child(
                        div()
                            .truncate()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(card.title.clone()),
                    )
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, event: &MouseDownEvent, _, _| {
                            if !this.exporting {
                                this.drag = Some((i, event.position));
                            }
                        }),
                    );
                let fields = v_flex()
                    .py(px(4. * zoom))
                    .px(px(12. * zoom))
                    .cursor_pointer()
                    .children(
                        card.fields
                            .iter()
                            .map(|s| div().h(px(ROW * zoom)).truncate().child(s.clone())),
                    );
                v_flex()
                    .id(("table-card", index))
                    .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                        if let Some(item) = this.entries.iter().position(|e| e.left == Some(index))
                        {
                            // Leave the card under the pointer for the second click.
                            this.selected = Some(item);
                            this.loaded_definitions = [None, None];
                            if let Some(row) = this.visible.iter().position(|n| *n == item) {
                                this.list_scroll.scroll_to_item(row, ScrollStrategy::Center);
                            }
                            if event.click_count() == 2 {
                                this.open_selected(true, cx);
                            }
                            cx.notify();
                        }
                    }))
                    .absolute()
                    .left(px(card.x * zoom))
                    .top(px(card.y * zoom))
                    .w(px(WIDTH * zoom))
                    .h(px(card.height() * zoom))
                    .text_size(px(13. * zoom))
                    .line_height(px(20. * zoom))
                    .bg(cx.theme().background)
                    .rounded_md()
                    .border_1()
                    .border_color(if active {
                        cx.theme().primary
                    } else {
                        cx.theme().border
                    })
                    .shadow_sm()
                    .overflow_hidden()
                    .child(header)
                    .child(fields)
            });
        let viewport = div()
            .id("graph-scroll")
            .size_full()
            .overflow_scroll()
            .track_scroll(&self.graph_scroll)
            .child(
                div()
                    .relative()
                    .flex_shrink_0()
                    .w(px(w * zoom))
                    .h(px(h * zoom))
                    .child(lines)
                    .children(cards),
            )
            .on_scroll_wheel(cx.listener(|_, _, _, cx| cx.notify()))
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                if event.pressed_button != Some(MouseButton::Left) {
                    this.drag = None;
                }
                if let Some((i, last)) = &mut this.drag
                    && let Some(card) = this.diagram.cards.get_mut(*i)
                {
                    let delta = event.position - *last;
                    card.x = (card.x + f32::from(delta.x) / this.zoom).clamp(8., MAX_POSITION);
                    card.y = (card.y + f32::from(delta.y) / this.zoom).clamp(8., MAX_POSITION);
                    this.positions.insert(card.key.clone(), (card.x, card.y));
                    *last = event.position;
                    cx.notify();
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, _| this.drag = None),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, _, _, _| this.drag = None),
            );
        v_flex()
            .flex_1()
            .min_h_0()
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .bg(cx.theme().muted)
                    .child(viewport)
                    .scrollbar(&self.graph_scroll, ScrollbarAxis::Both),
            )
            .child(
                div()
                    .px_3()
                    .py_1()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(format!(
                        "{} 张表    ·    {} 条数据库外键    ·    {} 条逻辑关系",
                        self.diagram.cards.len(),
                        self.diagram.foreign_count,
                        self.diagram.manual_count
                    )),
            )
    }
}

//! All comparison actions are review-only. SQLite and remote engines use
//! their existing driver-specific synchronization planners.
use super::*;
use crate::model::Outcome;
use anovadbstudio_core::{SchemaObject, SchemaObjectKind};
use gpui_component::menu::{DropdownMenu, PopupMenuItem};

pub(super) struct Preview {
    title: String,
    sql: String,
    notes: String,
}

pub(super) fn defaults(sources: &[Source], target: usize) -> [Option<String>; 2] {
    let Some((_, source, db)) = sources.first() else {
        return [None, None];
    };
    if matches!(db, Database::Local(_)) {
        return [None, None];
    }
    if target == 0 {
        return [
            source.namespaces.first().cloned(),
            source.namespaces.get(1).cloned(),
        ];
    }
    [0, target].map(|i| {
        sources
            .get(i)
            .and_then(|(_, s, _)| (s.namespaces.len() == 1).then(|| s.namespaces[0].clone()))
    })
}

fn sqlite_checked(
    db: &crate::sqlite::Sqlite,
    shown: &SchemaSnapshot,
) -> Outcome<anovadbstudio_driver_sqlite::SchemaSnapshot> {
    let fresh = db.worker.schema().map_err(|e| e.to_string())?;
    if fresh.objects.len() != shown.objects.len()
        || fresh.objects.iter().zip(&shown.objects).any(|(raw, old)| {
            let converted = crate::sqlite::object(raw.clone());
            serde_json::to_vec(&converted).ok() != serde_json::to_vec(old).ok()
        })
    {
        return Err("数据库结构已变化，请刷新后重新比较。".into());
    }
    Ok(fresh)
}

fn preview(
    source: Source,
    target: Source,
    selected: Option<usize>,
    namespace: Option<String>,
    removals: bool,
) -> Outcome<Preview> {
    let title = format!("{}  →  {}", source.0, target.0);
    match (&source.2, &target.2) {
        (Database::Local(a), Database::Local(b)) => {
            if Arc::ptr_eq(a, b) {
                return Err("请指定不同的 SQLite 连接".into());
            }
            let left = sqlite_checked(a, &source.1)?;
            let right = sqlite_checked(b, &target.1)?;
            let plan = anovadbstudio_driver_sqlite::schema_sync::preview_schema_sync(
                &left, &right, removals,
            )?;
            let mut notes = if plan.destructive {
                "此计划包含移除索引。请先备份并核对唯一性及查询性能影响。".to_string()
            } else {
                "SQLite 仅生成支持的表和索引同步脚本，请先核对依赖及备份。".to_string()
            };
            if !plan.needs_review.is_empty() {
                notes.push_str("\n以下对象需要手动检查\n");
                notes.push_str(&plan.needs_review.join("\n"));
            }
            Ok(Preview {
                title,
                sql: plan.sql,
                notes,
            })
        }
        (Database::Server(a), Database::Server(b)) => {
            let object = selected
                .and_then(|i| source.1.objects.get(i))
                .ok_or("选择源库独有的受支持对象")?;
            let namespace = namespace.unwrap_or_else(|| object.namespace.clone());
            let sql = a.sync_preview(b, object, namespace)?;
            Ok(Preview {
                title,
                sql,
                notes: "请核对 SQL 中的引擎事务边界。此界面仅供审阅，不执行脚本。".into(),
            })
        }
        _ => Err("仅支持同引擎比较".into()),
    }
}

fn allowed_remote(object: &SchemaObject, db: &Database) -> bool {
    match db.name() {
        "PostgreSQL" => object.kind == SchemaObjectKind::View,
        "MySQL" | "MariaDB" => object.kind == SchemaObjectKind::Table,
        _ => false,
    }
}

impl AnalysisView {
    pub(super) fn can_compare(&self) -> bool {
        let (a, b) = self.sides();
        self.sources
            .get(a)
            .zip(self.sources.get(b))
            .is_some_and(|(left, right)| {
                left.2.name() == right.2.name()
                    && (a != b
                        || (matches!(left.2, Database::Server(_))
                            && self.scopes[0].is_some()
                            && self.scopes[1].is_some()
                            && self.scopes[0] != self.scopes[1]))
            })
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        if self.exporting || self.sources.is_empty() {
            return;
        }
        let source = self.sources[0].2.clone();
        let other = (self.target != 0).then(|| self.sources[self.target].2.clone());
        self.exporting = true;
        self.status = "正在刷新目录…".into();
        let task = cx.background_spawn(async move {
            let a = source.backend().schema()?;
            let b = other.map(|other| other.backend().schema()).transpose()?;
            Ok::<_, String>((a, b))
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |view, cx| {
                view.exporting = false;
                match result {
                    Ok((a, b)) => {
                        let old = &view.sources[0].1;
                        // Manual links refer to table/column indices. Never let
                        // a different catalog silently reassign their endpoints.
                        let reindexed = old.objects.len() != a.objects.len()
                            || old.objects.iter().zip(&a.objects).any(|(x, y)| {
                                x.namespace != y.namespace
                                    || x.name != y.name
                                    || x.kind != y.kind
                                    || !x
                                        .columns
                                        .iter()
                                        .map(|c| &c.name)
                                        .eq(y.columns.iter().map(|c| &c.name))
                            });
                        if reindexed {
                            view.manual.clear();
                            view.origin = None;
                        }
                        view.sources[0].1 = Arc::new(a);
                        if let Some(b) = b {
                            view.sources[view.target].1 = Arc::new(b);
                        }
                        view.rebuild(cx);
                        view.status = if reindexed {
                            "目录已变更，已重置当前图表的手工关系。".into()
                        } else {
                            "已刷新目录".into()
                        };
                    }
                    Err(e) => view.status = e,
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn plan(&mut self, cx: &mut Context<Self>) {
        if self.exporting || !self.can_compare() {
            return;
        }
        let (a, b) = self.sides();
        let (source, target) = (self.sources[a].clone(), self.sources[b].clone());
        let selected = self.selected.and_then(|i| self.entries.get(i)?.left);
        let original = self.selected;
        let dest = self.scopes[1].clone();
        let removals = self.remove_indexes;
        self.sync = None;
        self.exporting = true;
        self.status = "正在核对当前结构…".into();
        let task =
            cx.background_spawn(async move { preview(source, target, selected, dest, removals) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |view, cx| {
                view.exporting = false;
                if original != view.selected {
                    view.status = "对象选择已变化，请重新预览".into();
                } else {
                    match result {
                        Ok(preview) => {
                            view.sync = Some(preview);
                            view.status = "同步脚本仅供审阅，未执行 SQL。".into();
                        }
                        Err(e) => view.status = e,
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn namespace_menu(
        &self,
        side: usize,
        source: usize,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let schema = self.sources[source].1.clone();
        let weak = cx.weak_entity();
        let role = if side == 0 { "来源" } else { "目标" };
        let name = self.scopes[side]
            .as_deref()
            .unwrap_or("全部模式")
            .chars()
            .take(16)
            .collect::<String>();
        Button::new(("scope", side))
            .small()
            .outline()
            .disabled(self.exporting)
            .label(format!("{role} · {name} ▾"))
            .dropdown_menu(move |menu, _, _| {
                let mut menu = menu.scrollable(true).max_w(px(380.));
                for name in std::iter::once(None).chain(schema.namespaces.iter().map(Some)) {
                    let name = name.cloned();
                    let weak = weak.clone();
                    menu = menu.item(
                        PopupMenuItem::new(name.clone().unwrap_or_else(|| "全部模式".into()))
                            .on_click(move |_, _, cx| {
                                let _ = weak.update(cx, |view, cx| {
                                    if !view.exporting {
                                        view.scopes[side] = name.clone();
                                        view.rebuild(cx);
                                        cx.notify();
                                    }
                                });
                            }),
                    );
                }
                menu
            })
    }

    pub(super) fn compare_tools(&self, cx: &Context<Self>) -> Div {
        if self.sources.is_empty() {
            return div().child("没有可用目录");
        }
        let (a, b) = self.sides();
        let local = matches!(self.sources[a].2, Database::Local(_));
        let weak = cx.weak_entity();
        let labels: Vec<_> = self.sources.iter().map(|s| s.0.clone()).collect();
        let can_preview = self.can_compare()
            && (local
                || self
                    .selected
                    .and_then(|i| self.entries.get(i))
                    .is_some_and(|entry| {
                        entry.difference == Difference::OnlySource
                            && entry
                                .left
                                .and_then(|n| self.sources[a].1.objects.get(n))
                                .is_some_and(|o| allowed_remote(o, &self.sources[a].2))
                    }));
        let targets = Button::new("select-target")
            .small()
            .outline()
            .label("比较连接 ▾")
            .disabled(self.exporting)
            .dropdown_menu(move |menu, _, _| {
                let mut menu = menu.scrollable(true).max_w(px(340.));
                for (i, label) in labels.iter().enumerate().skip(usize::from(local)) {
                    let weak = weak.clone();
                    menu =
                        menu.item(PopupMenuItem::new(label.clone()).on_click(move |_, _, cx| {
                            let _ = weak.update(cx, |view, cx| {
                                if !view.exporting {
                                    view.target = i;
                                    view.reversed = false;
                                    view.scopes = defaults(&view.sources, i);
                                    view.rebuild(cx);
                                    cx.notify();
                                }
                            });
                        }));
                }
                menu
            });
        v_flex()
            .px_3()
            .py_2()
            .gap_2()
            .flex_shrink_0()
            .border_b_1()
            .border_color(cx.theme().border)
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .child(format!("{}   →   {}", self.sources[a].0, self.sources[b].0)),
                    )
                    .when(!local || self.sources.len() > 1, |row| row.child(targets))
                    .child(
                        Button::new("reverse")
                            .small()
                            .outline()
                            .disabled(self.exporting)
                            .label("交换方向")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.reversed = !this.reversed;
                                this.scopes.swap(0, 1);
                                this.rebuild(cx);
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("refresh")
                            .small()
                            .outline()
                            .disabled(self.exporting)
                            .label("刷新目录")
                            .on_click(cx.listener(|this, _, _, cx| this.refresh(cx))),
                    ),
            )
            .child(
                h_flex()
                    .gap_2()
                    .flex_wrap()
                    .when(!local, |row| {
                        row.child(self.namespace_menu(0, a, cx))
                            .child(self.namespace_menu(1, b, cx))
                    })
                    .child(
                        Button::new("include-equal")
                            .small()
                            .outline()
                            .disabled(self.exporting)
                            .label(if self.include_equal {
                                "只看差异"
                            } else {
                                "全部对象"
                            })
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.include_equal = !this.include_equal;
                                this.filter(cx);
                                cx.notify();
                            })),
                    )
                    .when(local, |row| {
                        row.child(
                            Button::new("remove-indexes")
                                .small()
                                .disabled(self.exporting)
                                .when_else(self.remove_indexes, |b| b.danger(), |b| b.outline())
                                .label(if self.remove_indexes {
                                    "已包含移除目标索引"
                                } else {
                                    "预览移除目标独有索引"
                                })
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.sync = None;
                                    this.remove_indexes = !this.remove_indexes;
                                    cx.notify();
                                })),
                        )
                    })
                    .child(
                        Button::new("preview-sync")
                            .small()
                            .primary()
                            .label("生成同步 SQL")
                            .disabled(self.exporting || !can_preview)
                            .tooltip("远程仅支持来源独有的 PG 视图或 InnoDB 表。")
                            .on_click(cx.listener(|this, _, _, cx| this.plan(cx))),
                    ),
            )
    }

    pub(super) fn preview_panel(&self, preview: &Preview, cx: &Context<Self>) -> Div {
        v_flex()
            .flex_1()
            .min_h_0()
            .p_3()
            .gap_3()
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .child(preview.title.clone()),
                    )
                    .child(
                        Button::new("back-compare")
                            .small()
                            .outline()
                            .label("返回对比")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.sync = None;
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("copy-sync")
                            .small()
                            .outline()
                            .label("复制 SQL")
                            .disabled(preview.sql.is_empty())
                            .on_click(cx.listener(|this, _, _, cx| {
                                if let Some(p) = &this.sync {
                                    cx.write_to_clipboard(ClipboardItem::new_string(p.sql.clone()));
                                }
                            })),
                    )
                    .child(
                        Button::new("save-sync")
                            .small()
                            .primary()
                            .label("保存 SQL")
                            .disabled(self.exporting || preview.sql.is_empty())
                            .on_click(cx.listener(|this, _, _, cx| {
                                let Some(sql) = this.sync.as_ref().map(|p| p.sql.clone()) else {
                                    return;
                                };
                                this.exporting = true;
                                cx.spawn(async move |this, cx| {
                                    let handle = rfd::AsyncFileDialog::new()
                                        .add_filter("SQL", &["sql"])
                                        .set_file_name("sync.sql")
                                        .save_file()
                                        .await;
                                    let status = if let Some(handle) = handle {
                                        cx.background_spawn(async move {
                                            files::save(handle.path(), "sql", sql.as_bytes())
                                        })
                                        .await
                                        .map_or_else(|e| e, |()| "已保存同步脚本".into())
                                    } else {
                                        String::new()
                                    };
                                    let _ = this.update(cx, |view, cx| {
                                        view.exporting = false;
                                        view.status = status;
                                        cx.notify();
                                    });
                                })
                                .detach();
                                cx.notify();
                            })),
                    ),
            )
            .child(
                div()
                    .id("sync-review")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .bg(cx.theme().muted)
                    .rounded_md()
                    .p_3()
                    .child(preview.notes.clone())
                    .child(div().mt_3().child(preview.sql.clone())),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::{Database, Source, preview};
    use rusqlite::Connection;
    use std::sync::Arc;

    #[test]
    fn sqlite_sync_is_read_only_rejects_stale_snapshots_and_requires_index_opt_in() {
        let dir = tempfile::tempdir().unwrap();
        let make = |label: &str, sql: &str| -> Source {
            let file = dir.path().join(label);
            let db = Connection::open(&file).unwrap();
            db.execute_batch("CREATE TABLE shared(id INTEGER PRIMARY KEY, name TEXT);")
                .unwrap();
            db.execute_batch(sql).unwrap();
            drop(db);
            let source = Database::Local(Arc::new(
                crate::sqlite::Sqlite::open(file, true, false).unwrap(),
            ));
            (
                label.to_owned(),
                Arc::new(source.backend().schema().unwrap()),
                source,
            )
        };
        let a = make("a.db", "CREATE TABLE added(x INTEGER);");
        let b = make("b.db", "CREATE INDEX extra ON shared(name);");
        let normal = preview(a.clone(), b.clone(), None, None, false).unwrap();
        assert!(normal.sql.contains("added"));
        assert!(!normal.sql.contains("DROP INDEX"));
        let removal = preview(a.clone(), b.clone(), None, None, true).unwrap();
        assert!(removal.sql.contains("DROP INDEX"));
        let target = Connection::open(dir.path().join("b.db")).unwrap();
        assert_eq!(
            target
                .query_row(
                    "SELECT COUNT(*) FROM sqlite_schema WHERE name='added'",
                    [],
                    |r| r.get::<_, i64>(0)
                )
                .unwrap(),
            0
        );
        target.execute_batch("CREATE TABLE changed(x)").unwrap();
        assert!(preview(a, b, None, None, false).is_err());
    }
}

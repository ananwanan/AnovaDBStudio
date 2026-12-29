use super::*;
use crate::analysis_view::AnalysisView;
use std::fmt::Write as _;

pub(super) fn index(schema: &SchemaSnapshot) -> Vec<String> {
    schema
        .objects
        .iter()
        .map(|o| {
            let mut text = format!("{}\0{}", o.namespace, o.name);
            for col in &o.columns {
                text.push('\0');
                text.push_str(&col.name);
            }
            text.to_lowercase()
        })
        .collect()
}

impl Workbench {
    pub(super) fn filter_objects(&mut self, cx: &App) {
        let q = self.search.read(cx).value().trim().to_lowercase();
        self.objects.clear();
        let Some(ws) = self.sessions.get(self.current) else {
            return;
        };
        if q.is_empty() {
            self.objects.extend(0..ws.search_index.len());
        } else {
            self.objects.extend(
                ws.search_index
                    .iter()
                    .enumerate()
                    .filter_map(|(i, text)| text.contains(&q).then_some(i)),
            );
        }
    }

    pub(super) fn open_object(&mut self, ix: usize, win: &mut Window, cx: &mut Context<Self>) {
        if !self.ready() {
            return;
        }
        let Some(ws) = self.active() else { return };
        let Some(object) = ws.schema.objects.get(ix) else {
            return;
        };
        if matches!(ws.db, Database::Local(_))
            && (object.kind == Kind::View
                || object.kind == Kind::Table
                    && (object
                        .attributes
                        .get("type")
                        .is_some_and(|kind| kind != "table")
                        || object
                            .name
                            .get(..7)
                            .is_some_and(|name| name.eq_ignore_ascii_case("sqlite_"))))
        {
            let sql = crate::sqlite::preview_sql(&object.name);
            self.add_tab(Some(format!("预览 · {}", object.name)), sql, win, cx);
        } else if matches!(
            object.kind,
            Kind::Table | Kind::View | Kind::MaterializedView
        ) {
            self.browse(
                BrowseRequest {
                    namespace: object.namespace.clone(),
                    table: object.name.clone(),
                    sort: None,
                    filter: None,
                    offset: 0,
                    limit: 80,
                },
                win,
                cx,
            );
        } else {
            self.definition(ix, win, cx);
        }
    }

    pub(super) fn definition(&mut self, ix: usize, win: &mut Window, cx: &mut Context<Self>) {
        let Some(ws) = self.active() else { return };
        let Some(object) = ws.schema.objects.get(ix).cloned() else {
            return;
        };
        let title = format!("{}.{} · {:?}", object.namespace, object.name, object.kind);
        let mut details = String::new();
        for col in &object.columns {
            let _ = writeln!(
                details,
                "{}  {}  {} {} {}",
                col.name,
                col.type_name,
                if col.nullable { "" } else { "NOT NULL" },
                col.primary_key_position
                    .map(|i| format!("PK {i}"))
                    .unwrap_or_default(),
                col.default_sql
                    .as_ref()
                    .map(|v| format!("DEFAULT {v}"))
                    .unwrap_or_default()
            );
        }
        for key in &object.foreign_keys {
            let _ = writeln!(
                details,
                "{}  →  {}.{} ({})",
                key.source_columns.join(", "),
                key.target_namespace,
                key.target_table,
                key.target_columns.join(", ")
            );
        }
        for (key, value) in &object.attributes {
            let _ = writeln!(details, "{key}   {value}");
        }
        if let Database::Server(db) = ws.db.clone()
            && object.definition.is_none()
        {
            self.task(
                "读取对象定义",
                move || Ok(db.definition(&object)),
                move |this, result, win, cx| {
                    let ddl = match result {
                        Ok(sql) => sql.unwrap_or_default(),
                        Err(e) => e,
                    };
                    this.info(&title, format!("{details}\n{ddl}"), win, cx);
                },
                win,
                cx,
            );
        } else {
            let ddl = object.definition.unwrap_or_default();
            self.info(&title, format!("{details}\n{ddl}"), win, cx);
        }
    }

    pub(super) fn analyze(&mut self, win: &mut Window, cx: &mut Context<Self>) {
        if !self.ready() {
            return;
        }
        let Some(ws) = self.active() else { return };
        let names =
            std::iter::once(self.current)
                .chain((0..self.sessions.len()).filter(|&ix| {
                    ix != self.current && self.sessions[ix].db.name() == ws.db.name()
                }))
                .map(|ix| {
                    let source = &self.sessions[ix];
                    (
                        format!("{} · {}", ix + 1, source.label),
                        source.schema.clone(),
                        source.db.clone(),
                    )
                })
                .collect();
        let view = cx.new(|cx| AnalysisView::new(names, win, cx));
        cx.subscribe_in(
            &view,
            win,
            |this, view, ev: &crate::analysis_view::OpenTable, win, cx| {
                let Some(item) = view.read(cx).table(ev.object) else {
                    return;
                };
                let target = (item.namespace.clone(), item.name.clone());
                let Some(ws) = this.active() else {
                    return;
                };
                let ix = ws.schema.objects.iter().position(|o| {
                    o.namespace == target.0 && o.name == target.1 && o.kind == Kind::Table
                });
                let design = ev.design && !ws.db.read_only();
                this.analysis = None;
                this.maximize = false;
                this.focus.focus(win);
                if design {
                    this.open_tools(Some(target), win, cx);
                } else if let Some(ix) = ix {
                    this.open_object(ix, win, cx);
                } else {
                    this.error("目录已变化，请先刷新对象");
                }
                cx.notify();
            },
        )
        .detach();
        cx.subscribe_in(&view, win, |this, _, _: &DismissEvent, win, cx| {
            this.analysis = None;
            this.focus.focus(win);
            cx.notify();
        })
        .detach();
        self.analysis = Some(view);
    }

    pub(super) fn sync_form(&mut self, ix: usize, win: &mut Window, cx: &mut Context<Self>) {
        let Some(ws) = self.active() else { return };
        let mut targets = String::new();
        let mut first = None;
        for (n, target) in self.sessions.iter().enumerate() {
            if n != self.current && target.db.name() == ws.db.name() {
                let _ = writeln!(targets, "{} · {}", n + 1, target.label);
                first.get_or_insert(n);
            }
        }
        let Some(n) = first else {
            self.error("请再连接一个相同引擎的数据库，以生成同步预览");
            return;
        };
        let mut fields = vec![Field::Text("目标连接编号", (n + 1).to_string())];
        let scope = if matches!(ws.db, Database::Local(_)) {
            fields.push(Field::Choice("目标多余索引", vec!["保留", "含删除预览"], 0));
            "SQLite 对比整个主库，预览普通表及索引的新增。删除索引仅在选中后生成。".to_string()
        } else {
            let name = &ws.schema.objects[ix].name;
            fields.push(Field::Text(
                "目标命名空间",
                self.sessions[n]
                    .schema
                    .namespaces
                    .first()
                    .cloned()
                    .unwrap_or_default(),
            ));
            format!("源对象 {name}。支持 PostgreSQL 普通视图和 MySQL / MariaDB 普通 InnoDB 新表。")
        };
        self.form(
            "结构同步预览",
            format!("{scope}\n仅生成 SQL 供审阅。可选目标连接\n{targets}"),
            fields,
            ("生成 SQL", Form::Sync(ix)),
            win,
            cx,
        )
    }

    pub(super) fn preview_sync(
        &mut self,
        ix: usize,
        values: &[String],
        win: &mut Window,
        cx: &mut Context<Self>,
    ) -> Outcome<()> {
        let n = values[0]
            .parse::<usize>()
            .ok()
            .and_then(|n| n.checked_sub(1))
            .filter(|n| *n != self.current)
            .ok_or("目标连接编号无效")?;
        let target = self.sessions.get(n).ok_or("未找到目标")?;
        let ws = self.active().ok_or("缺少源连接")?;
        if target.db.name() != ws.db.name() {
            return Err("请选择相同数据库引擎".into());
        }
        let source = ws.db.clone();
        let dest = target.db.clone();
        let object = ws.schema.objects[ix].clone();
        let namespace = values.get(1).cloned().unwrap_or_default();
        let title = format!("{} → {} · 仅预览", ws.label, target.label);
        self.task(
            "对比数据库",
            move || match (source, dest) {
                (Database::Local(a), Database::Local(b)) => {
                    let a = a.worker.schema().map_err(|e| e.to_string())?;
                    let b = b.worker.schema().map_err(|e| e.to_string())?;
                    let plan = anovadbstudio_driver_sqlite::schema_sync::preview_schema_sync(
                        &a,
                        &b,
                        namespace == "含删除预览",
                    )?;
                    Ok(format!("{}\n\n{}", plan.sql, plan.needs_review.join("\n")))
                }
                (Database::Server(a), Database::Server(b)) => {
                    a.sync_preview(&b, &object, namespace)
                }
                _ => Err("引擎不一致".into()),
            },
            move |this, sql, win, cx| this.info(&title, sql, win, cx),
            win,
            cx,
        );
        Ok(())
    }

    pub(super) fn history(&mut self, win: &mut Window, cx: &mut Context<Self>) {
        let Some(ws) = self.active() else { return };
        if ws.history.is_empty() {
            self.info("查询历史", "当前连接尚未执行 SQL。", win, cx);
            return;
        }
        let mut description = String::new();
        for (n, (summary, sql)) in ws.history.iter().enumerate() {
            let _ = writeln!(
                description,
                "{} · {}\n{}\n",
                n + 1,
                summary.chars().take(160).collect::<String>(),
                sql.chars().take(280).collect::<String>()
            );
        }
        self.form(
            "查询历史 · 当前连接",
            description,
            vec![Field::Text("打开记录编号", "1".into())],
            ("新建 SQL 页签", Form::History),
            win,
            cx,
        )
    }

    pub(super) fn restore_history(
        &mut self,
        s: &str,
        win: &mut Window,
        cx: &mut Context<Self>,
    ) -> Outcome<()> {
        let ws = self.active().ok_or("连接已关闭")?;
        let (i, (_, sql)) = s
            .parse::<usize>()
            .ok()
            .and_then(|n| n.checked_sub(1))
            .and_then(|i| ws.history.get(i).map(|item| (i, item)))
            .ok_or("无效的历史记录编号")?;
        self.add_tab(Some(format!("历史 {}", i + 1)), sql.clone(), win, cx);
        Ok(())
    }

    pub(super) fn about(&mut self, win: &mut Window, cx: &mut Context<Self>) {
        let mut text = format!(
            "AnovaDBStudio {} · Rust / GPUI\n\n{}   快速打开命令、片段与对象\nCtrl+N / Ctrl+W   新建 / 关闭查询\nCtrl+Tab   切换页签\n{}   执行选区或整页\nCtrl+O / Ctrl+S   打开 / 另存 SQL\nCtrl+F   编辑器查找\nCtrl+L   搜索对象\nF2   查看或编辑单元格\nF5   刷新对象\nF6   最大化或还原结果\nShift+方向键   扩展选区\nCtrl+V / Ctrl+Shift+V   粘贴新行 / 填入选区\nCtrl+S   在网格中审阅提交\nEsc   取消对话框或请求停止查询\n\n内置驱动\n",
            env!("CARGO_PKG_VERSION"),
            self.prefs.command_shortcut(),
            self.run_shortcut()
        );
        if let Ok(registry) = anovadbstudio_extensions::builtin_drivers(env!("CARGO_PKG_VERSION")) {
            for m in registry.manifests() {
                let _ = writeln!(
                    text,
                    "{:?} {}   {:?}\n{:?}",
                    m.engine, m.version, m.capabilities, m.permissions
                );
            }
        }
        self.info("关于与快捷键", text, win, cx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use anovadbstudio_core::{SchemaColumn, SchemaObject};
    use std::time::Instant;

    #[::core::prelude::v1::test]
    fn catalog_search_matches_unindexed_namespaces_tables_and_columns() {
        let schema = SchemaSnapshot {
            namespaces: vec!["Main".into()],
            objects: (0..10000)
                .map(|n| SchemaObject {
                    namespace: "Main".into(),
                    name: format!("Store_{n}"),
                    kind: Kind::Table,
                    columns: ["ID", "客户", "Owner", "Amount", "CreatedAt"]
                        .map(|name| SchemaColumn {
                            name: name.into(),
                            type_name: "TEXT".into(),
                            nullable: true,
                            primary_key_position: None,
                            default_sql: None,
                        })
                        .into(),
                    definition: None,
                    foreign_keys: vec![],
                    attributes: Default::default(),
                    parent: None,
                })
                .collect(),
        };
        let start = Instant::now();
        let search = index(&schema);
        let build = start.elapsed();
        let terms = [
            "main",
            "s",
            "sto",
            "store_7",
            "store_7123",
            "客",
            "客户",
            "own",
            "createdat",
            "other",
        ];
        let start = Instant::now();
        let results = terms.map(|q| {
            search
                .iter()
                .enumerate()
                .filter_map(|(i, text)| text.contains(q).then_some(i))
                .collect::<Vec<_>>()
        });
        let indexed = start.elapsed();
        let start = Instant::now();
        let expected = terms.map(|q| {
            schema
                .objects
                .iter()
                .enumerate()
                .filter_map(|(i, o)| {
                    (o.name.to_lowercase().contains(q)
                        || o.namespace.to_lowercase().contains(q)
                        || o.columns.iter().any(|c| c.name.to_lowercase().contains(q)))
                    .then_some(i)
                })
                .collect::<Vec<_>>()
        });
        let baseline = start.elapsed();
        assert_eq!(results, expected);
        assert_eq!(results[4], [7123]);
        eprintln!(
            "10k objects, 10 terms: index {build:?}, indexed search {indexed:?}, uncached search {baseline:?}"
        );
    }
}

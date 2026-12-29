use super::*;
use anovadbstudio_driver_sqlite::{
    SchemaObjectKind,
    ddl::{ColumnDefinition, CreateTable},
};
use gpui_component::menu::{DropdownMenu, PopupMenuItem};
use serde_json::{Value, json};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Create,
    Index,
    Define,
    RenameTable,
    AddColumn,
    RenameColumn,
    DropColumn,
    DropObject,
    ChangeType,
    Reorder,
    Rebuild,
}

const TYPES: [&str; 6] = ["TEXT", "INTEGER", "REAL", "BLOB", "NUMERIC", "ANY"];
const DEFAULTS: [(&str, &str); 9] = [
    ("无默认值", ""),
    ("NULL", "null"),
    ("整数", "integer"),
    ("小数", "real"),
    ("文本", "text"),
    ("当前时间", "currentTimestamp"),
    ("SQL 表达式", "expression"),
    ("虚拟生成列", "virtual"),
    ("存储生成列", "stored"),
];
const COLLATIONS: [&str; 4] = ["默认排序", "BINARY", "NOCASE", "RTRIM"];

struct Term {
    value: Entity<InputState>,
    expression: bool,
    descending: bool,
}

impl Term {
    fn new(window: &mut Window, cx: &mut App) -> Self {
        Self {
            value: field(String::new(), "列名或 SQL 表达式", 1, window, cx),
            expression: false,
            descending: false,
        }
    }

    fn spec(&self, cx: &App) -> Outcome<Value> {
        let value = self.value.read(cx).value().to_string();
        if value.is_empty() || value.len() > 4096 {
            return Err("索引项需为 1 至 4096 字节".into());
        }
        let key = if self.expression {
            "expression"
        } else {
            "column"
        };
        Ok(json!({(key):value,"descending":self.descending}))
    }
}

pub(super) fn options(kind: &str, value: &str) -> (Option<Value>, Option<Value>) {
    match kind {
        "" => (None, None),
        "virtual" | "stored" => (
            None,
            Some(json!({"expression":value,"stored":kind=="stored"})),
        ),
        "null" | "currentTimestamp" => (Some(json!({"kind":kind})), None),
        _ => (Some(json!({"kind":kind,"value":value})), None),
    }
}

struct Column {
    name: Entity<InputState>,
    expression: Entity<InputState>,
    check: Entity<InputState>,
    collation: usize,
    default_type: usize,
    expanded: bool,
    kind: usize,
    key: bool,
    required: bool,
    unique: bool,
}

impl Column {
    fn new(primary: bool, window: &mut Window, cx: &mut App) -> Self {
        Self {
            name: field(
                if primary { "id".into() } else { String::new() },
                "列名",
                1,
                window,
                cx,
            ),
            expression: field(String::new(), "默认值或生成表达式", 1, window, cx),
            check: field(String::new(), "列 CHECK 表达式", 1, window, cx),
            collation: 0,
            default_type: 0,
            expanded: false,
            kind: usize::from(primary),
            key: primary,
            required: primary,
            unique: false,
        }
    }

    fn spec(&self, cx: &App) -> Outcome<Value> {
        let name = self.name.read(cx).value();
        let check = self.check.read(cx).value();
        let value = self.expression.read(cx).value();
        if name.len() > 1024 || check.len() > 4096 || value.len() > 4096 {
            return Err("列名超过 1024 字节或列约束超过 4096 字节".into());
        }
        let (default, generated) = options(DEFAULTS[self.default_type].1, &value);
        let collation =
            (self.collation != 0).then(|| COLLATIONS[self.collation].to_ascii_lowercase());
        Ok(
            json!({"name":name.to_string(),"columnType":TYPES[self.kind].to_ascii_lowercase(),"notNull":self.required,"unique":self.unique,"default":default,"generated":generated,"collation":collation,"check":(!check.is_empty()).then(||check.to_string())}),
        )
    }

    fn definition(&self, cx: &App) -> Outcome<ColumnDefinition> {
        serde_json::from_value(self.spec(cx)?).map_err(|e| e.to_string())
    }
}

pub(super) struct Designer {
    pub(super) constraints: constraints::Constraints,
    mode: Mode,
    name: Entity<InputState>,
    column: Entity<InputState>,
    list: Entity<InputState>,
    ddl: Entity<InputState>,
    predicate: Entity<InputState>,
    columns: Vec<Column>,
    added: Column,
    new_type: usize,
    object_kind: &'static str,
    strict: bool,
    auto_increment: bool,
    without_rowid: bool,
    replace: bool,
    unique: bool,
    terms: Vec<Term>,
}

impl Designer {
    pub fn new(window: &mut Window, cx: &mut App) -> Self {
        Self {
            mode: Mode::Create,
            constraints: constraints::Constraints::new(window, cx),
            name: field(String::new(), "对象名称", 1, window, cx),
            column: field(String::new(), "已有列名", 1, window, cx),
            list: field(
                String::new(),
                "每行一个列名，按需要的顺序填写",
                3,
                window,
                cx,
            ),
            ddl: field(String::new(), "填写完整 CREATE 语句", 5, window, cx),
            predicate: field(String::new(), "可选，省略 WHERE 关键字", 1, window, cx),
            columns: vec![Column::new(true, window, cx)],
            added: Column::new(false, window, cx),
            new_type: 0,
            object_kind: "view",
            strict: false,
            auto_increment: false,
            without_rowid: false,
            replace: false,
            unique: false,
            terms: vec![Term::new(window, cx)],
        }
    }

    fn request(&self, table: String, cx: &App) -> Outcome<Work> {
        let value = |state: &Entity<InputState>| state.read(cx).value().to_string();
        let name = value(&self.name);
        let column = value(&self.column);
        let list = value(&self.list);
        let ddl = value(&self.ddl);
        let predicate = value(&self.predicate);
        if [
            table.len(),
            name.len(),
            column.len(),
            list.len(),
            ddl.len(),
            predicate.len(),
        ]
        .into_iter()
        .sum::<usize>()
            > 512 * 1024
        {
            return Err("结构草稿超过 512 KiB".into());
        }
        let column_type = TYPES[self.new_type].to_ascii_lowercase();
        let object_kind = self.object_kind;
        let replace = self.replace;
        let change: Value = match self.mode {
            Mode::Create => {
                let columns: Vec<_> = self
                    .columns
                    .iter()
                    .map(|col| col.definition(cx))
                    .collect::<Outcome<_>>()?;
                let (foreign_keys, checks) = self.constraints.definitions(&columns, cx)?;
                let draft = CreateTable {
                    name,
                    columns,
                    primary_key: self
                        .columns
                        .iter()
                        .enumerate()
                        .filter_map(|(i, col)| col.key.then_some(i))
                        .collect(),
                    auto_increment: self.auto_increment,
                    strict: self.strict,
                    without_rowid: self.without_rowid,
                    foreign_keys,
                    checks,
                };
                return Ok(Work::Create(draft));
            }
            Mode::RenameTable => json!({"kind":"renameTable","table":table,"name":name}),
            Mode::RenameColumn => {
                json!({"kind":"renameColumn","table":table,"column":column,"name":name})
            }
            Mode::DropColumn => json!({"kind":"dropColumn","table":table,"column":column}),
            Mode::DropObject => json!({"kind":"dropObject","objectKind":object_kind,"name":name}),
            Mode::ChangeType => {
                json!({"kind":"changeColumnType","table":table,"column":column,"columnType":column_type})
            }
            Mode::Reorder => {
                json!({"kind":"reorderColumns","table":table,"columns":list.lines().collect::<Vec<_>>()})
            }
            Mode::Rebuild => json!({"kind":"replaceTableDefinition","table":table,"ddl":ddl}),
            Mode::AddColumn => {
                json!({"kind":"addColumn","table":table,"column":self.added.spec(cx)?})
            }
            Mode::Index => {
                let terms = self
                    .terms
                    .iter()
                    .map(|t| t.spec(cx))
                    .collect::<Outcome<Vec<_>>>()?;
                json!({"kind":"defineIndex","table":table,"name":name,"terms":terms,"unique":self.unique,"predicate":(!predicate.is_empty()).then_some(predicate),"replace":replace})
            }
            Mode::Define => {
                json!({"kind":"defineObject","objectKind":object_kind,"name":name,"ddl":ddl,"replace":replace})
            }
        };
        Ok(Work::Change(change))
    }

    fn column_mut(&mut self, index: usize) -> &mut Column {
        if self.mode == Mode::AddColumn {
            &mut self.added
        } else {
            &mut self.columns[index]
        }
    }
}

impl Toolbox {
    pub(crate) fn with_designer(mut self) -> Self {
        self.panel = Panel::Designer;
        self.designer.mode = Mode::AddColumn;
        self
    }

    pub(super) fn preview_design(&mut self, cx: &mut Context<Self>) {
        let request = self
            .designer
            .request(self.table.read(cx).value().to_string(), cx);
        self.run(request, cx);
    }

    fn inspect_object(&mut self, win: &mut Window, cx: &mut Context<Self>) {
        if self.is_busy() {
            return;
        }
        let d = &self.designer;
        let (kind, name) = if matches!(d.mode, Mode::Define | Mode::DropObject) {
            let kind = match d.object_kind {
                "view" => SchemaObjectKind::View,
                "trigger" => SchemaObjectKind::Trigger,
                "index" => SchemaObjectKind::Index,
                _ => SchemaObjectKind::Table,
            };
            (kind, d.name.read(cx).value())
        } else {
            (SchemaObjectKind::Table, self.table.read(cx).value())
        };
        if name.is_empty() {
            self.run(Err("请先填写现有对象的名称".into()), cx);
            return;
        }
        self.clear_status();
        self.running = Some(Arc::new(Progress::default()));
        let worker = self.worker.clone();
        let task = cx.background_spawn(async move {
            let snapshot = worker.schema().map_err(|e| e.to_string())?;
            snapshot
                .objects
                .into_iter()
                .find(|o| o.kind == kind && o.name.eq_ignore_ascii_case(&name))
                .ok_or_else(|| format!("main 中未找到该对象 {name:?}"))
        });
        cx.spawn_in(win, async move |this, cx| {
            let result = task.await;
            let _ = this.update_in(cx, move |this, win, cx| {
                this.running = None;
                match result {
                    Err(message) => {
                        this.error = true;
                        this.status = message;
                    }
                    Ok(object) => {
                        let d = &this.designer;
                        let definition = object.ddl.unwrap_or_default();
                        let names: Vec<String> =
                            object.columns.into_iter().map(|col| col.name).collect();
                        this.status = format!(
                            "当前对象 {:?}  ·  {:?}\n{definition}",
                            object.name, object.kind
                        );
                        if !names.is_empty() {
                            this.status.push_str(&format!("\n列 {names:?}"));
                        }
                        // Only prefill untouched fields. Reading metadata never replaces a draft.
                        if matches!(d.mode, Mode::Define | Mode::Rebuild)
                            && d.ddl.read(cx).value().is_empty()
                        {
                            d.ddl.update(cx, |s, cx| s.set_value(definition, win, cx));
                        }
                        if d.mode == Mode::Reorder && d.list.read(cx).value().is_empty() {
                            d.list
                                .update(cx, |s, cx| s.set_value(names.join("\n"), win, cx));
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn column_controls(&self, index: usize, cx: &Context<Self>) -> Div {
        let designer = &self.designer;
        let create = designer.mode == Mode::Create;
        let column = if create {
            &designer.columns[index]
        } else {
            &designer.added
        };
        let main = h_flex()
            .gap_2()
            .w_full()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(Input::new(&column.name).small()),
            )
            .child(
                choice(cx, ("kind", index), TYPES[column.kind], false, move |v| {
                    let c = v.designer.column_mut(index);
                    c.kind = (c.kind + 1) % TYPES.len();
                })
                .w(px(84.))
                .tooltip("切换列类型"),
            )
            .when(create, |row| {
                row.child(choice(cx, ("pk", index), "主键", column.key, move |v| {
                    v.designer.columns[index].key ^= true
                }))
            })
            .child(choice(
                cx,
                ("required", index),
                "非空",
                column.required,
                move |v| v.designer.column_mut(index).required ^= true,
            ))
            .when(create, |row| {
                row.child(choice(
                    cx,
                    ("unique", index),
                    "唯一",
                    column.unique,
                    move |v| v.designer.columns[index].unique ^= true,
                ))
            })
            .child(
                choice(
                    cx,
                    ("column-options", index),
                    DEFAULTS[column.default_type].0,
                    column.expanded,
                    move |v| v.designer.column_mut(index).expanded ^= true,
                )
                .tooltip("默认值、生成列、CHECK 与排序规则"),
            )
            .when(create, |row| {
                row.child(
                    Button::new(("remove", index))
                        .small()
                        .ghost()
                        .label("移除")
                        .disabled(designer.columns.len() == 1)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if this.designer.columns.len() > 1
                                && index < this.designer.columns.len()
                            {
                                this.designer.columns.remove(index);
                                cx.notify();
                            }
                        })),
                )
            });
        v_flex().gap_1().child(main).when(column.expanded, |view| {
            let weak = cx.weak_entity();
            view.child(
                h_flex()
                    .gap_2()
                    .pl_3()
                    .flex_wrap()
                    .child(
                        Button::new(("default", index))
                            .outline()
                            .small()
                            .label(format!("{} ▾", DEFAULTS[column.default_type].0))
                            .dropdown_menu(move |menu, _, _| {
                                let mut menu = menu.scrollable(true);
                                for (n, (name, _)) in DEFAULTS.iter().enumerate() {
                                    let weak = weak.clone();
                                    menu = menu.item(PopupMenuItem::new(*name).on_click(
                                        move |_, _, cx| {
                                            let _ = weak.update(cx, |this, cx| {
                                                if index < this.designer.columns.len() {
                                                    this.designer.column_mut(index).default_type =
                                                        n;
                                                }
                                                cx.notify();
                                            });
                                        },
                                    ));
                                }
                                menu
                            }),
                    )
                    .when(!matches!(column.default_type, 0 | 1 | 5), |row| {
                        row.child(
                            div()
                                .min_w(px(128.))
                                .flex_1()
                                .child(Input::new(&column.expression).small()),
                        )
                    })
                    .child(
                        choice(
                            cx,
                            ("collation", index),
                            COLLATIONS[column.collation],
                            column.collation != 0,
                            move |v| {
                                let c = v.designer.column_mut(index);
                                c.collation = (c.collation + 1) % COLLATIONS.len();
                            },
                        )
                        .tooltip("切换排序规则"),
                    )
                    .child(
                        div()
                            .min_w(px(135.))
                            .flex_1()
                            .child(Input::new(&column.check).small()),
                    ),
            )
        })
    }

    pub(super) fn render_designer(&self, cx: &Context<Self>) -> Div {
        use Mode::*;
        let d = &self.designer;
        let mode = d.mode;
        let modes = h_flex().flex_wrap().gap_2().children(
            [
                (Create, "新建表"),
                (Index, "索引"),
                (Define, "视图与触发器"),
                (RenameTable, "重命名表"),
                (AddColumn, "添加列"),
                (RenameColumn, "重命名列"),
                (ChangeType, "修改类型"),
                (Reorder, "列顺序"),
                (Rebuild, "重建表"),
                (DropColumn, "删除列"),
                (DropObject, "删除对象"),
            ]
            .into_iter()
            .map(|(m, name)| {
                choice(cx, name, name, mode == m, move |view| {
                    let d = &mut view.designer;
                    d.mode = m;
                    d.replace = false;
                    if m == Define && d.object_kind == "table" {
                        d.object_kind = "view";
                    }
                })
            }),
        );
        v_flex()
            .gap_3()
            .child(modes)
            .when(!matches!(mode, Create | Define | DropObject), |view| {
                view.child(entry("目标表", &self.table))
            })
            .when(matches!(mode, Define | DropObject), |view| {
                view.child(
                    h_flex().gap_2().children(
                        [
                            ("table", "表"),
                            ("index", "索引"),
                            ("view", "视图"),
                            ("trigger", "触发器"),
                        ]
                        .into_iter()
                        .filter(|(k, _)| mode == DropObject || *k != "table")
                        .map(|(kind, name)| {
                            choice(cx, name, name, d.object_kind == kind, move |v| {
                                v.designer.object_kind = kind
                            })
                        }),
                    ),
                )
            })
            .when(
                matches!(mode, RenameColumn | DropColumn | ChangeType),
                |view| view.child(entry("原列名", &d.column)),
            )
            .when(
                matches!(
                    mode,
                    RenameTable | RenameColumn | Create | Index | Define | DropObject
                ),
                |view| {
                    view.child(entry(
                        match mode {
                            Create => "新表名",
                            Index => "索引名",
                            DropObject => "待删除名称",
                            Define => "对象名",
                            _ => "新名称",
                        },
                        &d.name,
                    ))
                },
            )
            .when(matches!(mode, Create | AddColumn), |view| {
                view.child(hint(
                    "点击类型切换，点击默认值设置类型、生成列、排序规则与 CHECK。",
                    cx,
                ))
                .children(
                    (0..if mode == Create { d.columns.len() } else { 1 })
                        .map(|i| self.column_controls(i, cx)),
                )
            })
            .when(mode == Create, |view| {
                view.child(
                    h_flex()
                        .gap_2()
                        .flex_wrap()
                        .child(
                            Button::new("add-field")
                                .small()
                                .outline()
                                .label("+ 添加列")
                                .disabled(d.columns.len() >= 256)
                                .on_click(cx.listener(|this, _, window, cx| {
                                    if this.designer.columns.len() < 256 {
                                        this.designer.columns.push(Column::new(false, window, cx));
                                        cx.notify();
                                    }
                                })),
                        )
                        .child(choice(cx, "strict", "STRICT", d.strict, |v| {
                            v.designer.strict ^= true
                        }))
                        .child(choice(
                            cx,
                            "autoincrement",
                            "AUTOINCREMENT",
                            d.auto_increment,
                            |v| v.designer.auto_increment ^= true,
                        ))
                        .child(choice(
                            cx,
                            "without-rowid",
                            "WITHOUT ROWID",
                            d.without_rowid,
                            |v| v.designer.without_rowid ^= true,
                        )),
                )
            })
            .when(mode == Create, |view| view.child(d.constraints.render(cx)))
            .when(mode == ChangeType, |view| {
                view.child(
                    h_flex()
                        .gap_2()
                        .flex_wrap()
                        .children(TYPES.iter().enumerate().map(|(i, name)| {
                            choice(cx, ("type", i), name, d.new_type == i, move |v| {
                                v.designer.new_type = i
                            })
                        })),
                )
            })
            .when(mode == Reorder, |v| v.child(entry("列顺序", &d.list)))
            .when(mode == Index, |view| {
                view.children(d.terms.iter().enumerate().map(|(n, term)| {
                    h_flex()
                        .gap_2()
                        .child(choice(
                            cx,
                            ("term-type", n),
                            if term.expression {
                                "表达式"
                            } else {
                                "字段"
                            },
                            term.expression,
                            move |v| v.designer.terms[n].expression ^= true,
                        ))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .child(Input::new(&term.value).small()),
                        )
                        .child(choice(
                            cx,
                            ("term-desc", n),
                            if term.descending { "降序" } else { "升序" },
                            term.descending,
                            move |v| v.designer.terms[n].descending ^= true,
                        ))
                        .child(
                            choice(cx, ("term-remove", n), "移除", false, move |v| {
                                if n < v.designer.terms.len() && v.designer.terms.len() > 1 {
                                    v.designer.terms.remove(n);
                                }
                            })
                            .disabled(d.terms.len() == 1),
                        )
                }))
                .child(
                    h_flex()
                        .gap_2()
                        .child(
                            Button::new("add-term")
                                .small()
                                .outline()
                                .label("+ 添加索引项")
                                .disabled(d.terms.len() >= 256)
                                .on_click(cx.listener(|this, _, win, cx| {
                                    if this.designer.terms.len() < 256 {
                                        this.designer.terms.push(Term::new(win, cx));
                                        cx.notify();
                                    }
                                })),
                        )
                        .child(choice(cx, "unique-index", "唯一索引", d.unique, |v| {
                            v.designer.unique ^= true
                        })),
                )
                .child(entry("筛选条件", &d.predicate))
            })
            .when(matches!(mode, Define | Rebuild), |view| {
                view.child(entry("完整定义", &d.ddl))
            })
            .when(matches!(mode, Define | Index), |view| {
                view.child(h_flex().child(choice(
                    cx,
                    "replace",
                    "替换已有对象",
                    d.replace,
                    |v| v.designer.replace ^= true,
                )))
            })
            .when(matches!(mode, ChangeType | Reorder | Rebuild), |view| {
                view.child(hint(
                    "将通过表重建完成。先检查依赖，再选择新备份文件，验证通过后提交。",
                    cx,
                ))
            })
            .child(
                h_flex()
                    .gap_3()
                    .when(mode != Create, |row| {
                        row.child(
                            Button::new("inspect")
                                .outline()
                                .label("读取当前结构")
                                .on_click(
                                    cx.listener(|this, _, win, cx| this.inspect_object(win, cx)),
                                ),
                        )
                    })
                    .child(
                        Button::new("preview-ddl")
                            .primary()
                            .label("预览 SQL 与影响范围")
                            .tooltip("Ctrl / Cmd + Enter")
                            .on_click(cx.listener(|this, _, win, cx| {
                                this.focus.focus(win);
                                this.preview_design(cx);
                            })),
                    )
                    .when(self.read_only, |row| {
                        row.child(hint("只读连接仅可预览", cx))
                    }),
            )
    }
}

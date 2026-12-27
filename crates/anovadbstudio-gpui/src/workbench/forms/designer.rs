//! Native controls build the same structured requests as advanced JSON.
//! Quoting, SQL generation, capability checks and review belong to the drivers.
use super::*;
use serde_json::{Value as Json, json};

type Operation = (&'static str, &'static str);
const COMMON: &[Operation] = &[
    ("createTable", "新建表"),
    ("renameTable", "重命名表"),
    ("dropTable", "删除表"),
    ("addColumn", "新增列"),
    ("renameColumn", "重命名列"),
    ("dropColumn", "删除列"),
    ("createIndex", "新建索引"),
    ("dropIndex", "删除索引"),
    ("addForeignKey", "添加外键"),
    ("createView", "新建视图"),
    ("replaceView", "替换视图"),
    ("dropView", "删除视图"),
];
const PG: &[Operation] = &[
    ("alterColumnType", "修改列类型"),
    ("setColumnNullability", "修改可空性"),
    ("addPrimaryKey", "添加主键"),
    ("addUnique", "添加唯一约束"),
    ("dropConstraint", "删除约束"),
    ("createSchema", "新建模式"),
    ("dropSchema", "删除模式"),
    ("createSequence", "新建序列"),
    ("dropSequence", "删除序列"),
];
const MYSQL: &[Operation] = &[
    ("createDatabase", "新建数据库"),
    ("dropForeignKey", "删除外键"),
    ("createTrigger", "新建触发器"),
    ("dropTrigger", "删除触发器"),
];

fn operations(pg: bool) -> impl Iterator<Item = Operation> {
    COMMON
        .iter()
        .chain(if pg { PG } else { MYSQL })
        .copied()
        .chain([("json", "高级 JSON")])
}

fn types(pg: bool) -> Field {
    let options = if pg {
        vec![
            "bigint",
            "integer",
            "text",
            "boolean",
            "date",
            "timestamp",
            "timestamptz",
            "time",
            "smallint",
            "numeric",
            "real",
            "double precision",
            "bytea",
            "uuid",
            "jsonb",
        ]
    } else {
        vec![
            "bigint",
            "integer",
            "varchar(255)",
            "text",
            "boolean",
            "date",
            "datetime",
            "timestamp",
            "decimal(18,2)",
            "blob",
            "varbinary(255)",
            "json",
            "bigint unsigned",
            "integer unsigned",
        ]
    };
    Field::Choice("列类型", options, 0)
}

fn column_fields(pg: bool, create: bool, first: bool) -> [Field; 3] {
    let mut roles = vec!["允许 NULL", "非空"];
    if create {
        roles.push("主键");
        if !pg {
            roles.push("自增主键");
        }
    }
    [
        Field::Text("列名", if first { "id" } else { "" }.into()),
        types(pg),
        Field::Choice("列约束", roles, if first { 2 } else { 0 }),
    ]
}

fn fields(pg: bool, kind: &str, ns: &str, table: &str) -> Vec<Field> {
    use Field::{Choice, Long, Text};
    if kind == "createDatabase" {
        return vec![Text("数据库名称", String::new())];
    }
    let mut f = vec![Text(
        if pg { "模式" } else { "数据库" },
        if kind == "createSchema" { "" } else { ns }.into(),
    )];
    let target = match kind {
        "createSchema" | "dropSchema" => return f,
        "createView" | "replaceView" | "dropView" => Text("视图名称", String::new()),
        "createSequence" | "dropSequence" => Text("序列名称", String::new()),
        "dropTrigger" => Text("触发器名称", String::new()),
        "dropIndex" if pg => Text("索引名称", String::new()),
        "createTable" => Text("新表名", "items".into()),
        _ => Text("表名", table.into()),
    };
    f.push(target);
    let name = |label| Text(label, String::new());
    let columns = || name("列名（逗号分隔）");
    match kind {
        "createTable" | "addColumn" => f.extend(column_fields(
            pg,
            kind == "createTable",
            kind == "createTable",
        )),
        "renameTable" => f.push(name("新表名")),
        "renameColumn" => f.extend([name("原列名"), name("新列名")]),
        "dropColumn" => f.push(name("列名")),
        "alterColumnType" => f.extend([name("列名"), types(true)]),
        "setColumnNullability" => {
            f.extend([name("列名"), Choice("可空性", vec!["允许 NULL", "非空"], 0)])
        }
        "createIndex" => f.extend([
            name("索引名"),
            columns(),
            Choice("索引类型", vec!["普通", "唯一"], 0),
        ]),
        "dropIndex" if !pg => f.push(name("索引名")),
        "addPrimaryKey" | "addUnique" => f.extend([name("约束名"), columns()]),
        "dropConstraint" | "dropForeignKey" => f.push(name("约束名")),
        "addForeignKey" => {
            f.extend([
                name("外键名"),
                columns(),
                Text("引用模式 / 数据库", ns.into()),
                name("引用表"),
                name("引用列（逗号分隔）"),
            ]);
            if !pg {
                f.push(Choice("删除时", vec!["限制", "级联", "置空", "不操作"], 0));
            }
        }
        "createView" | "replaceView" => f.push(Long("SELECT 查询", String::new())),
        "createTrigger" => f.extend([
            name("触发器名"),
            Choice("事件", vec!["插入前", "更新前"], 0),
            name("目标列"),
            Choice("值类型", vec!["文本", "整数", "NULL"], 0),
            name("赋值"),
        ]),
        _ => {}
    }
    f
}

fn column(pg: bool, c: &[String]) -> Outcome<Json> {
    let [name, ty, role] = c else {
        return Err("列定义不完整".into());
    };
    if name.trim().is_empty() {
        return Err("请输入列名".into());
    }
    let nullable = role == "允许 NULL";
    if pg {
        let ty = if ty == "double precision" {
            "doublePrecision"
        } else {
            ty
        };
        return Ok(json!({"name":name,"columnType":ty,"notNull":!nullable}));
    }
    let ty = match ty.as_str() {
        "bigint" | "bigint unsigned" => {
            json!({"type":"bigInt","unsigned":ty.ends_with("unsigned")})
        }
        "integer" | "integer unsigned" => {
            json!({"type":"integer","unsigned":ty.ends_with("unsigned")})
        }
        "varchar(255)" => json!({"type":"varchar","length":255}),
        "varbinary(255)" => json!({"type":"varbinary","length":255}),
        "decimal(18,2)" => json!({"type":"decimal","precision":18,"scale":2}),
        "datetime" => json!({"type":"dateTime"}),
        _ => json!({"type":ty}),
    };
    Ok(json!({"name":name,"dataType":ty,"nullable":nullable,"autoIncrement":role=="自增主键"}))
}

fn names(s: &str) -> Outcome<Vec<&str>> {
    let names: Vec<_> = s.split([',', '，']).map(str::trim).collect();
    if names.iter().any(|n| n.is_empty()) {
        return Err("请填写列名，多列用逗号分隔".into());
    }
    Ok(names)
}

fn encode(pg: bool, kind: &str, v: &[String]) -> Outcome<String> {
    let mut change = json!({"kind":kind});
    let mut request = json!({"namespace":v[0]});
    if pg {
        match kind {
            "createSchema" | "dropSchema" => {}
            "createView" | "replaceView" | "dropView" | "createSequence" | "dropSequence"
            | "dropIndex" => change["name"] = json!(v[1]),
            _ => change["table"] = json!(v[1]),
        }
    } else {
        request["name"] = json!(if kind == "createDatabase" {
            &v[0]
        } else {
            &v[1]
        });
    }
    match kind {
        "createTable" => {
            let mut pk = vec![];
            let mut columns = vec![];
            for c in v[2..].chunks(3) {
                columns.push(column(pg, c)?);
                if c[2].ends_with("主键") {
                    pk.push(&c[0]);
                }
            }
            change["columns"] = Json::Array(columns);
            change["primaryKey"] = json!(pk);
            if !pg {
                change["engine"] = json!("innoDb");
            }
        }
        "addColumn" => change["column"] = column(pg, &v[2..])?,
        "renameTable" => change[if pg { "name" } else { "newName" }] = json!(v[2]),
        "renameColumn" | "dropColumn" | "alterColumnType" | "setColumnNullability" => {
            change["column"] = json!(v[2]);
            match kind {
                "renameColumn" => change[if pg { "name" } else { "newName" }] = json!(v[3]),
                "alterColumnType" => {
                    change["columnType"] = json!(if v[3] == "double precision" {
                        "doublePrecision"
                    } else {
                        &v[3]
                    })
                }
                "setColumnNullability" => change["notNull"] = json!(v[3] == "非空"),
                _ => {}
            }
        }
        "createIndex" => {
            change[if pg { "name" } else { "indexName" }] = json!(v[2]);
            let cols = names(&v[3])?;
            change["columns"] = if pg {
                json!(cols)
            } else {
                Json::Array(
                    cols.iter()
                        .map(|n| json!({"name":n,"descending":false}))
                        .collect(),
                )
            };
            change["unique"] = json!(v[4] == "唯一");
        }
        "dropIndex" if !pg => change["indexName"] = json!(v[2]),
        "addPrimaryKey" | "addUnique" | "addForeignKey" => {
            change[if pg { "name" } else { "constraintName" }] = json!(v[2]);
            let cols = names(&v[3])?;
            change["columns"] = json!(cols);
            if kind == "addForeignKey" {
                let targets = names(&v[6])?;
                if targets.len() != cols.len() {
                    return Err("外键与引用列的数量须相同".into());
                }
                change[if pg {
                    "targetNamespace"
                } else {
                    "referencedNamespace"
                }] = json!(v[4]);
                change[if pg { "targetTable" } else { "referencedTable" }] = json!(v[5]);
                change[if pg {
                    "targetColumns"
                } else {
                    "referencedColumns"
                }] = json!(targets);
                if !pg {
                    change["onDelete"] = json!(match v[7].as_str() {
                        "级联" => "cascade",
                        "置空" => "setNull",
                        "不操作" => "noAction",
                        _ => "restrict",
                    });
                }
            }
        }
        "dropConstraint" | "dropForeignKey" => {
            change[if pg { "name" } else { "constraintName" }] = json!(v[2])
        }
        "createView" | "replaceView" => {
            change[if pg { "query" } else { "selectSql" }] = json!(v[2])
        }
        "createTrigger" => {
            change["triggerName"] = json!(v[2]);
            change["event"] = json!(if v[3] == "更新前" {
                "beforeUpdate"
            } else {
                "beforeInsert"
            });
            change["column"] = json!(v[4]);
            change["value"] = match v[5].as_str() {
                "NULL" => json!({"type":"null"}),
                "整数" => json!({"type":"integer","value":v[6]}),
                _ => json!({"type":"text","value":v[6]}),
            };
        }
        _ => {}
    }
    request["change"] = change;
    Ok(format!("{request:#}"))
}

impl Workbench {
    fn design_pg(&self) -> bool {
        matches!(self.active().map(|ws|&ws.db),Some(Database::Server(db)) if db.dialect()==Dialect::PostgreSql)
    }

    pub(super) fn design_menu(&mut self, win: &mut Window, cx: &mut Context<Self>) {
        self.select_design(None, win, cx);
    }

    pub(in crate::workbench) fn design_object(
        &mut self,
        namespace: String,
        table: String,
        win: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.select_design(Some((namespace, table)), win, cx);
    }

    fn select_design(
        &mut self,
        target: Option<(String, String)>,
        win: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let pg = self.design_pg();
        let description = if pg {
            "PostgreSQL · 使用独立事务。所有操作须先预览再确认。"
        } else {
            "MySQL / MariaDB · DDL 将隐式提交，不能通过回滚撤销。请先备份。"
        };
        let options = operations(pg).map(|(_, label)| label).collect();
        let (title, selected) = if let Some((ns, table)) = &target {
            (
                format!("结构设计 · {ns}.{table}"),
                operations(pg)
                    .position(|(kind, _)| kind == "addColumn")
                    .unwrap_or_default(),
            )
        } else {
            ("结构设计".into(), 0)
        };
        self.form(
            title,
            description,
            vec![Field::Choice("变更类型", options, selected)],
            ("下一步", Form::ChooseDesign(target)),
            win,
            cx,
        );
    }

    pub(super) fn design_fields(
        &mut self,
        choice: &str,
        target: Option<&(String, String)>,
        win: &mut Window,
        cx: &mut Context<Self>,
    ) -> Outcome<()> {
        let ws = self.active().ok_or("未连接远程数据库")?;
        let Database::Server(db) = &ws.db else {
            return Err("未连接远程数据库".into());
        };
        let pg = self.design_pg();
        let (kind, title) = operations(pg)
            .find(|(_, label)| *label == choice)
            .ok_or("不支持此操作")?;
        let req = ws.output.table.as_ref();
        let ns = target
            .map(|(namespace, _)| namespace.as_str())
            .or_else(|| req.map(|r| r.namespace.as_str()))
            .unwrap_or_else(|| {
                if pg {
                    "public"
                } else {
                    ws.schema
                        .namespaces
                        .first()
                        .map(String::as_str)
                        .unwrap_or_default()
                }
            });
        let table = target
            .map(|(_, table)| table.as_str())
            .or_else(|| req.map(|r| r.table.as_str()))
            .unwrap_or_default();
        if kind == "json" {
            let json = if target.is_some() {
                encode(
                    pg,
                    "addColumn",
                    &[
                        ns.into(),
                        table.into(),
                        "new_column".into(),
                        "text".into(),
                        "允许 NULL".into(),
                    ],
                )?
            } else {
                remote::schema_example(db.dialect(), ns)
            };
            self.advanced_schema(json, win, cx);
        } else {
            self.form(
                format!("结构设计 · {title}"),
                "请填写原始名称，不要添加 SQL 引号。高级 JSON 支持更多选项。",
                fields(pg, kind, ns, table),
                ("预览 SQL", Form::Design(kind)),
                win,
                cx,
            );
        }
        Ok(())
    }

    fn advanced_schema(&mut self, json: String, win: &mut Window, cx: &mut Context<Self>) {
        self.form(
            "结构设计 · 高级 JSON",
            "输入驱动支持的变更请求。生成预览不会修改数据库。",
            vec![Field::Long("结构变更 JSON", json)],
            ("预览 SQL", Form::Schema),
            win,
            cx,
        );
    }

    pub(super) fn design_preview(
        &mut self,
        kind: &str,
        values: &[String],
        win: &mut Window,
        cx: &mut Context<Self>,
    ) -> Outcome<()> {
        let json = encode(self.design_pg(), kind, values)?;
        self.remote_preview(Some(json), win, cx);
        Ok(())
    }

    pub(super) fn designer_actions(
        &self,
        kind: &'static str,
        d: &Dialog,
        cx: &Context<Self>,
    ) -> Div {
        let pg = self.design_pg();
        let count = d.fields.len().saturating_sub(2) / 3;
        h_flex()
            .gap_2()
            .when(kind == "createTable", |row| {
                row.when(count < 32, |r| {
                    r.child(
                        Button::new("add-column")
                            .small()
                            .outline()
                            .label("添加列")
                            .on_click(cx.listener(move |this, _, win, cx| {
                                if let Some(d) = this.dialog.as_mut() {
                                    let start = d.fields.len();
                                    d.fields.extend(
                                        column_fields(pg, true, false)
                                            .into_iter()
                                            .map(|f| Entry::new(f, win, cx)),
                                    );
                                    d.fields[start].input.update(cx, |i, cx| i.focus(win, cx));
                                    cx.notify();
                                }
                            })),
                    )
                })
                .when(count > 1, |r| {
                    r.child(
                        Button::new("remove-column")
                            .small()
                            .outline()
                            .label("移除末列")
                            .on_click(cx.listener(|this, _, _, cx| {
                                if let Some(d) = this.dialog.as_mut() {
                                    d.fields.truncate(d.fields.len().saturating_sub(3));
                                    cx.notify();
                                }
                            })),
                    )
                })
            })
            .child(
                Button::new("advanced-json")
                    .small()
                    .outline()
                    .label("编辑 JSON")
                    .on_click(cx.listener(move |this, _, win, cx| {
                        let Some(d) = this.dialog.as_ref() else {
                            return;
                        };
                        match encode(pg, kind, &d.values(cx, false)) {
                            Ok(json) => {
                                let previous = this.dialog.take();
                                this.advanced_schema(json, win, cx);
                                if let Some(d) = this.dialog.as_mut() {
                                    d.previous = previous.map(Box::new);
                                }
                            }
                            Err(e) => {
                                this.error(e);
                                cx.notify();
                            }
                        }
                    })),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use anovadbstudio_driver_mysql::ddl as mysql;
    use anovadbstudio_driver_pg::ddl as pg;

    fn values(pg: bool, kind: &str) -> Vec<String> {
        fields(pg, kind, "schema 名", "table\"name")
            .into_iter()
            .map(|field| match field {
                Field::Choice(_, options, n) => options[n].into(),
                Field::Text(_, default) if !default.is_empty() => default,
                Field::Long(..) => "SELECT 1".into(),
                _ => "example".into(),
            })
            .collect()
    }

    fn assert_contract(pg: bool, json: &str) {
        if pg {
            serde_json::from_str::<pg::DdlRequest>(json).unwrap();
        } else {
            serde_json::from_str::<mysql::DdlRequest>(json).unwrap();
        }
    }

    #[::core::prelude::v1::test]
    fn every_guided_action_deserializes_with_the_driver() {
        for pg in [false, true] {
            for (kind, _) in operations(pg).filter(|(kind, _)| *kind != "json") {
                let json = encode(pg, kind, &values(pg, kind)).unwrap();
                assert_contract(pg, &json);
                let parsed: Json = serde_json::from_str(&json).unwrap();
                assert_eq!(parsed["change"]["kind"], kind);
            }
        }
    }

    #[::core::prelude::v1::test]
    fn multi_column_editor_preserves_names_and_all_type_options() {
        for pg in [false, true] {
            let mut v = values(pg, "createTable");
            let Field::Choice(_, options, _) = types(pg) else {
                unreachable!()
            };
            for (ix, ty) in options.iter().enumerate() {
                v.extend([format!("名字,\"{ix}"), ty.to_string(), "允许 NULL".into()]);
            }
            let json = encode(pg, "createTable", &v).unwrap();
            assert_contract(pg, &json);
            let parsed: Json = serde_json::from_str(&json).unwrap();
            let change = &parsed["change"];
            assert_eq!(change["columns"][1]["name"], "名字,\"0");
            assert_eq!(change["primaryKey"], json!(["id"]));
        }
    }

    #[::core::prelude::v1::test]
    fn malformed_foreign_key_lists_block_preview() {
        let mut v = values(true, "addForeignKey");
        v[3] = "first, second".into();
        assert!(encode(true, "addForeignKey", &v).is_err());
        v[6] = "another, ".into();
        assert!(encode(true, "addForeignKey", &v).is_err());
        v[6] = "c，d".into();
        assert_contract(true, &encode(true, "addForeignKey", &v).unwrap());
    }
}

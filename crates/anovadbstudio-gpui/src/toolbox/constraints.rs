//! Optional constraints for the table designer. Resolve local names when
//! building the draft so removing a column cannot silently retarget a key.
use super::*;
use anovadbstudio_driver_sqlite::ddl::{ColumnDefinition, ForeignKeyDefinition, ReferentialAction};

const ACTIONS: [&str; 5] = [
    "NO ACTION",
    "RESTRICT",
    "CASCADE",
    "SET NULL",
    "SET DEFAULT",
];

fn action(index: usize) -> ReferentialAction {
    match index {
        1 => ReferentialAction::Restrict,
        2 => ReferentialAction::Cascade,
        3 => ReferentialAction::SetNull,
        4 => ReferentialAction::SetDefault,
        _ => ReferentialAction::NoAction,
    }
}

struct ForeignKey {
    local: Entity<InputState>,
    target: Entity<InputState>,
    remote: Entity<InputState>,
    update: usize,
    delete: usize,
    deferred: bool,
}

impl ForeignKey {
    fn new(window: &mut Window, cx: &mut App) -> Self {
        Self {
            local: field(String::new(), "本表列名，每行一列", 2, window, cx),
            target: field(String::new(), "引用表名", 1, window, cx),
            remote: field(
                String::new(),
                "目标列，每行一列，留空引用主键",
                2,
                window,
                cx,
            ),
            update: 0,
            delete: 0,
            deferred: false,
        }
    }

    fn definition(&self, columns: &[ColumnDefinition], cx: &App) -> Outcome<ForeignKeyDefinition> {
        let local = self.local.read(cx).value();
        let columns = local
            .lines()
            .map(|name| {
                columns
                    .iter()
                    .position(|c| c.name.eq_ignore_ascii_case(name))
                    .ok_or_else(|| format!("本表没有名为 {name:?} 的列"))
            })
            .collect::<Outcome<_>>()?;
        Ok(ForeignKeyDefinition {
            columns,
            target_table: self.target.read(cx).value().to_string(),
            target_columns: self
                .remote
                .read(cx)
                .value()
                .lines()
                .map(str::to_owned)
                .collect(),
            on_update: action(self.update),
            on_delete: action(self.delete),
            deferred: self.deferred,
        })
    }
}

pub(super) struct Constraints {
    keys: Vec<ForeignKey>,
    checks: Entity<InputState>,
    expanded: bool,
}

impl Constraints {
    pub fn new(window: &mut Window, cx: &mut App) -> Self {
        Self {
            keys: vec![],
            checks: field(
                String::new(),
                "每行一个 CHECK 表达式，例如 price >= 0",
                2,
                window,
                cx,
            ),
            expanded: false,
        }
    }

    pub fn definitions(
        &self,
        columns: &[ColumnDefinition],
        cx: &App,
    ) -> Outcome<(Vec<ForeignKeyDefinition>, Vec<String>)> {
        let keys = self
            .keys
            .iter()
            .map(|key| key.definition(columns, cx))
            .collect::<Outcome<_>>()?;
        let checks = self
            .checks
            .read(cx)
            .value()
            .lines()
            .filter(|s| !s.trim().is_empty())
            .map(str::to_owned)
            .collect();
        Ok((keys, checks))
    }

    pub fn render(&self, cx: &Context<Toolbox>) -> Div {
        v_flex()
            .gap_2()
            .child(h_flex().child(choice(
                cx,
                "constraints",
                "外键与 CHECK",
                self.expanded,
                |view| view.designer.constraints.expanded ^= true,
            )))
            .when(self.expanded, |view| {
                view.child(entry("表约束", &self.checks))
                    .children(self.keys.iter().enumerate().map(|(i, key)| {
                        v_flex()
                            .p_3()
                            .gap_2()
                            .border_1()
                            .border_color(cx.theme().border)
                            .rounded_md()
                            .child(
                                h_flex()
                                    .gap_2()
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .child(Input::new(&key.local).small()),
                                    )
                                    .child("→")
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .child(Input::new(&key.target).small()),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .child(Input::new(&key.remote).small()),
                                    ),
                            )
                            .child(
                                h_flex()
                                    .gap_2()
                                    .flex_wrap()
                                    .child("更新")
                                    .child(choice(
                                        cx,
                                        ("fk-update", i),
                                        ACTIONS[key.update],
                                        false,
                                        move |view| {
                                            let k = &mut view.designer.constraints.keys[i];
                                            k.update = (k.update + 1) % ACTIONS.len();
                                        },
                                    ))
                                    .child("删除")
                                    .child(choice(
                                        cx,
                                        ("fk-delete", i),
                                        ACTIONS[key.delete],
                                        false,
                                        move |view| {
                                            let k = &mut view.designer.constraints.keys[i];
                                            k.delete = (k.delete + 1) % ACTIONS.len();
                                        },
                                    ))
                                    .child(choice(
                                        cx,
                                        ("fk-deferred", i),
                                        "延迟检查",
                                        key.deferred,
                                        move |v| v.designer.constraints.keys[i].deferred ^= true,
                                    ))
                                    .child(choice(
                                        cx,
                                        ("fk-remove", i),
                                        "移除外键",
                                        false,
                                        move |view| {
                                            view.designer.constraints.keys.remove(i);
                                        },
                                    )),
                            )
                    }))
                    .child(
                        h_flex().child(
                            Button::new("add-fk")
                                .small()
                                .outline()
                                .label("+ 添加外键")
                                .disabled(self.keys.len() >= 256)
                                .on_click(cx.listener(|view, _, window, cx| {
                                    if view.designer.constraints.keys.len() < 256 {
                                        view.designer
                                            .constraints
                                            .keys
                                            .push(ForeignKey::new(window, cx));
                                        cx.notify();
                                    }
                                })),
                        ),
                    )
            })
    }
}

use super::*;
use crate::model::BrowseRequest;
use anovadbstudio_driver_sqlite::{
    browse::{Filter, TableRequest},
    tools::{Conflict, DumpMode, Encoding, Escape, Quote, RecordFormat, RecordOptions},
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Table,
    Current,
    Result,
    Import,
    Dump,
    Script,
}

impl Mode {
    fn save(self) -> bool {
        matches!(
            self,
            Self::Table | Self::Current | Self::Result | Self::Dump
        )
    }

    fn records(self) -> bool {
        matches!(
            self,
            Self::Table | Self::Current | Self::Result | Self::Import
        )
    }
}

pub(super) struct Transfer {
    mode: Mode,
    result_id: Option<String>,
    current: Option<(BrowseRequest, Option<Filter>)>,
    format: RecordFormat,
    encoding: Encoding,
    quote: Quote,
    escape: Escape,
    dump_mode: DumpMode,
    header: bool,
    protect: bool,
    skip: bool,
    all_tables: bool,
    mapping: Entity<InputState>,
    projection: Entity<InputState>,
    null: Entity<InputState>,
    separator: Entity<InputState>,
}

fn exported_columns(input: &str) -> Outcome<Vec<usize>> {
    if input.trim().is_empty() {
        return Ok(Vec::new());
    }
    if input.len() > 16 * 1024 {
        return Err("选择的列过多".into());
    }
    input
        .split(',')
        .map(|s| {
            s.trim()
                .parse::<usize>()
                .ok()
                .and_then(|n| n.checked_sub(1))
                .ok_or_else(|| "请使用逗号分隔从 1 开始的列序号".into())
        })
        .collect()
}

fn imported_columns(input: &str) -> Outcome<Vec<String>> {
    if input.trim().is_empty() {
        return Ok(Vec::new());
    }
    if input.len() > 256 * 1024 {
        return Err("列映射超过 256 KiB".into());
    }
    serde_json::from_str(input).map_err(|_| "列映射应为 JSON 字符串数组".into())
}

impl Transfer {
    pub fn new(result_id: Option<String>, window: &mut Window, cx: &mut App) -> Self {
        Self {
            mode: if result_id.is_some() {
                Mode::Result
            } else {
                Mode::Table
            },
            result_id,
            current: None,
            format: RecordFormat::Csv,
            encoding: Encoding::Utf8,
            quote: Quote::Double,
            escape: Escape::DoubleQuote,
            dump_mode: DumpMode::All,
            header: true,
            protect: false,
            skip: false,
            all_tables: true,
            mapping: field(
                String::new(),
                r#"留空自动匹配，或填写 ["id","","姓名"]，空字符串跳过对应列"#,
                1,
                window,
                cx,
            ),
            projection: field(
                String::new(),
                "全部列，或按列序号选择，如 1,3,4",
                1,
                window,
                cx,
            ),
            null: field(r"\N".into(), "NULL 标记", 1, window, cx),
            separator: field(String::new(), "留空使用格式默认分隔符", 1, window, cx),
        }
    }

    fn delimited(&self) -> bool {
        matches!(self.format, RecordFormat::Csv | RecordFormat::Tsv)
    }

    pub fn set_source(&mut self, request: BrowseRequest, filter: Option<Filter>) {
        if request.sort.is_some() || request.filter.is_some() || filter.is_some() {
            self.current = Some((request, filter));
            self.mode = Mode::Current;
        }
    }

    pub fn clear_result(&mut self) {
        self.result_id = None;
        self.current = None;
        if matches!(self.mode, Mode::Result | Mode::Current) {
            self.mode = Mode::Table;
        }
    }

    fn options(&self, cx: &App) -> RecordOptions {
        let delimiter = self.separator.read(cx).value();
        RecordOptions {
            format: self.format,
            encoding: if self.delimited() {
                self.encoding
            } else {
                Encoding::Utf8
            },
            delimiter: (self.delimited() && !delimiter.is_empty()).then(|| delimiter.to_string()),
            null_token: if self.delimited() {
                self.null.read(cx).value().to_string()
            } else {
                r"\N".into()
            },
            header: self.header,
            spreadsheet_safe: self.mode.save() && self.delimited() && self.protect,
            quote: self.quote,
            escape: self.escape,
        }
    }

    fn request(&self, table: String, path: PathBuf, cx: &App) -> Outcome<Work> {
        if table.is_empty()
            && (matches!(self.mode, Mode::Table | Mode::Import)
                || (self.mode == Mode::Dump && !self.all_tables))
        {
            return Err("请先指定表名".into());
        }
        let columns = || exported_columns(&self.projection.read(cx).value());
        Ok(match self.mode {
            Mode::Current => {
                let (request, filter) = self
                    .current
                    .as_ref()
                    .ok_or("当前筛选已失效，请重新打开表")?;
                Work::Tool(ToolRequest::ExportTable {
                    table: crate::sqlite::table_request(request.clone(), filter.clone()),
                    columns: columns()?,
                    options: self.options(cx),
                    path,
                })
            }
            Mode::Table => Work::Tool(ToolRequest::ExportTable {
                table: TableRequest {
                    schema: "main".into(),
                    table,
                    sort: None,
                    filter: None,
                },
                columns: columns()?,
                options: self.options(cx),
                path,
            }),
            Mode::Result => Work::Tool(ToolRequest::ExportResult {
                session_id: self.result_id.clone().ok_or("没有可导出的结果快照")?,
                columns: columns()?,
                options: self.options(cx),
                path,
            }),
            Mode::Dump => Work::Tool(ToolRequest::Dump {
                tables: if self.all_tables { vec![] } else { vec![table] },
                mode: self.dump_mode,
                path,
            }),
            Mode::Script => Work::Import(ToolRequest::ImportSql(path)),
            Mode::Import => Work::Import(ToolRequest::ImportRecords {
                table,
                path,
                columns: imported_columns(&self.mapping.read(cx).value())?,
                conflict: if self.skip {
                    Conflict::Ignore
                } else {
                    Conflict::Abort
                },
                options: self.options(cx),
                preview: false,
            }),
        })
    }
}

impl Toolbox {
    pub(super) fn render_transfer(&self, cx: &Context<Self>) -> Div {
        let t = &self.transfer;
        let save = t.mode.save();
        let ext = if t.mode.records() {
            t.format.extension()
        } else {
            "sql"
        };
        let needs_table =
            matches!(t.mode, Mode::Table | Mode::Import) || (t.mode == Mode::Dump && !t.all_tables);
        let modes = h_flex().gap_2().flex_wrap().children(
            [
                (Mode::Current, "按当前条件导出"),
                (Mode::Table, "导出整表"),
                (Mode::Result, "导出查询结果"),
                (Mode::Import, "导入记录"),
                (Mode::Dump, "导出 SQL"),
                (Mode::Script, "导入 SQL"),
            ]
            .into_iter()
            .filter(|(mode, _)| *mode != Mode::Current || t.current.is_some())
            .map(|(mode, name)| {
                let disabled = (!mode.save() && self.read_only)
                    || (mode == Mode::Result && t.result_id.is_none());
                choice(cx, name, name, t.mode == mode, move |view| {
                    view.transfer.mode = mode
                })
                .disabled(disabled)
            }),
        );
        v_flex()
            .gap_3()
            .child(modes)
            .when(t.mode == Mode::Dump, |view| {
                view.child(
                    h_flex()
                        .gap_2()
                        .child(choice(cx, "all-tables", "所有表", t.all_tables, |v| {
                            v.transfer.all_tables = true
                        }))
                        .child(choice(cx, "one-table", "指定表", !t.all_tables, |v| {
                            v.transfer.all_tables = false
                        })),
                )
                .child(
                    h_flex().gap_2().children(
                        [
                            (DumpMode::All, "结构和数据"),
                            (DumpMode::Structure, "仅结构"),
                            (DumpMode::Data, "仅数据"),
                        ]
                        .into_iter()
                        .map(|(mode, name)| {
                            choice(cx, name, name, t.dump_mode == mode, move |v| {
                                v.transfer.dump_mode = mode
                            })
                        }),
                    ),
                )
            })
            .when(needs_table, |view| view.child(entry("表名", &self.table)))
            .when(t.mode.records(), |view| {
                view.child(
                    h_flex()
                        .gap_2()
                        .flex_wrap()
                        .children(
                            [
                                (RecordFormat::Csv, "CSV"),
                                (RecordFormat::Tsv, "TSV"),
                                (RecordFormat::Json, "JSON"),
                                (RecordFormat::JsonLines, "JSONL"),
                            ]
                            .into_iter()
                            .map(|(format, name)| {
                                choice(cx, name, name, t.format == format, move |v| {
                                    v.transfer.format = format
                                })
                            }),
                        )
                        .child(choice(cx, "headers", "首行为列名", t.header, |v| {
                            v.transfer.header = !v.transfer.header
                        })),
                )
                .when(t.delimited(), |view| {
                    view.child(
                        h_flex()
                            .gap_2()
                            .flex_wrap()
                            .children(
                                [
                                    (Encoding::Utf8, "UTF-8"),
                                    (Encoding::Utf8Bom, "UTF-8 BOM"),
                                    (Encoding::Latin1, "Latin-1"),
                                ]
                                .into_iter()
                                .map(|(encoding, name)| {
                                    choice(cx, name, name, t.encoding == encoding, move |v| {
                                        v.transfer.encoding = encoding
                                    })
                                }),
                            )
                            .when(save, |row| {
                                row.child(choice(
                                    cx,
                                    "formula-safe",
                                    "防护表格公式",
                                    t.protect,
                                    |v| v.transfer.protect = !v.transfer.protect,
                                ))
                            }),
                    )
                    .child(entry("NULL 标记", &t.null))
                    .child(entry("分隔符", &t.separator))
                    .child(
                        h_flex()
                            .gap_2()
                            .flex_wrap()
                            .child(choice(
                                cx,
                                "double-quote",
                                "双引号",
                                matches!(t.quote, Quote::Double),
                                |v| v.transfer.quote = Quote::Double,
                            ))
                            .child(choice(
                                cx,
                                "single-quote",
                                "单引号",
                                matches!(t.quote, Quote::Single),
                                |v| v.transfer.quote = Quote::Single,
                            ))
                            .child(div().w_2())
                            .child(choice(
                                cx,
                                "double-escape",
                                "重复引号转义",
                                t.escape == Escape::DoubleQuote,
                                |v| v.transfer.escape = Escape::DoubleQuote,
                            ))
                            .child(choice(
                                cx,
                                "backslash-escape",
                                "反斜杠转义",
                                t.escape == Escape::Backslash,
                                |v| v.transfer.escape = Escape::Backslash,
                            )),
                    )
                    .when(save, |view| {
                        view.child(hint(
                            if t.protect {
                                "将转义可能被表格软件解析为公式的值，文本可能改变。"
                            } else {
                                "用表格软件打开不可信数据时，建议启用公式防护。"
                            },
                            cx,
                        ))
                    })
                })
                .when(save, |view| view.child(entry("导出列", &t.projection)))
            })
            .when(t.mode == Mode::Table, |view| {
                view.child(hint("导出表中全部行，不应用浏览器的筛选、排序或分页。", cx))
            })
            .when(t.mode == Mode::Current, |view| {
                if let Some((req, _)) = &t.current {
                    view.child(hint(
                        format!(
                            "导出 main.{:?} 中符合当前筛选及排序条件的所有记录，跨越全部分页。",
                            req.table
                        ),
                        cx,
                    ))
                } else {
                    view
                }
            })
            .when(t.mode == Mode::Result, |view| {
                view.child(hint(
                    "导出打开工具时选中的完整结果快照。若快照过期或存在截断值，将停止导出。",
                    cx,
                ))
            })
            .when(t.mode == Mode::Import, |view| {
                view.child(entry("目标列", &t.mapping)).child(
                    h_flex()
                        .gap_2()
                        .child(choice(cx, "abort", "冲突时回滚", !t.skip, |v| {
                            v.transfer.skip = false
                        }))
                        .child(choice(cx, "skip", "跳过可忽略冲突", t.skip, |v| {
                            v.transfer.skip = true
                        })),
                )
            })
            .when(t.mode == Mode::Script, |view| {
                view.child(hint(
                    "仅导入可信 SQL 脚本。文件将在单个事务中执行，不允许独立事务或附加其他数据库。",
                    cx,
                ))
            })
            .when(save, |view| {
                view.child(hint("输出到新文件，已存在的文件会保留。", cx))
            })
            .child(
                h_flex().gap_2().child(
                    Button::new("transfer")
                        .primary()
                        .label(if save {
                            "选择保存位置并导出"
                        } else if t.mode == Mode::Import {
                            "选择文件并预览"
                        } else {
                            "选择 SQL 文件"
                        })
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if needs_table && this.table.read(cx).value().is_empty() {
                                this.run(Err("请先指定表名".into()), cx);
                                return;
                            }
                            this.pick(
                                save,
                                ext,
                                if save {
                                    "导出到新文件"
                                } else {
                                    "选择导入文件"
                                },
                                cx,
                                |this, path, cx| {
                                    let request = this.transfer.request(
                                        this.table.read(cx).value().to_string(),
                                        path,
                                        cx,
                                    );
                                    this.run(request, cx);
                                },
                            );
                        })),
                ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::{exported_columns, imported_columns};

    #[test]
    fn projection_uses_positions_and_mapping_preserves_names() {
        assert_eq!(exported_columns("3, 1,2").unwrap(), [2, 0, 1]);
        assert!(exported_columns("0,1").is_err());
        assert!(exported_columns("1,-2").is_err());
        assert_eq!(
            imported_columns(r#"["主键","a,b",""," 名 "]"#).unwrap(),
            ["主键", "a,b", "", " 名 "]
        );
        assert!(imported_columns(r#"["id",null]"#).is_err());
    }
}

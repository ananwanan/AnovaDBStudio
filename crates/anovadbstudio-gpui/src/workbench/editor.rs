use super::*;
use anovadbstudio_core::MAX_SQL_BYTES;
use gpui::{EntityInputHandler, Task};
use gpui_component::input::{CompletionProvider, Rope, RopeExt};
use lsp_types::{CompletionContext, CompletionItem, CompletionItemKind, CompletionResponse};
use std::io::{Read, Write};
use std::path::Path;

pub(super) struct Editor {
    pub input: Entity<InputState>,
    pub title: String,
    pub saved: String,
    pub(super) dirty_indicator: bool,
}

pub(super) struct Vocabulary(Vec<(String, String, CompletionItemKind)>);

pub(super) struct Origin {
    original: Rope,
    start: usize,
}

impl Origin {
    pub(super) fn locate(self, offset: usize, editor: &Editor, win: &mut Window, cx: &mut App) {
        editor.input.update(cx, |input, cx| {
            if input.text() != &self.original {
                return;
            }
            let byte = self
                .original
                .offset_utf16_to_offset(self.start.saturating_add(offset));
            input.set_cursor_position(self.original.offset_to_position(byte), win, cx);
        });
    }
}

impl CompletionProvider for Vocabulary {
    fn completions(
        &self,
        text: &Rope,
        offset: usize,
        _: CompletionContext,
        _: &mut Window,
        _: &mut Context<InputState>,
    ) -> Task<anyhow::Result<CompletionResponse>> {
        let prefix = text
            .chars_at(offset)
            .reversed()
            .take_while(|c| c.is_alphanumeric() || *c == '_')
            .take(128)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect::<String>()
            .to_lowercase();
        let items = self
            .0
            .iter()
            .skip(self.0.partition_point(|(key, ..)| key < &prefix))
            .take_while(|(key, ..)| key.starts_with(&prefix))
            .take(64)
            .map(|(_, label, kind)| CompletionItem {
                label: label.clone(),
                kind: Some(*kind),
                ..Default::default()
            })
            .collect();
        Task::ready(Ok(CompletionResponse::Array(items)))
    }
    fn is_completion_trigger(&self, _: usize, new_text: &str, _: &mut Context<InputState>) -> bool {
        new_text.len() <= 4
            && new_text.ends_with(|c: char| c.is_alphanumeric() || c == '_' || c == '.')
    }
}

impl Editor {
    pub fn new(
        title: String,
        initial: String,
        window: &mut Window,
        cx: &mut Context<Workbench>,
    ) -> Self {
        let input = cx.new(|cx| {
            InputState::new(window, cx)
                .code_editor("sql")
                .line_number(true)
                .searchable(true)
                .soft_wrap(false)
                .placeholder("输入 SQL，或从对象浏览器选择表…")
                .default_value(initial.clone())
        });
        // Only redraw the tab strip when the dirty indicator changes.

        cx.subscribe(&input, move |studio, input, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change)
                && let Some(editor) = studio
                    .sessions
                    .get_mut(studio.current)
                    .and_then(|ws| ws.tabs.iter_mut().find(|t| t.input == input))
                && editor.dirty_indicator != editor.dirty(cx)
            {
                editor.dirty_indicator = !editor.dirty_indicator;
                cx.notify();
            }
        })
        .detach();
        Self {
            input,
            title,
            saved: initial,
            dirty_indicator: false,
        }
    }

    pub fn dirty(&self, cx: &App) -> bool {
        self.input.read(cx).text() != self.saved.as_str()
    }

    pub fn selected_sql(&self, window: &mut Window, cx: &mut App) -> (String, Origin) {
        self.input.update(cx, |state, cx| {
            let selection = state
                .selected_text_range(false, window, cx)
                .map(|s| s.range)
                .filter(|range| !range.is_empty());
            let text = state.text();
            let (sql, start) = if let Some(range) = selection {
                let bytes = text.offset_utf16_to_offset(range.start)
                    ..text.offset_utf16_to_offset(range.end);
                (text.slice(bytes).to_string(), range.start)
            } else {
                (text.to_string(), 0)
            };
            (
                sql,
                Origin {
                    original: text.clone(),
                    start,
                },
            )
        })
    }
}

impl Vocabulary {
    pub(super) fn build(engine: &str, schema: &SchemaSnapshot) -> Self {
        use CompletionItemKind as K;
        let mut terms:Vec<_> = "SELECT FROM WHERE JOIN LEFT RIGHT INNER OUTER ON DISTINCT AS GROUP BY ORDER LIMIT OFFSET ASC DESC WITH INSERT INTO VALUES DELETE UPDATE SET BEGIN COMMIT ROLLBACK EXPLAIN CREATE TABLE INDEX VIEW ALTER AND OR NOT NULL IS LIKE COUNT SUM AVG MAX MIN CASE WHEN THEN ELSE END UNION ALL HAVING EXISTS BETWEEN IN PRIMARY KEY FOREIGN REFERENCES DEFAULT UNIQUE CHECK"
            .split_whitespace().map(|word|(word.to_owned(),K::KEYWORD)).collect();
        let dialect = match engine {
            "SQLite" => "PRAGMA VACUUM RETURNING WITHOUT ROWID REPLACE",
            "PostgreSQL" => "RETURNING SERIAL ILIKE CONFLICT SCHEMA MATERIALIZED",
            _ => "SHOW DESCRIBE DATABASE AUTO_INCREMENT DUPLICATE",
        };
        terms.extend(
            dialect
                .split_whitespace()
                .map(|word| (word.to_owned(), K::KEYWORD)),
        );
        let mut seen = std::collections::HashSet::new();
        for object in schema.objects.iter().take(3000) {
            if seen.insert(&object.name) {
                terms.push((object.name.clone(), K::CLASS));
            }
            for col in &object.columns {
                if seen.insert(&col.name) {
                    terms.push((col.name.clone(), K::FIELD));
                }
                if terms.len() >= 8192 {
                    break;
                }
            }
            if terms.len() >= 8192 {
                break;
            }
        }
        let mut entries: Vec<_> = terms
            .into_iter()
            .map(|(word, kind)| (word.to_lowercase(), word, kind))
            .collect();
        entries.sort_unstable_by(|a, b| a.0.cmp(&b.0));
        Self(entries)
    }
}

impl Workspace {
    pub(super) fn update_completions(&self, cx: &mut App) {
        let provider = &self.completions;
        for tab in &self.tabs {
            tab.input.update(cx, |input, _| {
                input.lsp.completion_provider = Some(provider.clone())
            });
        }
    }
}

pub(super) fn read_sql(path: &Path) -> Outcome<String> {
    let mut sql = String::new();
    std::fs::File::open(path)
        .and_then(|f| f.take(MAX_SQL_BYTES as u64 + 1).read_to_string(&mut sql))
        .map_err(|_| "无法读取 UTF-8 文件".to_string())?;
    if sql.len() > MAX_SQL_BYTES || sql.contains('\0') {
        return Err("SQL 文件超过 256 KiB 或包含 NUL".into());
    }
    Ok(sql.trim_start_matches('\u{feff}').to_owned())
}

pub(super) fn write_new(path: &Path, text: &str) -> Outcome<()> {
    let save = || -> std::io::Result<()> {
        let mut temporary =
            tempfile::NamedTempFile::new_in(path.parent().unwrap_or(Path::new(".")))?;
        temporary.write_all(text.as_bytes())?;
        temporary.as_file().sync_all()?;
        temporary.persist_noclobber(path)?;
        Ok(())
    };
    save().map_err(|_| "写入失败，请选择不存在的新文件名，并检查目录权限".into())
}

impl Workbench {
    pub(super) fn add_tab(
        &mut self,
        title: Option<String>,
        sql: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.ready() {
            return;
        }
        let Some(ws) = self.sessions.get_mut(self.current) else {
            return;
        };
        if ws.tabs.len() >= MAX_TABS {
            self.error(format!("每个连接最多打开 {MAX_TABS} 个 SQL 页签"));
            return;
        }
        ws.serial += 1;
        self.maximize = false;
        self.prefs.reveal(dock::Pane::Sql);
        let editor = Editor::new(
            title.unwrap_or_else(|| format!("查询 {}", ws.serial)),
            sql,
            window,
            cx,
        );
        editor.input.update(cx, |input, cx| {
            input.lsp.completion_provider = Some(ws.completions.clone());
            input.focus(window, cx);
        });
        ws.tabs.push(editor);
        ws.switch_tab(ws.tabs.len() - 1);
        self.tab_scroll.scroll_to_item(ws.tab);
        self.sync_table(window, cx);
    }

    pub(super) fn open_sql(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.ready() {
            return;
        }
        self.pick_file(
            rfd::AsyncFileDialog::new().add_filter("SQL", &["sql", "txt"]),
            false,
            |this, path, window, cx| {
                let name = file_name(&path);
                this.task(
                    "读取 SQL",
                    move || read_sql(&path),
                    move |this, sql, window, cx| this.add_tab(Some(name), sql, window, cx),
                    window,
                    cx,
                );
            },
            window,
            cx,
        );
    }

    pub(super) fn save_sql(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(ws) = self.active() {
            self.save_tab(ws.tab, window, cx);
        }
    }

    pub(super) fn save_tab(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editor) = self.active().and_then(|ws| ws.tabs.get(ix)) else {
            return;
        };
        let id = editor.input.entity_id();
        let sql = editor.input.read(cx).text().to_string();
        self.pick_file(
            rfd::AsyncFileDialog::new().set_file_name("query.sql"),
            true,
            move |this, path, window, cx| {
                let name = file_name(&path);
                this.task(
                    "另存 SQL",
                    move || write_new(&path, &sql).map(|_| sql),
                    move |this, sql, _, cx| {
                        let ws = &mut this.sessions[this.current];
                        let Some(editor) = ws.tabs.iter_mut().find(|t| t.input.entity_id() == id)
                        else {
                            return;
                        };
                        editor.title = name;
                        editor.saved = sql;
                        editor.dirty_indicator = editor.dirty(cx);
                        this.status = "SQL 已另存".into();
                    },
                    window,
                    cx,
                );
            },
            window,
            cx,
        );
    }

    pub(super) fn format_sql(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ws) = self.active() else { return };
        let (sql, _) = ws.editor().selected_sql(window, cx);
        let pg = ws.db.name() == "PostgreSQL";
        if sql.len() > MAX_SQL_BYTES {
            self.error("格式化上限为 256 KiB");
            return;
        }
        self.task(
            "格式化 SQL",
            move || {
                let options = sqlformat::FormatOptions {
                    dialect: if pg {
                        sqlformat::Dialect::PostgreSql
                    } else {
                        sqlformat::Dialect::Generic
                    },
                    ..Default::default()
                };
                Ok(sqlformat::format(
                    &sql,
                    &sqlformat::QueryParams::None,
                    &options,
                ))
            },
            |this, formatted, win, cx| {
                this.add_tab(Some("格式化预览".into()), formatted, win, cx);
                this.status = "已保留原稿，请核对方言和字符串后再执行".into();
            },
            window,
            cx,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[::core::prelude::v1::test]
    fn files_are_bounded_utf8_and_never_overwritten() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("query.sql");
        write_new(&path, "\u{feff}SELECT '甲';").unwrap();
        assert!(write_new(&path, "DELETE").is_err());
        assert_eq!(read_sql(&path).unwrap(), "SELECT '甲';");
        std::fs::write(&path, vec![b'a'; MAX_SQL_BYTES + 1]).unwrap();
        assert!(read_sql(&path).is_err());
    }
}

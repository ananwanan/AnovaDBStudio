//! File drops use one background job. Preserve the platform's order within
//! each file type, even when a script precedes its database in a mixed drop.
use super::*;
use std::{
    collections::{HashMap, HashSet},
    io::Read,
};

const MAX_FILES: usize = 64;
pub(super) const SQLITE_EXTENSIONS: &[&str] = &["db", "db3", "sqlite", "sqlite3"];

impl Workbench {
    // A synchronous Windows dialog pumps messages while GPUI still holds its
    // mutable application borrow. Await the native dialog after that borrow ends.
    pub(super) fn pick_file(
        &mut self,
        dialog: rfd::AsyncFileDialog,
        save: bool,
        selected: impl FnOnce(&mut Self, PathBuf, &mut Window, &mut Context<Self>) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.busy.is_some() {
            return;
        }
        self.busy = Some("选择文件");
        self.status = "请在系统对话框中选择文件或取消".into();
        // GPUI 0.2.2's Windows HasDisplayHandle panics; rfd's set_parent
        // requests it even though Win32 only needs the window handle. Keep the
        // picker unparented on Windows, with busy guarding the owning workbench.
        #[cfg(not(target_os = "windows"))]
        let dialog = dialog.set_parent(window);
        cx.spawn_in(window, async move |this, cx| {
            let result = if save {
                dialog.save_file().await
            } else {
                dialog.pick_file().await
            };
            let _ = this.update_in(cx, move |this, window, cx| {
                this.busy = None;
                if let Some(file) = result {
                    selected(this, file.path().to_owned(), window, cx);
                } else {
                    this.status = "已取消文件选择".into();
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}

#[derive(Default)]
struct DroppedFiles {
    databases: Vec<PreparedConnection>,
    target: Option<usize>,
    reused: usize,
    scripts: Vec<(String, String)>,
    notices: Vec<String>,
}

fn has_sqlite_header(path: &Path) -> bool {
    // The driver accepts empty SQLite files. For unrecognized extensions
    // require the SQLite magic first, so an arbitrary empty file won't open.
    let mut header = [0; 16];
    std::fs::File::open(path)
        .and_then(|mut f| f.read_exact(&mut header))
        .is_ok()
        && &header == b"SQLite format 3\0"
}

impl DroppedFiles {
    fn prepare(
        paths: Vec<PathBuf>,
        sessions: usize,
        read_only: HashMap<PathBuf, usize>,
    ) -> Outcome<Self> {
        let mut batch = Self::default();
        let mut seen = HashSet::new();
        let mut requested_database = false;
        for path in paths {
            let name = file_name(&path);
            let ext = path.extension().unwrap_or_default().to_ascii_lowercase();
            let ext = ext.to_str().unwrap_or_default();
            let database_ext = SQLITE_EXTENSIONS.contains(&ext);
            requested_database |= database_ext;
            let Some(canonical) = path.canonicalize().ok().filter(|p| p.is_file()) else {
                batch
                    .notices
                    .push(format!("{name} · 请选择可访问的普通文件"));
                continue;
            };
            if !seen.insert(canonical.clone()) {
                batch.notices.push(format!("{name} · 重复文件"));
                continue;
            }
            if matches!(ext, "sql" | "txt") {
                if batch.scripts.len() >= MAX_TABS {
                    batch.notices.push(format!("{name} · 已达 SQL 页签上限"));
                } else {
                    match editor::read_sql(&canonical) {
                        Ok(sql) => batch.scripts.push((name, sql)),
                        Err(reason) => batch.notices.push(format!("{name} · {reason}")),
                    }
                }
            } else if let Some(&ix) = read_only.get(&canonical) {
                batch.target.get_or_insert(ix);
                batch.reused += 1;
            } else if !database_ext && !has_sqlite_header(&canonical) {
                batch
                    .notices
                    .push(format!("{name} · 仅支持 SQLite、.sql 和 .txt"));
            } else {
                requested_database = true;
                if sessions + batch.databases.len() >= MAX_SESSIONS {
                    batch
                        .notices
                        .push(format!("{name} · 已达 {MAX_SESSIONS} 个连接上限"));
                    continue;
                }
                match Sqlite::open(canonical, true, false) {
                    Ok(db) => {
                        batch.target.get_or_insert(sessions + batch.databases.len());
                        batch.databases.push(PreparedConnection::new(
                            Database::Local(Arc::new(db)),
                            name,
                            None,
                        ));
                    }
                    Err(reason) => batch.notices.push(format!("{name} · {reason}")),
                }
            }
        }
        if batch.target.is_none()
            && !batch.scripts.is_empty()
            && (sessions == 0 || requested_database)
        {
            // A failed database drop must never redirect the accompanying SQL
            // to an unrelated active connection.
            if sessions >= MAX_SESSIONS {
                batch.notices.push(format!(
                    "无法创建临时工作区，未打开 {} 个 SQL 文件。请先断开一个连接",
                    batch.scripts.len()
                ));
                batch.scripts.clear();
                return Ok(batch);
            }
            let temp = tempfile::tempdir().map_err(|_| "无法创建 SQL 临时工作区")?;
            let db = Sqlite::open(temp.path().join("scratch.db"), false, true)?;
            batch.target = Some(sessions);
            batch.databases.push(PreparedConnection::new(
                Database::Local(Arc::new(db)),
                "SQL 工作区 · 临时".into(),
                Some(temp),
            ));
        }
        Ok(batch)
    }
}

impl Workbench {
    pub(super) fn open_dropped(
        &mut self,
        paths: &[PathBuf],
        win: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if paths.is_empty() {
            return;
        }
        if let Some(task) = self.busy {
            self.status = format!("{task}尚未结束，未打开拖入的文件，请稍后重试");
            cx.notify();
            return;
        }
        if !self.can_interact() {
            self.error("请先返回工作台，再拖入文件");
            cx.notify();
            return;
        }
        if !self.ready() {
            cx.notify();
            return;
        }
        let sessions = self.sessions.len();
        let read_only = self
            .sessions
            .iter()
            .enumerate()
            .filter_map(|(ix, ws)| match &ws.db {
                Database::Local(db) if db.read_only => Some((db.path.clone(), ix)),
                _ => None,
            })
            .collect();
        let excess = paths.len().saturating_sub(MAX_FILES);
        let paths = paths.iter().take(MAX_FILES).cloned().collect();
        self.task(
            "打开文件",
            move || DroppedFiles::prepare(paths, sessions, read_only),
            move |this, mut batch, win, cx| {
                if excess > 0 {
                    batch.notices.push(format!(
                        "单次最多 {MAX_FILES} 个文件，已跳过其余 {excess} 个"
                    ));
                }
                this.install_files(batch, win, cx);
            },
            win,
            cx,
        );
    }

    fn install_files(&mut self, batch: DroppedFiles, win: &mut Window, cx: &mut Context<Self>) {
        let DroppedFiles {
            databases,
            target,
            reused,
            mut scripts,
            mut notices,
        } = batch;
        let mut summary = Vec::new();
        let target = target.unwrap_or(self.current);
        let first_tab = self.sessions.get(target).map_or(0, |ws| ws.tabs.len());
        let available = MAX_TABS - first_tab;
        for (name, _) in scripts.drain(available.min(scripts.len())..) {
            notices.push(format!("{name} · 每个连接最多 {MAX_TABS} 个 SQL 页签"));
        }
        let count = scripts.len();
        let mut scripts = scripts.into_iter();
        if databases.first().is_some_and(|db| db.temp.is_some()) {
            summary.push("已创建临时 SQLite 工作区，断开后清理".to_owned());
        } else if !databases.is_empty() {
            summary.push(format!("已只读打开 {} 个数据库", databases.len()));
        }
        if reused > 0 {
            summary.push(format!("复用 {reused} 个只读连接"));
        }
        for db in databases {
            if let Some(warning) = &db.warning {
                notices.push(format!("{} · 连接成功，读取目录失败 · {warning}", db.label));
            }
            // Use the first script instead of an extra blank tab on a new connection.
            let first = if target == self.sessions.len()
                && let Some((name, sql)) = scripts.next()
            {
                Editor::new(name, sql, win, cx)
            } else {
                Editor::new("查询 1".into(), String::new(), win, cx)
            };
            self.sessions.push(db.into_workspace(first, cx));
        }
        if count > 0 {
            let ws = &mut self.sessions[target];
            for (name, sql) in scripts {
                ws.tabs.push(Editor::new(name, sql, win, cx));
                ws.serial += 1;
            }
            ws.update_completions(cx);
            summary.push(format!(
                "已在「{}」打开 {count} 个 SQL 文件，未执行",
                ws.label
            ));
        }
        if count > 0 && target == self.current && first_tab > 0 {
            // Keep the current connection's catalog search and selection context.
            self.select_tab(first_tab, win, cx);
        } else if !summary.is_empty() {
            self.current = target;
            self.hub = None;
            if count > 0 {
                self.sessions[target].switch_tab(first_tab);
                self.prefs.reveal(dock::Pane::Sql);
            }
            self.activate(win, cx);
        }
        if notices.is_empty() {
            self.status = summary.join(" · ");
        } else if notices.len() == 1 {
            summary.extend(notices);
            self.error(summary.join(" · "));
        } else {
            summary.push(format!("{} 项提示，点击查看详情", notices.len()));
            self.error(format!("{}\n{}", summary.join(" · "), notices.join("\n")));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[::core::prelude::v1::test]
    fn mixed_drop_keeps_valid_files_in_order_and_opens_databases_read_only() {
        let dir = tempfile::tempdir().unwrap();
        let file = |name: &str| dir.path().join(name);
        let db = file("客户数据.SQLite3");
        rusqlite::Connection::open(&db)
            .unwrap()
            .execute_batch("CREATE TABLE customers(id INTEGER PRIMARY KEY)")
            .unwrap();
        fs::copy(&db, file("no-extension")).unwrap();
        fs::write(file("a.SQL"), "\u{feff}DROP TABLE customers;").unwrap();
        fs::write(file("b.txt"), "SELECT '二';").unwrap();
        fs::write(file("bad.db"), "invalid").unwrap();
        fs::write(file("empty.csv"), "").unwrap();
        fs::write(file("bad.sql"), [0xff]).unwrap();
        fs::write(file("nul.sql"), [0]).unwrap();
        fs::write(
            file("large.sql"),
            vec![b'x'; anovadbstudio_core::MAX_SQL_BYTES + 1],
        )
        .unwrap();
        let paths = vec![
            file("a.SQL"),
            file("bad.db"),
            file("empty.csv"),
            file("bad.sql"),
            file("missing.db"),
            db.clone(),
            file("b.txt"),
            file("nul.sql"),
            file("large.sql"),
            db.clone(),
            file("no-extension"),
            dir.path().into(),
        ];
        let batch = DroppedFiles::prepare(paths, 1, HashMap::new()).unwrap();
        assert_eq!(batch.target, Some(1));
        assert_eq!(batch.databases.len(), 2);
        for connection in &batch.databases {
            assert!(connection.db.read_only());
            assert!(
                connection
                    .schema
                    .objects
                    .iter()
                    .any(|o| o.name == "customers")
            );
        }
        assert_eq!(
            batch.scripts,
            [
                ("a.SQL".into(), "DROP TABLE customers;".into()),
                ("b.txt".into(), "SELECT '二';".into()),
            ]
        );
        assert!(!file("missing.db").exists());
        assert_eq!(batch.notices.len(), 8);
    }

    #[::core::prelude::v1::test]
    fn standalone_scripts_share_one_blank_temporary_workspace_only_when_needed() {
        let dir = tempfile::tempdir().unwrap();
        let sql = dir.path().join("draft.sql");
        fs::write(&sql, "CREATE TABLE must_not_run (n);").unwrap();
        let prepare = |n| DroppedFiles::prepare(vec![sql.clone()], n, HashMap::new()).unwrap();
        let existing = prepare(1);
        assert!(existing.target.is_none() && existing.databases.is_empty());
        let batch = prepare(0);
        let workspace = &batch.databases[0];
        let temp = workspace.temp.as_ref().unwrap().path().to_owned();
        assert!(workspace.schema.objects.is_empty());
        assert_eq!(batch.scripts.len(), 1);
        workspace.db.backend().close();
        drop(batch);
        assert!(!temp.exists());
        fs::write(&sql, [0]).unwrap();
        assert!(prepare(0).databases.is_empty());
    }

    #[::core::prelude::v1::test]
    fn failed_database_drop_never_targets_the_active_connection() {
        let dir = tempfile::tempdir().unwrap();
        let sql = dir.path().join("cleanup.sql");
        fs::write(&sql, "DELETE FROM customers;").unwrap();
        let prepare = |n| {
            DroppedFiles::prepare(
                vec![sql.clone(), dir.path().join("missing.db")],
                n,
                HashMap::new(),
            )
            .unwrap()
        };
        let batch = prepare(2);
        assert_eq!(batch.target, Some(2));
        assert!(batch.databases[0].temp.is_some());
        assert_eq!(batch.scripts.len(), 1);
        batch.databases[0].db.backend().close();
        let full = prepare(MAX_SESSIONS);
        assert!(full.target.is_none() && full.scripts.is_empty());
        assert_eq!(full.notices.len(), 2);
    }

    #[::core::prelude::v1::test]
    fn honors_batch_capacity_and_reuses_a_read_only_connection_at_the_limit() {
        let dir = tempfile::tempdir().unwrap();
        let mut paths: Vec<_> = (0..=MAX_TABS)
            .map(|i| dir.path().join(format!("{i}.sql")))
            .collect();
        let db = dir.path().join("already-open.db");
        paths.extend([dir.path().join("excess.sqlite"), db.clone()]);
        for path in &paths {
            fs::write(path, "").unwrap();
        }
        let batch = DroppedFiles::prepare(
            paths,
            MAX_SESSIONS,
            HashMap::from([(db.canonicalize().unwrap(), 3)]),
        )
        .unwrap();
        assert_eq!(batch.scripts.len(), MAX_TABS);
        assert!(batch.databases.is_empty());
        assert_eq!((batch.target, batch.reused), (Some(3), 1));
        assert_eq!(batch.notices.len(), 2);
    }
}

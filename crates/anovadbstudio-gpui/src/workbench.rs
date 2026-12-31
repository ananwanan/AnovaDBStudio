mod catalog;

const SAMPLE_SQL: &str = "SELECT c.name, COUNT(*) AS orders, SUM(o.amount) AS total
FROM customers c
JOIN orders o ON c.id = o.customer_id
GROUP BY c.id, c.name
ORDER BY total DESC;";
mod comparison;
mod dock;
mod editor;
mod files;
mod forms;
mod grid;
mod hub;
mod migration;
mod palette;
mod paste;
#[cfg(all(test, any(target_os = "windows", target_os = "linux")))]
mod smoke;
mod tabs;
mod ui;
mod updates;

use crate::{
    model::*,
    remote::{self, Remote},
    sqlite::Sqlite,
    toolbox::{Toolbox, ToolboxEvent},
};
use anovadbstudio_core::{BrowseFilter, BrowseSort, Dialect, SchemaObjectKind as Kind};
use editor::Editor;
use forms::{Dialog, Field, Form};
use gpui::{prelude::*, *};
use gpui_component::{
    ActiveTheme, Icon, IconName, Sizable, h_flex,
    input::{Input, InputEvent, InputState},
    table::{Table, TableState},
    v_flex,
};
use grid::DataTable;
use std::{
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

const MAX_SESSIONS: usize = 12;
const MAX_TABS: usize = 24;

#[derive(Clone, serde::Deserialize, serde::Serialize)]
#[serde(default)]
pub(super) struct Preferences {
    pub dark: bool,
    sidebar: f32,
    editor: f32,
    timeout: u64,
    capture: bool,
    history: usize,
    run_key: usize,
    command_key: usize,
    pub language: usize,
    split: bool,
    side_width: f32,
    #[serde(deserialize_with = "dock::restore")]
    dock: Option<dock::Layout>,
    show_sidebar: bool,
    summaries: Vec<hub::Summary>,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            dark: true,
            sidebar: 264.,
            editor: 280.,
            timeout: 30_000,
            capture: false,
            history: 1,
            run_key: 0,
            command_key: 0,
            language: 0,
            split: false,
            side_width: 490.,
            dock: None,
            show_sidebar: true,
            summaries: vec![],
        }
    }
}

impl Preferences {
    fn path() -> Option<PathBuf> {
        // Test windows may never load or save real user preferences or snippets.
        if cfg!(test) {
            return None;
        }
        crate::profile::config_directory().map(|path| path.join("native-workbench.json"))
    }
    pub fn load() -> Self {
        let mut prefs: Self = Self::path()
            .and_then(|path| hub::read_bounded(&path).ok())
            .and_then(|data| serde_json::from_slice(&data).ok())
            .unwrap_or_default();
        prefs.editor = prefs.editor.clamp(120., 800.);
        prefs.sidebar = prefs.sidebar.clamp(195., 450.);
        prefs.timeout = prefs.timeout.clamp(100, 300_000);
        prefs.history = prefs.history.min(2);
        prefs.run_key = prefs.run_key.min(2);
        prefs.command_key = prefs.command_key.min(2);
        prefs.language = prefs.language.min(1);
        prefs.side_width = prefs.side_width.clamp(275., 1200.);
        prefs.summaries.truncate(100);
        if prefs.history != 2 {
            prefs.summaries.clear();
        }
        prefs
    }
    fn save(&self) -> std::io::Result<()> {
        let Some(path) = Self::path() else {
            return Ok(());
        };
        self.save_to(&path)
    }
    fn save_to(&self, path: &Path) -> std::io::Result<()> {
        let Some(parent) = path.parent() else {
            return Ok(());
        };
        std::fs::create_dir_all(parent)?;
        let _lock = config_lock(path)?;
        // Failed migration must not be followed by a destructive fallback
        // save of default preferences when the workbench closes.
        match hub::read_bounded(path) {
            Ok(bytes) => {
                serde_json::from_slice::<Self>(&bytes)?;
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
        let mut file = tempfile::NamedTempFile::new_in(parent)?;
        serde_json::to_writer(&mut file, self)?;
        file.persist(path)?;
        Ok(())
    }
}

// All configuration writers share these per-file locks, including migration.
fn config_lock(path: &Path) -> std::io::Result<std::fs::File> {
    let lock = std::fs::File::options()
        .write(true)
        .create(true)
        .truncate(false)
        .open(path.with_extension("lock"))?;
    lock.try_lock()?;
    Ok(lock)
}

#[derive(Clone)]
pub(crate) enum Database {
    Local(Arc<Sqlite>),
    Server(Arc<Remote>),
}
impl Database {
    pub(crate) fn backend(&self) -> &dyn Backend {
        match self {
            Self::Local(db) => db.as_ref(),
            Self::Server(db) => db.as_ref(),
        }
    }
    pub(crate) fn name(&self) -> &'static str {
        match self {
            Self::Local(_) => "SQLite",
            Self::Server(r) => match r.dialect() {
                Dialect::MySql => "MySQL",
                Dialect::MariaDb => "MariaDB",
                Dialect::PostgreSql => "PostgreSQL",
            },
        }
    }
    fn read_only(&self) -> bool {
        matches!(self, Self::Local(db) if db.read_only)
    }
}

// Fetch the catalog and build search/completion data off the window thread.
struct PreparedConnection {
    db: Database,
    label: String,
    temp: Option<tempfile::TempDir>,
    schema: SchemaSnapshot,
    search_index: Vec<String>,
    vocabulary: editor::Vocabulary,
    warning: Option<String>,
}

impl PreparedConnection {
    fn new(db: Database, label: String, temp: Option<tempfile::TempDir>) -> Self {
        let (schema, warning) = match db.backend().schema() {
            Ok(schema) => (schema, None),
            Err(error) => (
                SchemaSnapshot {
                    namespaces: vec![],
                    objects: vec![],
                },
                Some(error),
            ),
        };
        Self {
            search_index: catalog::index(&schema),
            vocabulary: editor::Vocabulary::build(db.name(), &schema),
            db,
            label,
            temp,
            schema,
            warning,
        }
    }

    fn into_workspace(self, first: Editor, cx: &mut App) -> Workspace {
        let ws = Workspace {
            db: self.db,
            label: self.label,
            schema: Arc::new(self.schema),
            search_index: self.search_index,
            completions: std::rc::Rc::new(self.vocabulary),
            serial: 1,
            tabs: vec![first],
            tab: 0,
            transaction: false,
            script: false,
            history: vec![],
            output: Output::default(),
            parked: Default::default(),
            _scratch: self.temp,
        };
        ws.update_completions(cx);
        ws
    }
}

struct Workspace {
    label: String,
    db: Database,
    schema: Arc<SchemaSnapshot>,
    search_index: Vec<String>,
    completions: std::rc::Rc<editor::Vocabulary>,
    tabs: Vec<Editor>,
    serial: usize,
    tab: usize,
    transaction: bool,
    script: bool,
    history: Vec<(String, String)>,
    output: Output,
    parked: std::collections::VecDeque<(EntityId, Output)>,
    _scratch: Option<tempfile::TempDir>,
}

impl Workspace {
    fn editor(&self) -> &Editor {
        &self.tabs[self.tab]
    }
    fn dirty(&self, cx: &App) -> bool {
        self.tabs.iter().any(|tab| tab.dirty(cx))
    }
    fn reset_results(&mut self) {
        std::mem::take(&mut self.output).release(self.db.backend());
    }
}

struct ResultSet {
    name: String,
    grid: Arc<Grid>,
    previous: Vec<usize>,
}
impl ResultSet {
    fn new(name: String, grid: Grid) -> Self {
        Self {
            name,
            grid: Arc::new(grid),
            previous: vec![],
        }
    }
}
#[derive(Default)]
struct Output {
    table: Option<BrowseRequest>,
    sqlite_filter: Option<anovadbstudio_driver_sqlite::browse::Filter>,
    sets: Vec<ResultSet>,
    index: usize,
    summary: String,
}
impl Output {
    fn release(self, db: &dyn Backend) {
        for set in self.sets {
            db.release(&set.grid.source);
        }
    }
}

type Action = Box<dyn FnOnce(&mut Workbench, &mut Window, &mut Context<Workbench>)>;
pub(super) struct Workbench {
    prefs: Preferences,
    sessions: Vec<Workspace>,
    current: usize,
    tab_scroll: ScrollHandle,
    session_scroll: ScrollHandle,
    search: Entity<InputState>,
    objects: Vec<usize>,
    table: Option<Entity<TableState<DataTable>>>,
    selection: Option<(usize, usize)>,
    edits: Vec<Edit>,
    busy: Option<&'static str>,
    cancel: Option<Arc<AtomicBool>>,
    status: String,
    failure: bool,
    dialog: Option<Dialog>,
    palette: Option<Entity<palette::Palette>>,
    toolbox: Option<Entity<Toolbox>>,
    analysis: Option<Entity<crate::analysis_view::AnalysisView>>,
    hub: Option<hub::Page>,
    library: hub::Library,
    activity: Vec<hub::Activity>,
    reference: Option<(String, Arc<Grid>)>,
    maximize: bool,
    dragging_pane: Option<dock::Pane>,
    _shortcuts: Subscription,
    focus: FocusHandle,
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned()
}

impl Workbench {
    pub fn new(mut prefs: Preferences, window: &mut Window, cx: &mut Context<Self>) -> Self {
        prefs.init_dock(window);
        let search = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("搜索表、列、索引…")
                .clean_on_escape()
        });
        cx.subscribe(&search, |this, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                this.filter_objects(cx);
                cx.notify();
            }
        })
        .detach();
        let focus = cx.focus_handle();
        focus.focus(window);
        // InputState binds Ctrl+Enter itself. Route workbench chords before a
        // focused editor can consume them, and never handle another window.
        let owner = cx.weak_entity();
        let id = window.window_handle().window_id();
        let shortcuts = cx.intercept_keystrokes(move |event, win, cx| {
            if win.window_handle().window_id() != id {
                return;
            }
            let _ = owner.update(cx, |view, cx| {
                view.keyboard(
                    &KeyDownEvent {
                        keystroke: event.keystroke.clone(),
                        is_held: false,
                    },
                    win,
                    cx,
                );
            });
        });
        Self {
            _shortcuts: shortcuts,
            prefs,
            sessions: vec![],
            current: 0,
            tab_scroll: ScrollHandle::new(),
            session_scroll: ScrollHandle::new(),
            search,
            objects: vec![],
            table: None,
            selection: None,
            edits: vec![],
            busy: None,
            cancel: None,
            status: "就绪".into(),
            failure: false,
            dialog: None,
            palette: None,
            toolbox: None,
            analysis: None,
            hub: None,
            library: hub::Library::load(),
            activity: vec![],
            reference: None,
            maximize: false,
            dragging_pane: None,
            focus,
        }
    }

    fn active(&self) -> Option<&Workspace> {
        self.sessions.get(self.current)
    }
    fn result(&self) -> Option<&ResultSet> {
        let out = &self.active()?.output;
        out.sets.get(out.index)
    }
    fn error(&mut self, message: impl Into<String>) {
        self.failure = true;
        self.status = message.into();
    }
    fn can_interact(&self) -> bool {
        self.busy.is_none()
            && self.dialog.is_none()
            && self.palette.is_none()
            && self.toolbox.is_none()
            && self.analysis.is_none()
            && self.hub.is_none()
    }
    fn ready(&mut self) -> bool {
        if self.busy.is_some() || self.toolbox.is_some() {
            return false;
        }
        if !self.edits.is_empty() {
            self.error("当前表有未提交的修改，请先审阅提交或撤销。");
            return false;
        }
        true
    }

    pub fn can_close(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.busy.is_some() || self.toolbox.as_ref().is_some_and(|t| t.read(cx).is_busy()) {
            self.error("任务尚未结束，请先取消或稍后再退出");
            cx.notify();
            return false;
        }
        if self.palette.take().is_some() {
            self.focus.focus(window);
            cx.notify();
            return false;
        }
        if self.dialog.is_some() || self.toolbox.is_some() {
            self.error("请先关闭当前对话框或工具");
            cx.notify();
            return false;
        }
        if self.sessions.iter().any(|ws| {
            ws.dirty(cx)
                || ws.transaction
                || matches!(ws.db, Database::Server(_))
                || ws._scratch.is_some()
        }) || !self.edits.is_empty()
        {
            self.confirm(
                "退出 AnovaDBStudio",
                "未保存的 SQL、临时数据库和网格草稿将丢失。\n连接会断开，未提交的事务由数据库处理。已提交的写入不会撤销。",
                "断开并退出",
                |_, window, _| window.remove_window(),
                window, cx,
            );
            cx.notify();
            return false;
        }
        true
    }

    // A single foreground operation owns the selected session until its reply arrives.
    // The native worker waiting, file I/O and SQL polling all run outside the window loop.
    fn task<T: Send + 'static>(
        &mut self,
        name: &'static str,
        run: impl FnOnce() -> Outcome<T> + Send + 'static,
        done: impl FnOnce(&mut Self, T, &mut Window, &mut Context<Self>) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.busy.is_some() {
            return;
        }
        self.busy = Some(name);
        self.failure = false;
        self.status = format!("{name}…");
        let start = std::time::Instant::now();
        let task = cx.background_spawn(async move { run() });
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            let _ = this.update_in(cx, move |this, window, cx| {
                this.busy = None;
                this.cancel = None;
                this.status = format!("{name}完成");
                match result {
                    Ok(value) => done(this, value, window, cx),
                    Err(error) => this.error(error),
                }
                this.record_activity(name, !this.failure, start.elapsed().as_millis() as u64, cx);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn connect(
        &mut self,
        open: impl FnOnce() -> Outcome<(Database, String, Option<tempfile::TempDir>)> + Send + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.ready() {
            return;
        }
        if self.sessions.len() >= MAX_SESSIONS {
            self.error(format!("最多同时打开 {MAX_SESSIONS} 个连接"));
            return;
        }
        self.task(
            "连接数据库",
            move || {
                let (db, label, temp) = open()?;
                Ok(PreparedConnection::new(db, label, temp))
            },
            |this, connection, win, cx| {
                let sql = if connection.temp.is_some() {
                    SAMPLE_SQL
                } else {
                    ""
                };
                let tab = Editor::new("查询 1".into(), sql.into(), win, cx);
                if let Some(error) = &connection.warning {
                    this.error(format!("连接成功，读取目录失败 · {error}"));
                }
                this.current = this.sessions.len();
                this.sessions.push(connection.into_workspace(tab, cx));
                this.dialog = None;
                this.hub = None;
                this.maximize = false;
                this.activate(win, cx);
            },
            window,
            cx,
        );
    }

    fn open_restored(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        self.connect(
            move || {
                let db = Sqlite::open(path, true, false)?;
                let label = file_name(&db.path);
                Ok((Database::Local(Arc::new(db)), label, None))
            },
            window,
            cx,
        );
    }

    fn activate(&mut self, win: &mut Window, cx: &mut Context<Self>) {
        self.maximize = false;
        if let Some(ws) = self.active() {
            self.session_scroll.scroll_to_item(self.current);
            self.tab_scroll.scroll_to_item(ws.tab);
        }
        self.search.update(cx, |i, cx| i.set_value("", win, cx));
        self.filter_objects(cx);
        self.sync_table(win, cx);
        if let Some(ws) = self.active().filter(|_| self.pane_visible(dock::Pane::Sql)) {
            ws.editor().input.update(cx, |i, cx| i.focus(win, cx));
        } else {
            self.focus.focus(win);
        }
    }

    fn open_local(
        &mut self,
        read_only: bool,
        create: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.ready() {
            return;
        }
        let mut dialog = rfd::AsyncFileDialog::new()
            .add_filter("SQLite", files::SQLITE_EXTENSIONS)
            .add_filter("All", &["*"]);
        if create {
            dialog = dialog.set_file_name("database.sqlite");
        }
        self.pick_file(
            dialog,
            create,
            move |this, path, window, cx| {
                this.connect(
                    move || {
                        let db = Sqlite::open(path, read_only, create)?;
                        let label = file_name(&db.path);
                        Ok((Database::Local(Arc::new(db)), label, None))
                    },
                    window,
                    cx,
                );
            },
            window,
            cx,
        );
    }

    fn demo(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.connect(
            || {
                let temp = tempfile::tempdir().map_err(|e| e.to_string())?;
                let db = Sqlite::open(temp.path().join("sample.db"), false, true)?;
                let seed = include_str!("workbench/demo.sql");
                let report = execute(
                    &db,
                    seed.to_owned(),
                    10_000,
                    false,
                    true,
                    &AtomicBool::new(false),
                )?;
                if let Some(error) = report.error {
                    return Err(error);
                }
                Ok((
                    Database::Local(Arc::new(db)),
                    "商店示例 · 临时".into(),
                    Some(temp),
                ))
            },
            window,
            cx,
        )
    }

    fn disconnect(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.ready() || self.active().is_none() {
            return;
        }
        self.confirm(
            "断开连接",
            "本连接的 SQL 页签、未保存的内容及临时库将关闭。请先处理手动事务。",
            "确认断开",
            |this, win, cx| {
                let ws = this.sessions.remove(this.current);
                this.reference = None;
                this.current = this.current.saturating_sub(1);
                this.activate(win, cx);
                let db = ws.db;
                let temp = ws._scratch;
                this.task(
                    "断开连接",
                    move || {
                        db.backend().close();
                        drop(temp);
                        Ok(())
                    },
                    |_, _, _, _| {},
                    win,
                    cx,
                );
            },
            window,
            cx,
        )
    }

    fn refresh(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.ready() {
            return;
        }
        let Some(ws) = self.active() else { return };
        let db = ws.db.clone();
        self.task(
            "刷新目录",
            move || {
                let schema = db.backend().schema()?;
                let index = catalog::index(&schema);
                let vocabulary = editor::Vocabulary::build(db.name(), &schema);
                Ok((schema, index, vocabulary))
            },
            |this, (schema, index, vocabulary), _, cx| {
                let ws = &mut this.sessions[this.current];
                ws.schema = Arc::new(schema);
                ws.search_index = index;
                ws.completions = std::rc::Rc::new(vocabulary);
                ws.update_completions(cx);
                this.filter_objects(cx);
            },
            window,
            cx,
        );
    }

    fn run_sql(&mut self, explain: bool, window: &mut Window, cx: &mut Context<Self>) {
        if !self.ready() {
            return;
        }
        let Some(ws) = self.active() else { return };
        let (mut sql, origin) = ws.editor().selected_sql(window, cx);
        let origin = (!explain).then_some(origin);
        if sql.trim().is_empty()
            || sql.len() > anovadbstudio_core::MAX_SQL_BYTES
            || sql.contains('\0')
        {
            self.error("SQL 不能为空、含 NUL 或超过 256 KiB");
            return;
        }
        if explain {
            if sql.trim_end().trim_end_matches(';').contains(';') {
                self.error("执行计划仅支持一条语句，请选中单条 SQL。");
                return;
            }
            let prefix = if matches!(ws.db, Database::Local(_)) {
                "EXPLAIN QUERY PLAN"
            } else {
                "EXPLAIN"
            };
            sql = format!("{prefix} {sql}");
        }
        let warning = match ws.db.name() {
            "SQLite" => {
                "SQLite 会按脚本顺序执行。请核对写入和事务语句，已提交的操作无法通过取消撤销。"
            }
            "PostgreSQL" => "请核对当前事务及写入语句。取消不会撤销已提交的写入。",
            _ => "MySQL / MariaDB 的 DDL 可能隐式提交，无法通过回滚撤销。",
        };
        if ws.db.read_only() {
            self.submit_sql(sql, origin, window, cx);
            return;
        }
        self.confirm(
            "执行 SQL",
            format!("{}  ·  {}\n{warning}\n\n{sql}", ws.db.name(), ws.label),
            "确认执行",
            move |this, win, cx| this.submit_sql(sql, origin, win, cx),
            window,
            cx,
        );
    }

    fn submit_sql(
        &mut self,
        sql: String,
        origin: Option<editor::Origin>,
        win: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let ws = &mut self.sessions[self.current];
        let (db, script) = (ws.db.clone(), ws.script);
        let (timeout, capture) = (self.prefs.timeout, self.prefs.capture);
        let cancel = Arc::new(AtomicBool::new(false));
        self.cancel = Some(cancel.clone());
        ws.reset_results();
        ws.prepare_for_query();
        self.sync_table(win, cx);
        self.task(
            "执行 SQL",
            move || {
                let report = execute(db.backend(), sql.clone(), timeout, capture, script, &cancel)?;
                Ok((sql, report))
            },
            move |this, (sql, report), window, cx| {
                if this.prefs.history == 2 {
                    this.prefs
                        .summaries
                        .insert(0, hub::Summary::from_report(&report));
                    this.prefs.summaries.truncate(100);
                }
                let ws = &mut this.sessions[this.current];
                let mut summary = format!("{} ms · {}", report.elapsed_ms, report.message);
                if let Some(error) = report.error {
                    this.failure = true;
                    summary = format!("{error} · {summary}");
                }
                this.status = summary.clone();
                ws.transaction = report.transaction_open;
                if this.prefs.history != 0 {
                    ws.history.insert(0, (summary.clone(), sql));
                    ws.history.truncate(40);
                }
                if let (Some(origin), Some(offset)) = (origin, report.error_offset) {
                    origin.locate(offset, ws.editor(), window, cx);
                }
                ws.output = Output {
                    sets: report
                        .sets
                        .into_iter()
                        .map(|(name, g)| ResultSet::new(name, g))
                        .collect(),
                    summary,
                    ..Default::default()
                };
                if !this.failure && this.prefs.reveal(dock::Pane::Results) {
                    this.focus.focus(window);
                }
                this.sync_table(window, cx);
            },
            win,
            cx,
        );
    }

    fn cancel_job(&mut self) {
        if let Some(cancel) = &self.cancel {
            cancel.store(true, Ordering::Release);
            self.status = "已请求取消，等待任务结束…".into();
        }
    }
}

impl Drop for Workbench {
    fn drop(&mut self) {
        self.cancel_job();
        for ws in &self.sessions {
            ws.db.backend().close();
        }
        if self.prefs.save().is_err() {
            crate::diagnostics::record(crate::diagnostics::Event::CleanupFailed);
        }
    }
}

fn execute(
    db: &dyn Backend,
    sql: String,
    timeout: u64,
    capture: bool,
    script: bool,
    cancel: &AtomicBool,
) -> Outcome<Report> {
    if cancel.load(Ordering::Acquire) {
        return Err("已取消，未提交到数据库".into());
    }
    let id = db.start(sql, timeout, capture, script)?;
    let mut sent = false;
    let mut cancellation_error = None;
    // Check short local queries promptly, then cap wakeups for long jobs.
    let mut delay_ms = 2;
    loop {
        if let Some(mut report) = db.poll(&id)? {
            if let Some(err) = cancellation_error {
                report.message.push_str(&format!(" · 取消请求失败：{err}"));
            }
            return Ok(report);
        }
        if !sent && cancel.load(Ordering::Acquire) {
            sent = true;
            cancellation_error = db.cancel(&id).err();
        }
        std::thread::sleep(Duration::from_millis(delay_ms));
        delay_ms = (delay_ms * 2).min(40);
    }
}

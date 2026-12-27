use super::{
    Arc, ConnectionWorker, Maintenance, Outcome, Progress, Report, Review, ToolRequest, Work,
};
use anovadbstudio_driver_sqlite::{
    OpenMode, SqliteDatabase,
    tools::{Conflict, RecordFormat, RecordOptions},
};
use rusqlite::Connection;
use serde_json::json;
use tempfile::TempDir;

struct Fixture {
    worker: Arc<ConnectionWorker>,
    db: Connection,
    dir: TempDir,
}

impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("source.db");
        let db = Connection::open(&path).unwrap();
        db.execute_batch("PRAGMA journal_mode=WAL; CREATE TABLE items(id INTEGER PRIMARY KEY, value TEXT); INSERT INTO items VALUES (1,'猫');").unwrap();
        let worker = ConnectionWorker::new(
            SqliteDatabase::open_existing(path, OpenMode::ReadWrite).unwrap(),
        )
        .unwrap();
        Self {
            worker: Arc::new(worker),
            db,
            dir,
        }
    }

    fn run(&self, work: Work) -> Outcome<Report> {
        let progress = Arc::new(Progress::new(&work));
        tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap()
            .block_on(work.run(self.worker.clone(), progress))
    }

    fn preview(&self, work: Work) -> Review {
        let Report::Preview(review) = self.run(work).unwrap() else {
            panic!("Expected a preview");
        };
        *review
    }

    fn count(&self) -> i64 {
        self.db
            .query_row("SELECT count(*) FROM items", [], |r| r.get(0))
            .unwrap()
    }
}

#[test]
fn creating_tables_and_indexes_requires_review_and_preserves_constraints() {
    let f = Fixture::new();
    let table = serde_json::from_value(json!({
        "name":"child",
        "columns":[{"name":"owner","columnType":"integer","notNull":true,"unique":false}],
        "primaryKey":[],"autoIncrement":false,"strict":true,"withoutRowid":false,
        "checks":["owner > 0"],
        "foreignKeys":[{"columns":[0],"targetTable":"items","targetColumns":["id"],
            "onUpdate":"cascade","onDelete":"restrict","deferred":true}]
    }))
    .unwrap();
    let preview = f.preview(Work::Create(table));
    assert!(preview.text.contains("FOREIGN KEY") && preview.text.contains("CHECK"));
    let exists = || {
        f.db.query_row(
            "SELECT EXISTS(SELECT 1 FROM main.sqlite_schema WHERE type='table' AND name='child')",
            [],
            |row| row.get::<_, bool>(0),
        )
        .unwrap()
    };
    assert!(!exists());
    f.run(Work::Confirm(preview, None)).unwrap();
    assert!(exists());
    assert!(f.db.execute_batch("INSERT INTO child VALUES(-1)").is_err());
    let index = f.preview(Work::Change(json!({
        "kind":"defineIndex","name":"ix_child","table":"child",
        "terms":[{"column":"owner","descending":true}],"unique":false,
        "predicate":"owner > 0","replace":false
    })));
    assert!(index.text.contains(" DESC") && index.text.contains(" WHERE "));
    f.run(Work::Confirm(index, None)).unwrap();
    assert_eq!(
        f.db.query_row(
            "SELECT COUNT(*) FROM pragma_index_list('child') WHERE name='ix_child'",
            [],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        1
    );
}

#[test]
fn schema_uses_reviewed_version_and_quotes_identifiers() {
    let f = Fixture::new();
    let change = || {
        Work::Change(json!({
            "kind":"renameColumn","table":"items","column":"value","name":"名\"; DROP TABLE items;--"
        }))
    };
    let preview = f.preview(change());
    assert!(preview.text.contains(r#""名""; DROP TABLE items;--""#));
    f.db.execute_batch("CREATE TABLE unrelated(v)").unwrap();
    assert!(
        matches!(f.run(Work::Confirm(preview,None)),Err(reason) if reason.contains("changed after preview"))
    );
    assert_eq!(
        f.db.query_row("SELECT value FROM items", [], |r| r.get::<_, String>(0))
            .unwrap(),
        "猫"
    );
    let preview = f.preview(change());
    assert!(matches!(
        f.run(Work::Confirm(preview, None)).unwrap(),
        Report::Finished { changed: true, .. }
    ));
    assert_eq!(f.count(), 1);
}

#[test]
fn rebuild_requires_a_fresh_backup_and_verifies_rows() {
    let f = Fixture::new();
    let reorder =
        || Work::Change(json!({"kind":"reorderColumns","table":"items","columns":["value","id"]}));
    let preview = f.preview(reorder());
    assert!(preview.backup);
    assert!(f.run(Work::Confirm(preview, None)).is_err());
    let path = f.dir.path().join("before.sqlite");
    let preview = f.preview(reorder());
    f.run(Work::Confirm(preview, Some(path.clone()))).unwrap();
    let backup = Connection::open(path).unwrap();
    assert_eq!(
        backup
            .query_row("SELECT * FROM items", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        1
    );
    assert_eq!(
        f.db.query_row("SELECT * FROM items", [], |r| r.get::<_, String>(0))
            .unwrap(),
        "猫"
    );
}

#[test]
fn restore_preserves_active_database_and_never_clobbers() {
    let f = Fixture::new();
    let source = f.dir.path().join("backup.sqlite");
    let target = f.dir.path().join("restored.sqlite");
    f.run(Work::Tool(ToolRequest::Backup(source.clone())))
        .unwrap();
    f.db.execute_batch("INSERT INTO items VALUES(2,'second')")
        .unwrap();
    let copy = || Work::RestoreCopy {
        source: source.clone(),
        target: target.clone(),
    };
    f.run(copy()).unwrap();
    assert!(f.run(copy()).is_err());
    assert_eq!(f.count(), 2);
    let backup = Connection::open(target).unwrap();
    assert_eq!(
        backup
            .query_row("SELECT count(*) FROM items", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        1
    );
    assert!(f.run(Work::Tool(ToolRequest::Restore(source))).is_err());
}

#[test]
fn preview_cannot_write_and_import_rejects_modified_file_or_constraint_conflict() {
    let f = Fixture::new();
    let input = f.dir.path().join("data.csv");
    let records = || ToolRequest::ImportRecords {
        table: "items".into(),
        columns: vec![],
        conflict: Conflict::Abort,
        options: RecordOptions {
            format: RecordFormat::Csv,
            encoding: Default::default(),
            delimiter: None,
            null_token: r"\N".into(),
            header: true,
            spreadsheet_safe: false,
            quote: Default::default(),
            escape: Default::default(),
        },
        path: input.clone(),
        preview: false,
    };
    std::fs::write(&input, "id,value\n2,pending\n").unwrap();
    assert!(f.run(Work::Tool(records())).is_err());
    let preview = f.preview(Work::Import(records()));
    assert!(preview.text.contains("pending"));
    assert_eq!(f.count(), 1);
    std::fs::write(&input, "id,value\n2,pending\n1,duplicate\n").unwrap();
    assert!(
        matches!(f.run(Work::Confirm(preview,None)),Err(reason) if reason.contains("源文件已变更"))
    );
    let preview = f.preview(Work::Import(records()));
    assert!(f.run(Work::Confirm(preview, None)).is_err());
    assert_eq!(f.count(), 1);
    std::fs::write(&input, "id,value\n2,done\n").unwrap();
    let preview = f.preview(Work::Import(records()));
    f.run(Work::Confirm(preview, None)).unwrap();
    assert_eq!(f.count(), 2);
}

#[test]
fn export_follows_typed_browser_filter_and_order_across_pages() {
    use anovadbstudio_core::{BrowseRequest, BrowseSort};
    use anovadbstudio_driver_sqlite::browse::{Filter, FilterOperator, FilterValue};
    let f = Fixture::new();
    f.db.execute_batch("INSERT INTO items VALUES(2,'second'),(3,'third')")
        .unwrap();
    let path = f.dir.path().join("sorted.csv");
    let table = crate::sqlite::table_request(
        BrowseRequest {
            table: "items".into(),
            namespace: "main".into(),
            sort: Some(BrowseSort {
                column: "id".into(),
                descending: true,
            }),
            filter: None,
            offset: 1,
            limit: 1,
        },
        Some(Filter {
            column: "id".into(),
            operator: FilterOperator::Gt,
            value: Some(FilterValue::Integer("1".into())),
        }),
    );
    let options = serde_json::from_value(json!({"format":"csv","header":true})).unwrap();
    f.run(Work::Tool(ToolRequest::ExportTable {
        table,
        columns: vec![1],
        options,
        path: path.clone(),
    }))
    .unwrap();
    let csv = std::fs::read_to_string(path).unwrap();
    assert_eq!(csv.lines().count(), 3);
    assert!(csv.find("third").unwrap() < csv.find("second").unwrap());
    assert!(!csv.contains('猫'));
}

#[test]
fn maintenance_and_sql_scripts_require_explicit_review() {
    let f = Fixture::new();
    let vacuum = f.preview(Work::Tool(ToolRequest::Maintenance(Maintenance::Vacuum)));
    assert!(vacuum.destructive);
    let input = f.dir.path().join("change.sql");
    std::fs::write(&input, "DELETE FROM items;").unwrap();
    assert!(
        f.run(Work::Tool(ToolRequest::ImportSql(input.clone())))
            .is_err()
    );
    let preview = f.preview(Work::Import(ToolRequest::ImportSql(input)));
    assert!(preview.destructive);
    assert!(preview.text.contains("DELETE FROM items;"));
    assert_eq!(f.count(), 1);
    f.run(Work::Confirm(preview, None)).unwrap();
    assert_eq!(f.count(), 0);
    let Report::Finished { text, changed } = f
        .run(Work::Tool(ToolRequest::Maintenance(
            Maintenance::IntegrityCheck,
        )))
        .unwrap()
    else {
        panic!("Expected check result")
    };
    assert!(text.contains("ok"));
    assert!(!changed);
}

#[test]
fn typed_defaults_generated_columns_and_sorted_expression_indexes() {
    use super::designer::options;
    let f = Fixture::new();
    let (default, _) = options("text", "a'b");
    let (_, generated) = options("stored", "upper(name)");
    let table = serde_json::from_value(json!({
        "name":"names",
        "columns":[
            {"name":"name","columnType":"text","notNull":true,"unique":false,
             "default":default,"collation":"nocase","check":"length(name)>0"},
            {"name":"caps","columnType":"text","notNull":false,"unique":false,
             "generated":generated}
        ],
        "primaryKey":[],"autoIncrement":false,"strict":true,"withoutRowid":false
    }))
    .unwrap();
    let preview = f.preview(Work::Create(table));
    assert!(preview.text.contains("STORED") && preview.text.contains("'a''b'"));
    f.run(Work::Confirm(preview, None)).unwrap();
    f.db.execute_batch("INSERT INTO names DEFAULT VALUES")
        .unwrap();
    assert_eq!(
        f.db.query_row("SELECT caps FROM names WHERE name=?1", ["A'B"], |r| r
            .get::<_, String>(0))
            .unwrap(),
        "A'B"
    );
    assert!(
        f.db.execute("INSERT INTO names(name) VALUES (?1)", [""])
            .is_err()
    );
    let index = f.preview(Work::Change(json!({
        "kind":"defineIndex","name":"names_ix","table":"names",
        "terms":[{"expression":"length(name)","descending":true},{"column":"name","descending":false}],
        "unique":false,"predicate":null,"replace":false
    })));
    f.run(Work::Confirm(index, None)).unwrap();
    assert_eq!(
        f.db.query_row(
            "SELECT count(*) FROM pragma_index_xinfo('names_ix')
        WHERE (cid=-2 AND desc=1) OR (name='name' AND desc=0)",
            [],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        2
    );
}

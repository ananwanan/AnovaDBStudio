use super::*;
use anovadbstudio_core::{BrowseFilter, BrowseSort};
use std::time::{Duration, Instant};

fn request(table: &str) -> BrowseRequest {
    BrowseRequest {
        namespace: "main".into(),
        table: table.into(),
        offset: 0,
        limit: 100,
        sort: None,
        filter: None,
    }
}

fn finish(db: &Sqlite, job: &str) -> Report {
    let until = Instant::now() + Duration::from_secs(10);
    loop {
        if let Some(report) = db.poll(job).unwrap() {
            return report;
        }
        assert!(Instant::now() < until);
        std::thread::sleep(Duration::from_millis(2));
    }
}

fn run(db: &Sqlite, sql: &str, capture: bool) -> Report {
    let job = db.start(sql.into(), 5000, capture, true).unwrap();
    let report = finish(db, &job);
    assert!(report.error.is_none(), "{:?}", report.error);
    report
}

#[test]
fn drafts_follow_hidden_rowids_through_pages_and_sort_then_commit_once() {
    let dir = tempfile::tempdir().unwrap();
    let db = Sqlite::open(dir.path().join("pages.db"), false, true).unwrap();
    run(
        &db,
        "CREATE TABLE t(x); INSERT INTO t VALUES('a'),('a'),('b')",
        false,
    );
    let mut req = request("t");
    req.limit = 1;
    let first = db.browse(req.clone()).unwrap();
    let first_edit = Edit::Update(0, vec![(0, Value::Text("first".into()))]);
    let mut second = db.page(&first.source, 1).unwrap();
    let mut drafts = reanchor(&first, &mut second, vec![first_edit]).unwrap();
    assert!(matches!(drafts[0], Edit::Update(1, _)));
    assert_eq!(hidden_rowid(&second, 1), Some("1"));
    assert_eq!(prior_cells(&second, 1), Some(first.rows[0].clone()));
    drafts.push(Edit::Delete(0));
    req.sort = Some(BrowseSort {
        column: "x".into(),
        descending: true,
    });
    let mut sorted = db.browse(req).unwrap();
    let drafts = reanchor(&second, &mut sorted, drafts).unwrap();
    assert_eq!(sorted.rows.len(), 1);
    assert_eq!(sorted.rows[0][0], Value::Text("b".into()));
    let mut back = db.page(&sorted.source, 1).unwrap();
    let drafts = reanchor(&sorted, &mut back, drafts).unwrap();
    assert!(matches!(
        drafts.as_slice(),
        [Edit::Update(0, _), Edit::Delete(1)]
    ));
    db.commit(&back, drafts).unwrap();
    let rows = db.browse(request("t")).unwrap().rows;
    assert_eq!(
        rows,
        vec![
            vec![Value::Text("first".into())],
            vec![Value::Text("b".into())]
        ]
    );
    db.close();
}

#[test]
fn cross_page_composite_drafts_reject_other_sessions_and_never_rebase_changed_originals() {
    let dir = tempfile::tempdir().unwrap();
    let db = Sqlite::open(dir.path().join("keys.db"), false, true).unwrap();
    run(
        &db,
        "CREATE TABLE t(k,n,x,PRIMARY KEY(k,n)) WITHOUT ROWID;
             CREATE TABLE other(k,n,x,PRIMARY KEY(k,n)) WITHOUT ROWID;
             INSERT INTO t VALUES(1,'a','original'),(1,'b','second')",
        false,
    );
    let mut req = request("t");
    req.limit = 1;
    let first = db.browse(req.clone()).unwrap();
    let change = Edit::Update(0, vec![(2, Value::Text("new".into()))]);
    let mut wrong = db.browse(request("other")).unwrap();
    assert!(reanchor(&first, &mut wrong, vec![change.clone()]).is_err());
    let peer = Sqlite::open(db.path.clone(), false, false).unwrap();
    let mut foreign = peer.browse(req.clone()).unwrap();
    assert!(reanchor(&first, &mut foreign, vec![change.clone()]).is_err());
    let mut second = db.page(&first.source, 1).unwrap();
    let mut drafts = reanchor(&first, &mut second, vec![change]).unwrap();
    drafts.insert(0, Edit::Delete(0));
    run(&peer, "UPDATE t SET x='changed' WHERE n='a'", false);
    let mut back = db.page(&second.source, 0).unwrap();
    assert!(reanchor(&second, &mut back, drafts.clone()).is_err());
    assert!(db.commit(&second, drafts).is_err());
    let rows = db.browse(request("t")).unwrap().rows;
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0][2], Value::Text("changed".into()));
    peer.close();
    db.close();
}

#[test]
fn typed_filters_distinguish_sqlite_storage_classes() {
    let dir = tempfile::tempdir().unwrap();
    let db = Sqlite::open(dir.path().join("filters.db"), false, true).unwrap();
    run(
        &db,
        "CREATE TABLE t(x); INSERT INTO t VALUES (NULL),(123),('123'),(1.5),(X'313233')",
        false,
    );
    use FilterOperator as Op;
    use FilterValue as F;
    for (op, v, expected) in [
        (
            Op::Eq,
            Some(F::Integer("123".into())),
            Value::Integer("123".into()),
        ),
        (
            Op::Eq,
            Some(F::Text("123".into())),
            Value::Text("123".into()),
        ),
        (
            Op::Eq,
            Some(F::Blob("313233".into())),
            Value::Binary("313233".into()),
        ),
        (
            Op::Lt,
            Some(F::Real("2.25".into())),
            Value::Real("1.5".into()),
        ),
        (Op::IsNull, None, Value::Null),
    ] {
        let filter = Filter {
            column: "x".into(),
            operator: op,
            value: v,
        };
        let grid = db.browse_filtered(request("t"), Some(filter)).unwrap();
        assert_eq!(grid.rows, vec![vec![expected]]);
    }
    db.close();
}

#[test]
fn generated_view_sql_quotes_one_identifier_and_limits_rows() {
    let dir = tempfile::tempdir().unwrap();
    let db = Sqlite::open(dir.path().join("views.db"), false, true).unwrap();
    run(
        &db,
        r#"
        CREATE TABLE sentinel(x);
        CREATE VIEW "a""; DROP TABLE sentinel; --" AS
            WITH RECURSIVE c(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM c WHERE i<220)
            SELECT i FROM c;
    "#,
        false,
    );
    let report = run(&db, &preview_sql("a\"; DROP TABLE sentinel; --"), true);
    assert_eq!(report.sets[0].1.total, Some(200));
    assert!(db.browse(request("sentinel")).is_ok());
    db.close();
}

#[test]
fn creation_never_replaces_files_and_existing_opens_do_not_create() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("已有.sqlite");
    assert!(Sqlite::open(path.clone(), false, false).is_err());
    assert!(Sqlite::open(path.clone(), true, true).is_err());
    assert!(!path.exists());
    let db = Sqlite::open(path.clone(), false, true).unwrap();
    run(&db, "CREATE TABLE t(x); INSERT INTO t VALUES(7)", false);
    db.close();
    assert!(Sqlite::open(path.clone(), false, true).is_err());
    let ro = Sqlite::open(path, true, false).unwrap();
    assert!(ro.read_only);
    let grid = ro.browse(request("t")).unwrap();
    assert_eq!(grid.rows[0][0], Value::Integer("7".into()));
    assert!(grid.read_only.is_some());
    assert!(!row_editable(&grid, 0));
    assert!(ro.commit(&grid, vec![Edit::Delete(0)]).is_err());
    ro.close();
}

#[test]
fn capture_uses_original_statement_and_preserves_duplicate_columns_and_storage_classes() {
    let dir = tempfile::tempdir().unwrap();
    let db = Sqlite::open(dir.path().join("test.db"), false, true).unwrap();
    let report = run(
        &db,
        "
        PRAGMA journal_mode=WAL;
        CREATE TABLE t(i INTEGER PRIMARY KEY);
        WITH RECURSIVE c(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM c WHERE i<245)
        INSERT INTO t SELECT i FROM c RETURNING i;
        SELECT i AS x, NULL AS x, 9223372036854775807, 1.25, '中文', x'00ff', CAST(x'ff' AS TEXT)
        FROM t ORDER BY i;
        UPDATE t SET i = i + 1000;
    ",
        true,
    );
    assert_eq!(report.sets.len(), 3);
    let preview = &report.sets[1].1;
    assert!(matches!(preview.source, Source::Preview));
    assert_eq!(preview.rows.len(), 200);
    assert_eq!(preview.total, None);
    let grid = &report.sets[2].1;
    assert!(grid.read_only.is_some());
    assert_eq!(grid.columns[0].name, grid.columns[1].name);
    assert_eq!(grid.total, Some(245));
    let last = db.page(&grid.source, 200).unwrap();
    assert_eq!(last.next, None);
    assert_eq!(last.rows.len(), 45);
    assert_eq!(
        last.rows[0],
        vec![
            Value::Integer("201".into()),
            Value::Null,
            Value::Integer(i64::MAX.to_string()),
            Value::Real("1.25".into()),
            Value::Text("中文".into()),
            Value::Binary("00ff".into()),
            Value::Opaque("ff".into()),
        ]
    );
    assert_eq!(
        db.browse(request("t")).unwrap().rows[0][0],
        Value::Integer("1001".into())
    );
    db.release(&grid.source);
    assert!(db.page(&grid.source, 0).is_err());
    db.close();
}

#[test]
fn schema_and_filtered_edits_preserve_composite_keys_and_check_conflicts() {
    let dir = tempfile::tempdir().unwrap();
    let db = Sqlite::open(dir.path().join("test.db"), false, true).unwrap();
    run(
        &db,
        r#"
        CREATE TABLE "a""表"(k TEXT, n INTEGER, b, PRIMARY KEY (k,n)) WITHOUT ROWID;
        INSERT INTO "a""表" VALUES('x',1,'a'),('x',2,'b'),('x',3,'c'),('y',1,'d');
        CREATE TABLE child(a,b,FOREIGN KEY(a,b) REFERENCES "a""表"(k,n));
    "#,
        false,
    );
    let schema = db.schema().unwrap();
    let child = schema.objects.iter().find(|o| o.name == "child").unwrap();
    assert_eq!(child.foreign_keys.len(), 1);
    assert_eq!(child.foreign_keys[0].source_columns, ["a", "b"]);
    assert_eq!(child.foreign_keys[0].target_columns, ["k", "n"]);
    let mut query = request("a\"表");
    query.limit = 2;
    query.sort = Some(BrowseSort {
        column: "n".into(),
        descending: true,
    });
    query.filter = Some(BrowseFilter {
        column: "k".into(),
        value: Some("x".into()),
    });
    let grid = db.browse(query.clone()).unwrap();
    assert_eq!(grid.next, Some(2));
    let second = db.page(&grid.source, 2).unwrap();
    assert_eq!(second.rows.len(), 1);
    assert_eq!(second.rows[0][2], Value::Text("a".into()));
    let other = rusqlite::Connection::open(&db.path).unwrap();
    other
        .execute(r#"UPDATE "a""表" SET b='new' WHERE k='x' AND n=2"#, [])
        .unwrap();
    let changes = vec![
        Edit::Update(0, vec![(2, Value::Binary("00ff".into()))]),
        Edit::Insert(vec![
            (0, Value::Text("x".into())),
            (1, Value::Integer("4".into())),
            (2, Value::Null),
        ]),
        Edit::Delete(1),
    ];
    assert!(db.commit(&grid, changes.clone()).is_err());
    let fresh = db.page(&grid.source, 0).unwrap();
    assert_eq!(fresh.rows[0][2], Value::Text("c".into()));
    assert_eq!(fresh.rows[1][2], Value::Text("new".into()));
    db.commit(&fresh, changes).unwrap();
    let saved = db.page(&grid.source, 0).unwrap();
    assert_eq!(saved.rows[0][2], Value::Null);
    assert_eq!(saved.rows[1][2], Value::Binary("00ff".into()));
    query.filter.as_mut().unwrap().value = Some("x' OR 1=1 --".into());
    assert!(db.browse(query).unwrap().rows.is_empty());
    db.close();
}

#[test]
fn rowid_edits_reject_previews_generated_columns_oversize_batches_and_manual_transactions() {
    let dir = tempfile::tempdir().unwrap();
    let db = Sqlite::open(dir.path().join("test.db"), false, true).unwrap();
    run(
        &db,
        "
        CREATE TABLE t(x, y GENERATED ALWAYS AS (length(x)));
        INSERT INTO t VALUES(zeroblob(50000)), ('same'), ('same');
    ",
        false,
    );
    let grid = db.browse(request("t")).unwrap();
    assert!(!row_editable(&grid, 0));
    assert!(row_editable(&grid, 1));
    assert_eq!(grid.writable, [true, false]);
    assert!(db.commit(&grid, vec![Edit::Delete(0)]).is_err());
    assert!(
        db.commit(&grid, vec![Edit::Update(1, vec![(1, Value::Null)])])
            .is_err()
    );
    let large = Edit::Insert(vec![(0, Value::Text("x".repeat(16 * 1024)))]);
    assert!(db.commit(&grid, vec![large; 64]).is_err());
    assert!(run(&db, "BEGIN", false).transaction_open);
    assert!(db.commit(&grid, vec![Edit::Delete(1)]).is_err());
    assert!(!run(&db, "ROLLBACK", false).transaction_open);
    db.commit(
        &grid,
        vec![Edit::Update(
            2,
            vec![(0, Value::Integer(i64::MIN.to_string()))],
        )],
    )
    .unwrap();
    let saved = db.page(&grid.source, 0).unwrap();
    assert_eq!(saved.rows[1][0], Value::Text("same".into()));
    assert_eq!(saved.rows[2][0], Value::Integer(i64::MIN.to_string()));
    db.close();
}

#[test]
fn cancellation_and_script_failures_preserve_commit_boundaries() {
    let dir = tempfile::tempdir().unwrap();
    let db = Sqlite::open(dir.path().join("test.db"), false, true).unwrap();
    let job = db.start(
        "CREATE TABLE t(i); INSERT INTO t VALUES(1); BEGIN; INSERT INTO t VALUES(2); SELECT * FROM missing".into(),
        5000, false, true,
    ).unwrap();
    let failed = finish(&db, &job);
    assert!(failed.error.unwrap().contains("回滚"));
    assert!(!failed.transaction_open);
    let job = db
        .start(
            "WITH RECURSIVE c(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM c) SELECT sum(i) FROM c"
                .into(),
            5000,
            false,
            false,
        )
        .unwrap();
    db.cancel(&job).unwrap();
    assert!(finish(&db, &job).error.unwrap().contains("取消"));
    assert_eq!(db.browse(request("t")).unwrap().rows.len(), 1);
    db.close();
}

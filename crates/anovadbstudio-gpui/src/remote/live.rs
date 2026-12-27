//! Opt-in tests against disposable loopback services. An explicit invocation
//! must fail if the selected fixture is missing or reports the wrong engine.
use std::{
    env, fs,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use anovadbstudio_core::{BrowseSort, ConnectionConfig, SchemaObjectKind};
use serde_json::json;

use super::*;
use crate::model::Value;

fn connection() -> Connect {
    let (dialect, prefix, user) = match env::var("ANOVADBSTUDIO_GPUI_FIXTURE").as_deref() {
        Ok("postgres") => (Dialect::PostgreSql, "TEST_PG", "USER"),
        Ok("mysql") => (Dialect::MySql, "MYSQL", "USERNAME"),
        Ok("mariadb") => (Dialect::MariaDb, "MYSQL", "USERNAME"),
        _ => panic!("Select a disposable postgres, mysql or mariadb GPUI fixture"),
    };
    let required = |suffix| {
        let key = format!("ANOVADBSTUDIO_{prefix}_{suffix}");
        env::var(&key).unwrap_or_else(|_| panic!("Missing {key}"))
    };
    let config = ConnectionConfig {
        host: required("HOST"),
        port: required("PORT").parse().unwrap(),
        database: required("DATABASE"),
        username: required(user),
        connect_timeout_ms: 5000,
        tls: dialect == Dialect::PostgreSql
            && env::var("ANOVADBSTUDIO_TEST_PG_TLS").as_deref() == Ok("1"),
    };
    assert!(config.host == "127.0.0.1" && config.database == "anovadbstudio_test");
    assert!(config.username == "anovadbstudio_test");
    Connect {
        dialect,
        config,
        password: required("PASSWORD").into(),
        use_saved: false,
        remember: false,
        ssh: None,
    }
}

fn execute(db: &Remote, sql: String, script: bool) -> Report {
    let job = db.start(sql, 10_000, true, script).unwrap();
    let started = Instant::now();
    loop {
        if let Some(report) = db.poll(&job).unwrap() {
            assert_eq!(report.error, None);
            return report;
        }
        assert!(started.elapsed() < Duration::from_secs(15));
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn create_table(db: &Remote, namespace: &str, table: &str) {
    let (request, boundary) = match db.dialect() {
        Dialect::PostgreSql => (
            json!({"namespace":namespace,"change":{
                "kind":"createTable","table":table,"primaryKey":["id"],"columns":[
                    {"name":"id","columnType":"bigint","notNull":true},
                    {"name":"note","columnType":"text","notNull":false},
                    {"name":"payload","columnType":"bytea","notNull":false}
                ]
            }}),
            "独立事务",
        ),
        Dialect::MySql | Dialect::MariaDb => (
            json!({"namespace":namespace,"name":table,"change":{
                "kind":"createTable","engine":"innoDb","charset":"utf8mb4","primaryKey":["id"],
                "columns":[
                    {"name":"id","dataType":{"type":"bigInt","unsigned":false},"nullable":false,"autoIncrement":false},
                    {"name":"note","dataType":{"type":"text"},"nullable":true,"autoIncrement":false},
                    {"name":"payload","dataType":{"type":"blob"},"nullable":true,"autoIncrement":false}
                ]
            }}),
            "隐式提交",
        ),
    };
    let review = db.preview_schema(request.to_string()).unwrap();
    assert!(review.description.contains(boundary));
    assert!(!db.schema().unwrap().objects.iter().any(|o| o.name == table));
    db.apply(review).unwrap();
}

fn import_and_query(db: &Remote, request: &BrowseRequest) {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("input.jsonl");
    let records = (0..53)
        .map(|i| {
            json!({
                "id": i64::MAX - i, "note": (i != 0).then_some("测试 ' 🍏"),
                "payload": Value::Binary("00ff".into())
            })
            .to_string()
        })
        .collect::<Vec<_>>()
        .join("\n");
    fs::write(&input, records).unwrap();
    let preview = db.preview_import(request.clone(), input.clone()).unwrap();
    fs::remove_file(input).unwrap();
    assert!(db.browse(request.clone()).unwrap().rows.is_empty());
    db.apply(preview).unwrap();

    // The namespace is fixed by the fixture and the table suffix is numeric.
    let sql = format!(
        "SELECT id AS x, note AS x, payload FROM {}.{} ORDER BY id DESC",
        request.namespace, request.table
    );
    let report = execute(db, sql, false);
    assert_eq!(report.sets.len(), 1);
    let grid = &report.sets[0].1;
    assert_eq!(grid.columns[0].name, grid.columns[1].name);
    assert_eq!(grid.total, Some(53));
    assert_eq!(grid.rows.len(), 50);
    assert_eq!(
        grid.rows[0],
        [
            Value::Integer(i64::MAX.to_string()),
            Value::Null,
            Value::Binary("00ff".into())
        ]
    );
    assert_eq!(grid.rows[1][1], Value::Text("测试 ' 🍏".into()));
    assert!(db.commit(grid, vec![Edit::Delete(0)]).is_err());
    let page = db.page(&grid.source, grid.next.unwrap()).unwrap();
    assert_eq!(page.rows.len(), 3);
    assert_eq!(page.next, None);
    let Source::Remote { job, set } = &grid.source else {
        panic!("Expected a captured remote result");
    };
    let output = dir.path().join("rows.jsonl");
    db.export(job, *set, ExportFormat::JsonLines, output.clone())
        .unwrap();
    let output = fs::read_to_string(output).unwrap();
    let mut lines = output
        .lines()
        .map(|s| serde_json::from_str::<serde_json::Value>(s).unwrap());
    assert_eq!(
        lines.next().unwrap(),
        json!({"type":"columns", "columns":grid.columns})
    );
    for row in grid.rows.iter().chain(&page.rows) {
        assert_eq!(lines.next().unwrap(), json!({"type":"row", "values":row}));
    }
    assert!(lines.next().is_none());
}

fn edit_and_rollback(db: &Remote, request: &BrowseRequest) {
    let first = db.browse(request.clone()).unwrap();
    assert_eq!(first.read_only, None);
    assert_eq!(first.next, Some(32));
    let next = db.page(&first.source, first.next.unwrap()).unwrap();
    assert_eq!(next.rows.len(), 21);
    assert_eq!(next.next, None);

    let peer = Remote::connect(connection()).unwrap();
    let update = |row, text: &str| Edit::Update(row, vec![(1, Value::Text(text.into()))]);
    assert!(peer.commit(&first, vec![Edit::Delete(0)]).is_err());
    peer.schema().unwrap();
    let other = peer.browse(request.clone()).unwrap();
    peer.commit(&other, vec![update(1, "committed")]).unwrap();
    // The first change is valid, the second conflicts with a committed edit.
    // Another session must see neither a partial delete nor an overwritten row.
    let conflict = db
        .commit(&first, vec![Edit::Delete(0), update(1, "stale")])
        .unwrap_err();
    assert!(conflict.contains("row changed"), "{conflict}");
    let observed = peer.browse(request.clone()).unwrap();
    assert_eq!(observed.rows[0], first.rows[0]);
    assert_eq!(observed.rows[1][1], Value::Text("committed".into()));
    peer.close();

    let target = format!("{}.{}", request.namespace, request.table);
    execute(
        db,
        format!(
            "START TRANSACTION; DELETE FROM {target} WHERE id = 9223372036854775807; ROLLBACK;"
        ),
        true,
    );
    let fresh = db.browse(request.clone()).unwrap();
    assert_eq!(fresh.rows, observed.rows);
    db.commit(
        &fresh,
        vec![
            Edit::Delete(0),
            Edit::Insert(vec![(0, Value::Integer("1".into()))]),
        ],
    )
    .unwrap();
    let refreshed = db.browse(request.clone()).unwrap();
    assert_eq!(refreshed.rows[0], observed.rows[1]);
    let last = db.page(&refreshed.source, 52).unwrap();
    assert_eq!(
        last.rows,
        [vec![Value::Integer("1".into()), Value::Null, Value::Null]]
    );
}

#[test]
#[ignore = "requires an explicitly selected disposable GPUI database fixture"]
fn native_remote_workflow() {
    let options = connection();
    let expected = options.dialect;
    let tls = options.config.tls;
    Remote::test(connection()).unwrap();
    let db = Remote::connect(options).unwrap();
    assert_eq!(db.dialect(), expected);
    let info = db.connection_info();
    assert_eq!(info.tls, tls);
    assert!(info.connected && info.capabilities.query && info.capabilities.editable_rows);
    let namespace = if expected == Dialect::PostgreSql {
        "public"
    } else {
        info.database
    };
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let table = format!("gpui_{nonce}");
    create_table(&db, namespace, &table);
    let schema = db.schema().unwrap();
    assert!(schema.objects.iter().any(|o| {
        o.namespace == namespace
            && o.name == table
            && o.kind == SchemaObjectKind::Table
            && o.columns[0].primary_key_position == Some(1)
    }));
    let request = BrowseRequest {
        namespace: namespace.into(),
        table: table.clone(),
        offset: 0,
        limit: 32,
        sort: Some(BrowseSort {
            column: "id".into(),
            descending: true,
        }),
        filter: None,
    };
    import_and_query(&db, &request);
    edit_and_rollback(&db, &request);
    execute(&db, format!("DROP TABLE {namespace}.{table}"), false);
    db.close();
    assert!(!db.is_connected());
}

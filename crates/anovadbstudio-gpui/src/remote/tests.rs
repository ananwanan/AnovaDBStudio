//! Exercise the real worker, capture and exporter without opening a network socket.
use std::{
    sync::{Arc, atomic::AtomicBool},
    time::{Duration, Instant},
};

use anovadbstudio_core::{
    BrowseFilter, BrowseSort, DatabaseCapabilities, DatabaseConnection, DatabaseInfo, ErrorKind,
    QueryCancellation, QuerySink, SchemaColumn, SchemaObject, SchemaObjectKind,
};
use anovadbstudio_driver_pg::edit::RowChange;

use super::*;
use crate::model::{QueryColumn, Value};

struct Fixture(Arc<AtomicBool>);

impl QueryCancellation for Fixture {
    fn cancel(&self) -> Result<(), DatabaseError> {
        self.0.store(true, Ordering::Release);
        Ok(())
    }
}

fn column(name: &str) -> QueryColumn {
    QueryColumn {
        name: name.into(),
        type_name: "int8".into(),
    }
}

impl DatabaseConnection for Fixture {
    fn info(&self) -> DatabaseInfo {
        DatabaseInfo {
            dialect: Dialect::PostgreSql,
            version: "test".into(),
            database: "fixture".into(),
            capabilities: DatabaseCapabilities {
                query: true,
                browse: true,
                editable_rows: true,
                ..Default::default()
            },
        }
    }

    fn cancellation(&self) -> Box<dyn QueryCancellation> {
        Box::new(Fixture(self.0.clone()))
    }

    fn query(&mut self, req: &QueryRequest, sink: &mut dyn QuerySink) -> Result<(), DatabaseError> {
        if req.sql == "wait" {
            let start = Instant::now();
            while !self.0.load(Ordering::Acquire) && start.elapsed() < Duration::from_secs(2) {
                std::thread::sleep(Duration::from_millis(1));
            }
            if self.0.load(Ordering::Acquire) {
                return Err(DatabaseError::new(ErrorKind::Cancelled, "Cancelled"));
            }
            return Err(DatabaseError::new(ErrorKind::TimedOut, "Timed out"));
        }
        assert!(req.script);
        sink.begin(vec![])?;
        sink.finish(Some(42))?;
        sink.begin(vec![column("id"), column("id")])?;
        for n in 0..52 {
            sink.row(vec![
                Value::Integer((i64::MAX - n).to_string()),
                Value::Null,
            ])?;
        }
        sink.finish(None)?;
        let mut failed = DatabaseError::new(ErrorKind::QueryFailed, "Final statement failed");
        failed.position = Some(62);
        failed.sql_state = Some("42601".into());
        Err(failed)
    }

    fn schema(&mut self) -> Result<SchemaSnapshot, DatabaseError> {
        Ok(SchemaSnapshot {
            namespaces: vec!["public".into()],
            objects: vec![SchemaObject {
                namespace: "public".into(),
                name: "items".into(),
                kind: SchemaObjectKind::Table,
                definition: None,
                parent: None,
                foreign_keys: vec![],
                attributes: Default::default(),
                columns: vec![SchemaColumn {
                    name: "id".into(),
                    type_name: "bigint".into(),
                    nullable: false,
                    primary_key_position: Some(1),
                    default_sql: None,
                }],
            }],
        })
    }

    fn definition(
        &mut self,
        _: &str,
        _: SchemaObjectKind,
        _: &str,
    ) -> Result<Option<String>, DatabaseError> {
        Ok(Some("verified".into()))
    }

    fn browse(
        &mut self,
        request: &BrowseRequest,
        sink: &mut dyn QuerySink,
    ) -> Result<(), DatabaseError> {
        assert!(request.sort.as_ref().unwrap().descending);
        assert_eq!(
            request.filter.as_ref().unwrap().value.as_deref(),
            Some("'quoted'")
        );
        sink.begin(vec![column("id")])?;
        for index in (request.offset..4).take(usize::from(request.limit)) {
            sink.row(vec![Value::Integer((i64::MAX - index as i64).to_string())])?;
        }
        sink.finish(None)
    }
}

fn remote() -> Remote {
    Remote::new(
        SessionWorker::connect(|| Ok(Box::new(Fixture(Arc::default())))).unwrap(),
        true,
        false,
    )
}

#[test]
fn connection_details_report_only_negotiated_features() {
    let db = remote();
    let snapshot = db.connection_info();
    assert!(snapshot.connected && snapshot.tls && !snapshot.ssh);
    assert_eq!(snapshot.version, "test");
    assert_eq!(snapshot.database, "fixture");
    assert!(snapshot.capabilities.query && snapshot.capabilities.browse);
    assert!(!snapshot.capabilities.explain && !snapshot.capabilities.schema_designer);
    db.close();
    assert!(!db.connection_info().connected);
}

fn report(db: &Remote, job: &str) -> Report {
    let started = Instant::now();
    loop {
        if let Some(report) = db.poll(job).unwrap() {
            return report;
        }
        assert!(started.elapsed() < Duration::from_secs(5));
        std::thread::sleep(Duration::from_millis(1));
    }
}

fn request() -> BrowseRequest {
    BrowseRequest {
        namespace: "public".into(),
        table: "items".into(),
        offset: 0,
        limit: 2,
        sort: Some(BrowseSort {
            column: "id".into(),
            descending: true,
        }),
        filter: Some(BrowseFilter {
            column: "id".into(),
            value: Some("'quoted'".into()),
        }),
    }
}

#[test]
fn partial_script_preserves_completed_frames_position_and_lossless_exports() {
    let db = remote();
    assert!(db.is_connected());
    let id = db.start("script".into(), 1_000, false, true).unwrap();
    let result = report(&db, &id);
    assert!(result.message.contains("42"));
    assert_eq!(result.statements, 2);
    let error = result.error.unwrap();
    assert!(error.contains("42601") && error.contains("62"));
    let grid = &result.sets[0].1;
    assert_eq!(grid.columns[0].name, grid.columns[1].name);
    assert_eq!(grid.total, Some(52));
    let page = db.page(&grid.source, grid.next.unwrap()).unwrap();
    assert_eq!(page.rows.len(), 2);
    assert_eq!(page.next, None);
    assert!(db.commit(grid, vec![Edit::Delete(0)]).is_err());
    assert!(remote().page(&grid.source, 0).is_err());
    let dir = tempfile::tempdir().unwrap();
    for format in [
        ExportFormat::Csv,
        ExportFormat::Tsv,
        ExportFormat::Json,
        ExportFormat::JsonLines,
    ] {
        let path = dir.path().join(format!("result.{}", format.extension()));
        assert!(
            db.export(&id, 1, format, path.clone())
                .unwrap()
                .contains("52")
        );
        let original = std::fs::read_to_string(&path).unwrap();
        assert!(original.contains(&i64::MAX.to_string()));
        assert!(original.contains(&(i64::MAX - 51).to_string()));
        assert!(db.export(&id, 1, format, path.clone()).is_err());
        assert_eq!(std::fs::read_to_string(path).unwrap(), original);
    }
    db.close();
    assert!(!db.is_connected());
    assert!(db.page(&grid.source, 0).is_err());
}

#[test]
fn engine_positions_count_surrogate_pairs_and_never_cross_jobs() {
    let db = remote();
    let id = db
        .start(format!("列🍎{}", "q".repeat(64)), 1000, false, true)
        .unwrap();
    assert_eq!(report(&db, &id).error_offset, Some(62));
    let other = db.start("short".into(), 1000, false, true).unwrap();
    assert!(report(&db, &other).error_offset.is_none());
    let positions = Positions::from_sql("x🍎中");
    assert_eq!(positions.offset("", 4), Some(4));
    assert_eq!(positions.offset("", 0), None);
    assert_eq!(positions.offset("other", 1), None);
}

#[test]
fn cancel_is_scoped_to_the_originating_session() {
    let db = remote();
    let job = db.start("wait".into(), 5_000, false, false).unwrap();
    assert!(remote().cancel(&job).is_err());
    db.cancel(&job).unwrap();
    assert_eq!(report(&db, &job).error.as_deref(), Some("Cancelled"));
}

#[test]
fn browse_lookahead_preserves_filters_and_binds_original_values_to_session_and_table() {
    let db = remote();
    assert!(db.browse(request()).unwrap().read_only.is_some());
    db.schema().unwrap();
    let mut grid = db.browse(request()).unwrap();
    assert_eq!(grid.next, Some(2));
    let page = db.page(&grid.source, 2).unwrap();
    assert_eq!(page.rows.len(), 2);
    assert!(page.next.is_none());
    grid.rows[0][0] = Value::Null;
    let batch = edits::build_batch(
        &grid,
        db.session,
        vec![
            Edit::Update(0, vec![(0, Value::Integer("7".into()))]),
            Edit::Delete(1),
            Edit::Insert(vec![(0, Value::Integer("8".into()))]),
        ],
    )
    .unwrap();
    assert_eq!(batch.expected_definition, "verified");
    let RowChange::Update { original, values } = &batch.changes[0] else {
        panic!("missing update")
    };
    assert_eq!(original, &[Value::Integer(i64::MAX.to_string())]);
    assert_eq!(values["id"], Value::Integer("7".into()));
    assert!(edits::build_batch(&grid, db.session, vec![Edit::Delete(0); 2]).is_err());
    assert!(edits::build_batch(&grid, db.session, vec![Edit::Delete(2)]).is_err());
    assert!(edits::build_batch(&grid, db.session, vec![Edit::Insert(vec![]); 65]).is_err());
    assert!(edits::build_batch(&grid, remote().session, vec![Edit::Delete(0)]).is_err());
    if let Source::Table(target) = &mut grid.source {
        target.table = "other".into();
    }
    assert!(edits::build_batch(&grid, db.session, vec![Edit::Delete(0)]).is_err());
}

#[test]
fn import_is_bounded_and_its_review_cannot_follow_a_reconnect() {
    let db = remote();
    db.schema().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("batch.jsonl");
    for invalid in [
        "{\"missing\":1}".into(),
        "{\"id\":1,\"id\":2}".into(),
        "{\"id\":1}\n".repeat(65),
    ] {
        std::fs::write(&path, invalid).unwrap();
        assert!(db.preview_import(request(), path.clone()).is_err());
    }
    std::fs::write(&path, "{\"id\":9223372036854775807}").unwrap();
    let preview = db.preview_import(request(), path).unwrap();
    assert!(preview.description.contains("items"));
    assert!(remote().apply(preview).unwrap_err().contains("其他连接"));
}

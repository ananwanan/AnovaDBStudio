use std::{collections::BTreeMap, env};

use anovadbstudio_core::{
    ConnectionConfig, DatabaseConnection, DatabaseError, DatabaseValue, ErrorKind, QueryColumn,
    QueryRequest, QuerySink, SchemaObjectKind,
};
use anovadbstudio_driver_mysql::{
    MySqlConnection,
    ddl::{DdlChange, DdlRequest, TriggerEvent, TriggerValue},
    edit::{EditRequest, RowChange},
};

#[derive(Default)]
struct Output(Vec<Vec<DatabaseValue>>);

impl QuerySink for Output {
    fn begin(&mut self, _: Vec<QueryColumn>) -> Result<(), DatabaseError> {
        Ok(())
    }
    fn row(&mut self, values: Vec<DatabaseValue>) -> Result<(), DatabaseError> {
        self.0.push(values);
        Ok(())
    }
    fn finish(&mut self, _: Option<u64>) -> Result<(), DatabaseError> {
        Ok(())
    }
}

fn query(connection: &mut MySqlConnection, sql: String) -> Output {
    let mut output = Output::default();
    connection
        .query(
            &QueryRequest {
                sql,
                timeout_ms: 5000,
                script: true,
            },
            &mut output,
        )
        .unwrap();
    output
}

fn fixture_variable(name: &str) -> String {
    env::var(name).unwrap_or_else(|_| panic!("Missing trigger fixture variable {name}"))
}

#[test]
#[ignore = "requires a database fixture that permits trigger creation with binary logging"]
fn creates_a_before_insert_trigger_from_a_typed_assignment() {
    let config = ConnectionConfig {
        host: fixture_variable("ANOVADBSTUDIO_MYSQL_HOST"),
        port: env::var("ANOVADBSTUDIO_MYSQL_PORT").map_or(3306, |value| value.parse().unwrap()),
        database: fixture_variable("ANOVADBSTUDIO_MYSQL_DATABASE"),
        username: fixture_variable("ANOVADBSTUDIO_MYSQL_USERNAME"),
        tls: false,
        connect_timeout_ms: 5000,
    };
    let password = fixture_variable("ANOVADBSTUDIO_MYSQL_PASSWORD");
    let mut connection = MySqlConnection::open(&config, Some(&password)).unwrap();
    let suffix = std::process::id();
    let table = format!("anovadbstudio_trigger_table_{suffix}");
    let trigger = format!("anovadbstudio_trigger_{suffix}");

    query(
        &mut connection,
        format!(
            "DROP TABLE IF EXISTS `{table}`; CREATE TABLE `{table}` (id INT PRIMARY KEY, label VARCHAR(40)) ENGINE=InnoDB DEFAULT CHARACTER SET utf8mb4;"
        ),
    );
    let definition = connection
        .definition(&config.database, SchemaObjectKind::Table, &table)
        .unwrap()
        .unwrap();
    connection
        .apply_ddl(
            DdlRequest {
                namespace: config.database.clone(),
                name: table.clone(),
                expected_definition: Some(definition),
                change: DdlChange::CreateTrigger {
                    trigger_name: trigger.clone(),
                    event: TriggerEvent::BeforeInsert,
                    column: "label".into(),
                    value: TriggerValue::Text("用户's data".into()),
                },
            },
            true,
        )
        .unwrap();
    let output = query(
        &mut connection,
        format!("INSERT INTO `{table}` (id) VALUES (1); SELECT label FROM `{table}`;"),
    );
    assert_eq!(output.0[0][0], DatabaseValue::Text("用户's data".into()));
    let trigger_ddl = connection
        .definition(&config.database, SchemaObjectKind::Trigger, &trigger)
        .unwrap()
        .unwrap();
    assert!(trigger_ddl.contains("BEFORE INSERT"));

    // A visible trigger must still prevent grid writes, even with a valid direct grant.
    let expected_definition = connection
        .definition(&config.database, SchemaObjectKind::Table, &table)
        .unwrap()
        .unwrap();
    let error = connection
        .apply_edits(EditRequest {
            namespace: config.database.clone(),
            table: table.clone(),
            expected_definition,
            changes: vec![RowChange::Insert {
                values: BTreeMap::from([("id".into(), DatabaseValue::Integer("2".into()))]),
            }],
        })
        .unwrap_err();
    assert_eq!(error.kind, ErrorKind::InvalidArgument);
    assert_eq!(
        error.message,
        "Grid writes require a table without triggers"
    );
    let output = query(
        &mut connection,
        format!("SELECT label FROM `{table}` ORDER BY id"),
    );
    assert_eq!(
        output.0,
        vec![vec![DatabaseValue::Text("用户's data".into())]]
    );
    query(&mut connection, format!("DROP TABLE `{table}`;"));
}

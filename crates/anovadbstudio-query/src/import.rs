//! Bounded named-record decoding for atomic remote insert batches.
use std::{collections::BTreeMap, fmt, io::Read};

use anovadbstudio_core::{DatabaseError, DatabaseValue, Dialect, MAX_CELL_BYTES};
use serde::{
    Deserialize, Deserializer,
    de::{self, MapAccess, Visitor},
};
use serde_json::value::RawValue;

pub const MAX_IMPORT_BYTES: usize = 1024 * 1024;
pub const MAX_IMPORT_ROWS: usize = 64;
const MAX_COLUMNS: usize = 256;

pub type Row = BTreeMap<String, DatabaseValue>;

struct NamedRow<const FILE: bool>(BTreeMap<String, Box<RawValue>>);

impl<'de, const FILE: bool> Deserialize<'de> for NamedRow<FILE> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct NamedVisitor<const FILE: bool>;

        impl<'de, const FILE: bool> Visitor<'de> for NamedVisitor<FILE> {
            type Value = NamedRow<FILE>;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("a non-empty JSON object with unique named fields")
            }

            fn visit_map<M: MapAccess<'de>>(self, mut map: M) -> Result<Self::Value, M::Error> {
                let mut fields = BTreeMap::new();
                while let Some((name, value)) = map.next_entry::<String, Box<RawValue>>()? {
                    // Remote JSONL is capped at 256 fields. A single grid
                    // insert is checked against the actual table's columns.
                    if FILE && (fields.len() == MAX_COLUMNS || !valid_column(&name)) {
                        return Err(de::Error::custom("invalid field name or too many fields"));
                    }
                    if fields.len() == 2048 {
                        return Err(de::Error::custom("too many grid fields"));
                    }
                    if fields.insert(name, value).is_some() {
                        return Err(de::Error::custom("duplicate field name"));
                    }
                }
                if fields.is_empty() {
                    return Err(de::Error::custom("empty row"));
                }
                Ok(NamedRow(fields))
            }
        }

        deserializer.deserialize_map(NamedVisitor::<FILE>)
    }
}

pub fn valid_column(name: &str) -> bool {
    !name.is_empty() && name.len() <= 1024 && !name.contains('\0')
}

/// Decode one named object without rounding numbers or accepting duplicate
/// fields. The native row editor accepts multi-line JSON and must validate
/// field names against the selected table before staging the insert.
pub fn parse_fields(json: &str) -> Result<BTreeMap<String, Box<RawValue>>, DatabaseError> {
    if json.len() > MAX_IMPORT_BYTES {
        return Err(DatabaseError::limit("JSON record exceeds 1 MiB"));
    }
    serde_json::from_str::<NamedRow<false>>(json)
        .map(|row| row.0)
        .map_err(|_| DatabaseError::invalid("Expected 1–2048 unique fields"))
}

pub fn parse(source: impl Read, dialect: Dialect) -> Result<Vec<Row>, DatabaseError> {
    let mut input = Vec::new();
    source
        .take((MAX_IMPORT_BYTES + 1) as u64)
        .read_to_end(&mut input)
        .map_err(|_| DatabaseError::invalid("Could not read the selected JSON Lines file"))?;
    if input.len() > MAX_IMPORT_BYTES {
        return Err(DatabaseError::limit("JSON Lines file exceeds 1 MiB"));
    }
    let text = std::str::from_utf8(&input)
        .map_err(|_| DatabaseError::invalid("JSON Lines requires UTF-8 input"))?;
    let mut rows = Vec::new();
    for (index, line) in text
        .strip_prefix('\u{feff}')
        .unwrap_or(text)
        .lines()
        .enumerate()
    {
        if line.trim().is_empty() {
            continue;
        }
        if rows.len() == MAX_IMPORT_ROWS {
            return Err(DatabaseError::limit(
                "Remote import requires 1–64 rows in one batch",
            ));
        }
        let line_number = index + 1;
        let NamedRow(fields) = serde_json::from_str::<NamedRow<true>>(line).map_err(|_| {
            DatabaseError::invalid(format!(
                "JSON Lines line {line_number} is not a valid named record"
            ))
        })?;
        let row = fields
            .into_iter()
            .map(|(name, raw)| {
                parse_value(raw.get(), dialect)
                    .map(|value| (name, value))
                    .ok_or_else(|| {
                        DatabaseError::invalid(format!(
                            "JSON Lines line {line_number} has an invalid or out-of-range value"
                        ))
                    })
            })
            .collect::<Result<Row, _>>()?;
        rows.push(row);
    }
    if rows.is_empty() {
        return Err(DatabaseError::invalid(
            "JSON Lines file contains no data rows",
        ));
    }
    Ok(rows)
}

fn parse_value(raw: &str, dialect: Dialect) -> Option<DatabaseValue> {
    let mysql = matches!(dialect, Dialect::MySql | Dialect::MariaDb);
    let value = match raw.as_bytes().first()? {
        b'n' => DatabaseValue::Null,
        b't' => DatabaseValue::Boolean(true),
        b'f' => DatabaseValue::Boolean(false),
        b'"' => DatabaseValue::Text(serde_json::from_str(raw).ok()?),
        b'{' => serde_json::from_str(raw).ok()?,
        b'-' | b'0'..=b'9' if raw.contains(['.', 'e', 'E']) => DatabaseValue::Real(raw.to_owned()),
        b'-' | b'0'..=b'9' if raw.parse::<i64>().is_ok() => DatabaseValue::Integer(raw.to_owned()),
        b'0'..=b'9' if mysql && raw.parse::<u64>().is_ok() => {
            DatabaseValue::UnsignedInteger(raw.to_owned())
        }
        _ => return None,
    };
    let acceptable = match &value {
        DatabaseValue::Null | DatabaseValue::Boolean(_) => true,
        DatabaseValue::Integer(value) => value.len() <= 20 && value.parse::<i64>().is_ok(),
        DatabaseValue::UnsignedInteger(value) => {
            mysql && value.len() <= 20 && value.parse::<u64>().is_ok()
        }
        DatabaseValue::Real(value) => {
            value.len() <= 128 && value.parse::<f64>().is_ok_and(f64::is_finite)
        }
        DatabaseValue::Decimal(value) => valid_decimal(value),
        DatabaseValue::Binary(value) => {
            value.len() <= MAX_CELL_BYTES * 2
                && value.len().is_multiple_of(2)
                && value.bytes().all(|byte| byte.is_ascii_hexdigit())
        }
        DatabaseValue::Text(value) | DatabaseValue::EngineText(value) => {
            value.len() <= MAX_CELL_BYTES && !value.contains('\0')
        }
        DatabaseValue::Opaque(_) => false,
    };
    acceptable.then_some(value)
}

fn valid_decimal(value: &str) -> bool {
    if value.len() > 67 {
        return false;
    }
    let body = value.trim_start_matches(['-', '+']);
    if body.len() + 1 < value.len() {
        return false;
    }
    let (integer, fraction) = body.split_once('.').unwrap_or((body, ""));
    !(integer.is_empty() && fraction.is_empty())
        && integer
            .bytes()
            .chain(fraction.bytes())
            .all(|byte| byte.is_ascii_digit())
}

pub fn check_batch(rows: &[Row], expected_definition: &str) -> Result<(), DatabaseError> {
    let estimated_bytes = rows.iter().flat_map(|row| row.iter()).fold(
        expected_definition.len(),
        |size, (name, value)| {
            let contents = match value {
                DatabaseValue::Null | DatabaseValue::Boolean(_) => 0,
                DatabaseValue::Integer(value)
                | DatabaseValue::UnsignedInteger(value)
                | DatabaseValue::Decimal(value)
                | DatabaseValue::Real(value)
                | DatabaseValue::Binary(value)
                | DatabaseValue::Text(value)
                | DatabaseValue::EngineText(value)
                | DatabaseValue::Opaque(value) => value.len(),
            };
            size + 32 + name.len() + contents
        },
    );
    if estimated_bytes > MAX_IMPORT_BYTES {
        return Err(DatabaseError::limit(
            "Prepared remote edit batch exceeds 1 MiB",
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::*;

    #[test]
    fn preserves_multiline_insert_values_and_rejects_duplicate_names() {
        let fields =
            parse_fields("{\n \"id\": 18446744073709551615,\n \"value\": null\n}").unwrap();
        assert_eq!(fields["id"].get(), "18446744073709551615");
        assert_eq!(fields["value"].get(), "null");
        assert!(parse_fields(r#"{"id":1,"\u0069d":2}"#).is_err());
        assert!(parse_fields(r#"{}"#).is_err());
        let wide = serde_json::to_string(
            &(0..=MAX_COLUMNS)
                .map(|index| (format!("c{index}"), 1))
                .collect::<BTreeMap<_, _>>(),
        )
        .unwrap();
        assert_eq!(parse_fields(&wide).unwrap().len(), MAX_COLUMNS + 1);
        assert!(parse(wide.as_bytes(), Dialect::MySql).is_err());
    }

    #[test]
    fn preserves_signed_and_unsigned_integers_without_float_conversion() {
        let text = r#"{"low":-9223372036854775808,"high":9223372036854775807,"unsigned":18446744073709551615,"exact":{"type":"decimal","value":"12345678901234567890.00001"}}"#;
        let rows = parse(Cursor::new(text), Dialect::MySql).unwrap();
        assert_eq!(rows[0]["low"], DatabaseValue::Integer(i64::MIN.to_string()));
        assert_eq!(
            rows[0]["high"],
            DatabaseValue::Integer(i64::MAX.to_string())
        );
        assert_eq!(
            rows[0]["unsigned"],
            DatabaseValue::UnsignedInteger(u64::MAX.to_string())
        );
        assert_eq!(
            rows[0]["exact"],
            DatabaseValue::Decimal("12345678901234567890.00001".to_owned())
        );
        assert!(parse(Cursor::new(text), Dialect::PostgreSql).is_err());
        let pg = parse(
            Cursor::new(r#"{"id":9223372036854775807}"#),
            Dialect::PostgreSql,
        )
        .unwrap();
        assert_eq!(pg[0]["id"], DatabaseValue::Integer(i64::MAX.to_string()));
    }

    #[test]
    fn bounds_the_prepared_request_and_raw_file_independently() {
        let rows = parse(Cursor::new(r#"{"id":1}"#), Dialect::PostgreSql).unwrap();
        assert!(check_batch(&rows, "definition").is_ok());
        assert!(check_batch(&rows, &"x".repeat(MAX_IMPORT_BYTES)).is_err());
        let raw = vec![b' '; MAX_IMPORT_BYTES + 1];
        assert!(parse(Cursor::new(raw), Dialect::PostgreSql).is_err());
    }

    #[test]
    fn rejects_duplicate_columns_out_of_range_values_and_excess_rows() {
        for row in [
            r#"{"id":1,"id":2}"#,
            r#"{"id":-9223372036854775809}"#,
            r#"{"id":18446744073709551616}"#,
            r#"{"id":{"type":"integer","value":"18446744073709551615"}}"#,
            r#"{"id":{"type":"binary","value":"x0"}}"#,
            r#"{"id":{"type":"opaque","value":"01"}}"#,
            r#"{"id":{"type":"decimal","value":"1..2"}}"#,
        ] {
            assert!(parse(Cursor::new(row), Dialect::MariaDb).is_err(), "{row}");
        }
        let too_many = "{\"id\":1}\n".repeat(MAX_IMPORT_ROWS + 1);
        assert!(parse(Cursor::new(too_many), Dialect::MySql).is_err());
    }
}

//! Compare only metadata present in the two snapshots.

use anovadbstudio_core::{SchemaObject, SchemaObjectKind as Kind, SchemaSnapshot};
use std::{collections::BTreeMap, fmt::Write as _};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Difference {
    Relation,
    OnlySource,
    OnlyTarget,
    Modified,
    Unchanged,
}

pub(super) struct Entry {
    pub left: Option<usize>,
    pub right: Option<usize>,
    pub difference: Difference,
    pub title: String,
    pub kind: String,
    pub search: String,
    pub summary: String,
}

pub(super) fn name(object: &SchemaObject) -> String {
    format!("{}.{}", object.namespace, object.name)
}

fn entry(
    left: Option<(usize, &SchemaObject)>,
    right: Option<(usize, &SchemaObject)>,
    comparing: bool,
) -> Option<Entry> {
    let (_, object) = left.or(right)?;
    let (difference, summary) = match (left, right) {
        _ if !comparing => (Difference::Relation, String::new()),
        (Some((_, source)), Some((_, target))) => compare(source, target),
        (Some(_), None) => (Difference::OnlySource, "仅存在于来源连接".into()),
        _ => (Difference::OnlyTarget, "仅存在于目标连接".into()),
    };
    let title = name(object);
    let kind = if comparing {
        format!("{:?}", object.kind)
    } else {
        format!(
            "{} 列  ·  {} 外键",
            object.columns.len(),
            object.foreign_keys.len()
        )
    };
    let mut search = format!("{title}\n{kind}");
    for (_, item) in left.into_iter().chain(right) {
        if let Some(parent) = item.parent.as_ref() {
            let _ = write!(search, "\n{parent}");
        }
        for column in &item.columns {
            let _ = write!(search, "\n{}", column.name);
        }
    }
    Some(Entry {
        left: left.map(|(i, _)| i),
        right: right.map(|(i, _)| i),
        title,
        kind,
        difference,
        search: search.to_lowercase(),
        summary,
    })
}

// Keys have already matched on namespace, name, parent and kind. Compare the
// remaining fields separately so changes are visible without reading two DDLs.
fn compare(a: &SchemaObject, b: &SchemaObject) -> (Difference, String) {
    let mut parts = Vec::new();
    if a.definition != b.definition {
        parts.push("对象定义".into());
    }
    if a.attributes != b.attributes {
        parts.push("对象属性".into());
    }
    if a.foreign_keys.len() != b.foreign_keys.len()
        || a.foreign_keys
            .iter()
            .zip(&b.foreign_keys)
            .any(|(left, right)| {
                left.name != right.name
                    || left.target_table != right.target_table
                    || (left.target_namespace != right.target_namespace
                        && (left.target_namespace != a.namespace
                            || right.target_namespace != b.namespace))
                    || left.source_columns != right.source_columns
                    || left.target_columns != right.target_columns
            })
    {
        parts.push("外键".into());
    }
    if a.columns.len() != b.columns.len()
        || a.columns.iter().zip(&b.columns).any(|(left, right)| {
            left.name != right.name
                || left.type_name != right.type_name
                || left.nullable != right.nullable
                || left.default_sql != right.default_sql
                || left.primary_key_position != right.primary_key_position
        })
    {
        let target: BTreeMap<_, _> = b.columns.iter().map(|c| (&c.name, c)).collect();
        let mut new = 0;
        let mut changed = 0;
        for col in &a.columns {
            match target.get(&col.name) {
                None => new += 1,
                Some(other)
                    if col.type_name != other.type_name
                        || col.nullable != other.nullable
                        || col.default_sql != other.default_sql
                        || col.primary_key_position != other.primary_key_position =>
                {
                    changed += 1
                }
                _ => {}
            }
        }
        let removed = b.columns.len().saturating_sub(a.columns.len() - new);
        if new + removed + changed == 0 {
            parts.push("列顺序".into());
        } else {
            parts.push(format!(
                "仅来源 {new} 列 · 仅目标 {removed} 列 · 变更 {changed} 列"
            ));
        }
    }
    if parts.is_empty() {
        (Difference::Unchanged, "已加载的元数据一致".into())
    } else {
        (
            Difference::Modified,
            format!("差异    {}", parts.join("  /  ")),
        )
    }
}

pub(super) fn entries(
    source: &SchemaSnapshot,
    target: Option<&SchemaSnapshot>,
    scopes: [Option<&str>; 2],
    sqlite: bool,
) -> Vec<Entry> {
    let Some(target) = target else {
        return source
            .objects
            .iter()
            .enumerate()
            .filter(|(_, object)| {
                object.kind == Kind::Table && scopes[0].is_none_or(|ns| object.namespace == ns)
            })
            .filter_map(|item| entry(Some(item), None, false))
            .collect();
    };
    // Keep separate name components and retain duplicates (e.g. overloaded routines).
    let mut pairs = BTreeMap::new();
    for (side, schema) in [source, target].into_iter().enumerate() {
        for (i, object) in schema.objects.iter().enumerate() {
            if scopes[side].is_some_and(|ns| object.namespace != ns) {
                continue;
            }
            let normalize = |s: &str| {
                if sqlite {
                    s.to_ascii_lowercase()
                } else {
                    s.to_owned()
                }
            };
            let key = (
                if scopes.iter().all(Option::is_some) {
                    ""
                } else {
                    &object.namespace
                },
                object.kind as u8,
                object.parent.as_deref().map(normalize),
                normalize(&object.name),
            );
            let pair = pairs.entry(key).or_insert_with(|| [Vec::new(), Vec::new()]);
            pair[side].push((i, object));
        }
    }
    let mut result = Vec::new();
    for [a, b] in pairs.into_values() {
        for i in 0..a.len().max(b.len()) {
            result.extend(entry(a.get(i).copied(), b.get(i).copied(), true));
        }
    }
    result
}

pub(super) fn describe(object: &SchemaObject) -> String {
    let mut text = format!("{:?}  {}\n", object.kind, name(object));
    if let Some(parent) = &object.parent {
        let _ = writeln!(text, "所属对象  {parent}");
    }
    for (i, column) in object.columns.iter().enumerate() {
        let _ = write!(
            text,
            "\n{:>2}   {}   {}",
            i + 1,
            column.name,
            column.type_name
        );
        if let Some(pk) = column.primary_key_position {
            let _ = write!(text, "   PK {pk}");
        }
        if !column.nullable {
            text.push_str("   NOT NULL");
        }
        if let Some(default) = &column.default_sql {
            let _ = write!(text, "   DEFAULT {default}");
        }
    }
    for fk in &object.foreign_keys {
        let columns = if fk.target_columns.is_empty() {
            "主键".into()
        } else {
            fk.target_columns.join(", ")
        };
        let _ = write!(
            text,
            "\n\n{}   ({}) → {}.{} ({columns})",
            fk.name,
            fk.source_columns.join(", "),
            fk.target_namespace,
            fk.target_table
        );
    }
    for (name, value) in &object.attributes {
        let _ = write!(text, "\n{name}  =  {value}");
    }
    if let Some(ddl) = &object.definition {
        let _ = write!(text, "\n\n{ddl}");
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    fn snapshot() -> SchemaSnapshot {
        let objects = ["A", "B", "B", "C"]
            .into_iter()
            .map(|name| SchemaObject {
                namespace: "main".into(),
                name: name.into(),
                kind: Kind::Index,
                parent: Some("t".into()),
                definition: None,
                columns: vec![],
                foreign_keys: vec![],
                attributes: BTreeMap::new(),
            })
            .collect();
        SchemaSnapshot {
            namespaces: vec!["main".into()],
            objects,
        }
    }

    #[test]
    fn compare_preserves_duplicate_objects_and_detects_attribute_and_parent_changes() {
        let a = snapshot();
        let mut b = a.clone();
        b.objects[0]
            .attributes
            .insert("unique".into(), "true".into());
        b.objects[3].parent = Some("u".into());
        let list = entries(&a, Some(&b), [None, None], false);
        assert!(list.iter().any(|e| e.summary.contains("对象属性")));
        assert_eq!(list.len(), 5);
        let count = |state| list.iter().filter(|e| e.difference == state).count();
        assert_eq!(count(Difference::Unchanged), 2);
        assert_eq!(count(Difference::Modified), 1);
        assert_eq!(count(Difference::OnlySource), 1);
        assert_eq!(count(Difference::OnlyTarget), 1);
    }

    #[test]
    fn explicit_namespace_pairs_compare_objects_without_rewriting_sql() {
        let a = snapshot();
        let mut b = a.clone();
        for object in &mut b.objects {
            object.namespace = "other".into();
        }
        b.objects[3].definition = Some("example".into());
        let compared = entries(&a, Some(&b), [Some("main"), Some("other")], false);
        assert_eq!(compared.len(), 4);
        assert_eq!(
            compared
                .iter()
                .filter(|e| e.difference == Difference::Modified)
                .count(),
            1
        );
        assert_eq!(entries(&a, Some(&b), [None, None], false).len(), 8);
    }
}

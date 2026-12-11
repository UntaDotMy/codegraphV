//! `cargo xtask compare-index BASE NEW`: diff two index databases — nodes, edges and unresolved
//! references as multisets. Node ids are content hashes, so rows compare directly; `updated_at`
//! and row ids are left out. A port of `scripts/bench/compare_index.py`.

use std::path::Path;

/// Distinct rows listed each way per table unless asked otherwise.
pub const DEFAULT_SHOW: usize = 5;

/// The compared tables and their columns, as the script lists them.
pub(crate) const TABLES: [(&str, &str); 3] = [
    (
        "nodes",
        "id, kind, name, qualified_name, file_path, language, start_line, end_line, start_column, end_column, \
         docstring, signature, visibility, is_exported, is_async, is_static, is_abstract, decorators, \
         type_parameters, return_type",
    ),
    ("edges", "source, target, kind, metadata, line, col, provenance"),
    (
        "unresolved_refs",
        "from_node_id, reference_name, reference_kind, line, col, candidates, file_path, language, status",
    ),
];

/// One column value. The index stores only integers, text and nulls in the compared columns;
/// a real or a blob is refused, because Python compares `1` and `1.0` as the same row and this
/// port does not reproduce that.
#[derive(Clone, PartialEq, Eq, Hash)]
enum Cell {
    Null,
    Int(i64),
    Text(String),
}

impl Cell {
    /// Python's `repr()` of the value as `sqlite3` returns it.
    fn repr(&self) -> String {
        match self {
            Cell::Null => "None".into(),
            Cell::Int(n) => n.to_string(),
            Cell::Text(s) => crate::check_names::py_repr(s),
        }
    }
}

type Row = Vec<Cell>;

/// Every row of `columns` in `table`, in the order SQLite returns them.
fn rows(db: &Path, table: &str, columns: &str) -> Result<Vec<Row>, String> {
    let where_ = |e: rusqlite::Error| format!("{} ({table}): {e}", db.display());
    let connection =
        rusqlite::Connection::open_with_flags(db, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
            .map_err(where_)?;
    let mut statement = connection
        .prepare(&format!("SELECT {columns} FROM {table}"))
        .map_err(where_)?;
    let width = statement.column_count();
    let mut out = Vec::new();
    let mut cursor = statement.query([]).map_err(where_)?;
    while let Some(row) = cursor.next().map_err(where_)? {
        let mut cells = Vec::with_capacity(width);
        for i in 0..width {
            cells.push(match row.get_ref(i).map_err(where_)? {
                rusqlite::types::ValueRef::Null => Cell::Null,
                rusqlite::types::ValueRef::Integer(n) => Cell::Int(n),
                rusqlite::types::ValueRef::Text(t) => {
                    Cell::Text(String::from_utf8(t.to_vec()).map_err(|e| {
                        format!("{} ({table}): text that is not UTF-8 ({e})", db.display())
                    })?)
                }
                rusqlite::types::ValueRef::Real(_) => {
                    return Err(format!(
                        "{} ({table}): holds a real value, which this check does not compare",
                        db.display()
                    ))
                }
                rusqlite::types::ValueRef::Blob(_) => {
                    return Err(format!(
                        "{} ({table}): holds a blob value, which this check does not compare",
                        db.display()
                    ))
                }
            });
        }
        out.push(cells);
    }
    Ok(out)
}

/// `Counter(a) - Counter(b)`: each row of `a` more often than in `b`, with how many more, in the
/// order of its first occurrence in `a`.
fn minus(a: &[Row], b: &[Row]) -> Vec<(Row, usize)> {
    use std::collections::HashMap;
    let mut counts: HashMap<&Row, isize> = HashMap::new();
    let mut order: Vec<&Row> = Vec::new();
    for row in a {
        let n = counts.entry(row).or_insert(0);
        if *n == 0 {
            order.push(row);
        }
        *n += 1;
    }
    for row in b {
        if let Some(n) = counts.get_mut(row) {
            *n -= 1;
        }
    }
    order
        .into_iter()
        .filter_map(|row| {
            let n = counts[row];
            (n > 0).then(|| (row.clone(), n as usize))
        })
        .collect()
}

fn repr_row(row: &Row) -> String {
    let cells: Vec<String> = row.iter().map(Cell::repr).collect();
    format!("({})", cells.join(", "))
}

/// The report of `base` against `new`, showing at most `show` distinct rows each way per table,
/// and whether the two are identical. A database or table that cannot be read is an error.
pub fn report(base: &Path, new: &Path, show: usize) -> Result<(String, bool), String> {
    report_tables(base, new, show, &TABLES)
}

/// [`report`] over `tables` (name and compared columns) instead of the three it compares.
pub fn report_tables(
    base: &Path,
    new: &Path,
    show: usize,
    tables: &[(&str, &str)],
) -> Result<(String, bool), String> {
    let mut text = String::new();
    let mut same = true;
    for &(table, columns) in tables {
        let a = rows(base, table, columns)?;
        let b = rows(new, table, columns)?;
        let missing = minus(&a, &b);
        let extra = minus(&b, &a);
        let count = |d: &[(Row, usize)]| d.iter().map(|(_, n)| n).sum::<usize>();
        let (n_missing, n_extra) = (count(&missing), count(&extra));
        text += &format!(
            "{table}: base {}, new {}, missing {n_missing}, extra {n_extra}\n",
            a.len(),
            b.len()
        );
        for (label, rows) in [("-", &missing), ("+", &extra)] {
            for (row, _) in rows.iter().take(show) {
                text += &format!("  {label} {}\n", repr_row(row));
            }
        }
        same &= n_missing == 0 && n_extra == 0;
    }
    text += if same { "IDENTICAL\n" } else { "DIFFERENT\n" };
    Ok((text, same))
}

/// A row only one database holds: its table, `-` (only in the base) or `+` (only in the new one),
/// the row as [`report_tables`] prints it, and how many times.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiffRow {
    pub table: String,
    pub sign: char,
    pub row: String,
    pub count: usize,
}

/// Every row of `tables` that `base` and `new` do not share — all of them, where [`report_tables`]
/// shows a few.
pub fn diff_tables(base: &Path, new: &Path, tables: &[(&str, &str)]) -> Result<Vec<DiffRow>, String> {
    let mut out = Vec::new();
    for &(table, columns) in tables {
        let a = rows(base, table, columns)?;
        let b = rows(new, table, columns)?;
        for (sign, only) in [('-', minus(&a, &b)), ('+', minus(&b, &a))] {
            out.extend(only.into_iter().map(|(row, count)| DiffRow {
                table: table.to_string(),
                sign,
                row: repr_row(&row),
                count,
            }));
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::Connection;

    /// A database with the compared tables, every column untyped, holding `nodes` rows of
    /// (id, name, start_line) with the other columns null.
    fn db(
        dir: &Path,
        file: &str,
        nodes: &[(&str, Option<&str>, Option<i64>)],
    ) -> std::path::PathBuf {
        let path = dir.join(file);
        let c = Connection::open(&path).unwrap();
        for (table, columns) in TABLES {
            c.execute(&format!("CREATE TABLE {table} ({columns})"), [])
                .unwrap();
        }
        for (id, name, line) in nodes {
            c.execute(
                "INSERT INTO nodes (id, name, start_line) VALUES (?1, ?2, ?3)",
                rusqlite::params![id, name, line],
            )
            .unwrap();
        }
        path
    }

    /// A nodes row as Python prints the tuple: id, kind, name, qualified_name, file_path,
    /// language, start_line, then 13 more columns, all null here.
    fn row(id: &str, name: &str, line: &str) -> String {
        format!(
            "({id}, None, {name}, None, None, None, {line}, {})",
            vec!["None"; 13].join(", ")
        )
    }

    #[test]
    fn the_same_rows_in_another_order_are_identical() {
        let dir = tempfile::tempdir().unwrap();
        let a = db(
            dir.path(),
            "a.db",
            &[("x", Some("f"), Some(1)), ("y", None, None)],
        );
        let b = db(
            dir.path(),
            "b.db",
            &[("y", None, None), ("x", Some("f"), Some(1))],
        );
        let (text, same) = report(&a, &b, 5).unwrap();
        assert!(same);
        assert_eq!(
            text,
            "nodes: base 2, new 2, missing 0, extra 0\nedges: base 0, new 0, missing 0, extra 0\n\
             unresolved_refs: base 0, new 0, missing 0, extra 0\nIDENTICAL\n"
        );
    }

    #[test]
    fn rows_are_a_multiset_and_each_way_is_listed_in_its_own_databases_order() {
        let dir = tempfile::tempdir().unwrap();
        let a = db(
            dir.path(),
            "a.db",
            &[
                ("dup", None, Some(1)),
                ("dup", None, Some(1)),
                ("gone", Some("it's é"), Some(7)),
                ("kept", None, None),
            ],
        );
        let b = db(
            dir.path(),
            "b.db",
            &[
                ("kept", None, None),
                ("new", Some("n"), Some(-2)),
                ("dup", None, Some(1)),
            ],
        );
        let (text, same) = report(&a, &b, 5).unwrap();
        assert!(!same);
        let expected = format!(
            "nodes: base 4, new 3, missing 2, extra 1\n  - {}\n  - {}\n  + {}\n",
            row("'dup'", "None", "1"),
            row("'gone'", "\"it's é\"", "7"),
            row("'new'", "'n'", "-2"),
        );
        assert!(text.starts_with(&expected), "{text}");
        assert!(text.ends_with("DIFFERENT\n"), "{text}");
    }

    #[test]
    fn show_limits_the_distinct_rows_listed_not_the_counts() {
        let dir = tempfile::tempdir().unwrap();
        let rows: Vec<(String, Option<&str>, Option<i64>)> =
            (0..7).map(|i| (format!("n{i}"), None, Some(i))).collect();
        let refs: Vec<(&str, Option<&str>, Option<i64>)> = rows
            .iter()
            .map(|(id, n, l)| (id.as_str(), *n, *l))
            .collect();
        let a = db(dir.path(), "a.db", &refs);
        let b = db(dir.path(), "b.db", &[]);
        let (text, _) = report(&a, &b, 3).unwrap();
        let listed: Vec<&str> = text.lines().filter(|l| l.starts_with("  - ")).collect();
        assert_eq!(listed.len(), 3);
        assert!(listed[0].starts_with("  - ('n0',"), "{text}");
        assert!(text.starts_with("nodes: base 7, new 0, missing 7, extra 0\n"));
        let (text, _) = report(&a, &b, 0).unwrap();
        assert!(!text.contains("  - "));
    }

    #[test]
    fn a_value_this_port_cannot_compare_like_python_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let a = db(dir.path(), "a.db", &[]);
        Connection::open(&a)
            .unwrap()
            .execute("INSERT INTO edges (line) VALUES (1.5)", [])
            .unwrap();
        let error = report(&a, &a, 5).unwrap_err();
        assert!(error.contains("edges") && error.contains("real"), "{error}");
    }

    #[test]
    fn a_missing_database_or_table_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let a = db(dir.path(), "a.db", &[]);
        assert!(report(&a, &dir.path().join("absent.db"), 5).is_err());
        Connection::open(&a)
            .unwrap()
            .execute("DROP TABLE edges", [])
            .unwrap();
        assert!(report(&a, &a, 5).is_err());
    }
}

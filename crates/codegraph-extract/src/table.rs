//! The table of a file whose calls are settled by types, handed from extraction to the resolution that asks it next, so that neither parses a file again.

use crate::{pyast, pyshape, shape, tsast};
use std::collections::{BTreeSet, HashMap};

/// A file's table, by the language it is in.
pub enum Table {
    Script(tsast::Ast),
    Python(pyast::Ast),
}

impl Table {
    /// The memory it holds, in bytes.
    fn weight(&self) -> usize {
        match self {
            Table::Script(ast) => ast.weight(),
            Table::Python(ast) => ast.weight(),
        }
    }

    /// The names the file declares and what their types are read from, as rows of two hashes (see [`shape::rows`]).
    pub fn shape(&self) -> Vec<u8> {
        match self {
            Table::Script(ast) => shape::rows(ast),
            Table::Python(ast) => pyshape::rows(ast),
        }
    }
}

/// The tables that extraction made, by file. Of more than there is room for the smallest go: the largest take the longest to parse, with everyone else waiting for them.
#[derive(Default)]
pub struct KeptTables {
    kept: HashMap<String, Table>,
    by_weight: BTreeSet<(usize, String)>,
    weight: usize,
}

impl KeptTables {
    /// The memory they may take, in bytes.
    const LIMIT: usize = 64 << 20;

    /// Keep a file's table. @param path: the file; @param table: its table.
    pub fn keep(&mut self, path: &str, table: Table) {
        let weight = table.weight();
        if let Some(older) = self.kept.insert(path.to_string(), table) {
            self.by_weight.remove(&(older.weight(), path.to_string()));
            self.weight -= older.weight();
        }
        self.by_weight.insert((weight, path.to_string()));
        self.weight += weight;
        while self.weight > Self::LIMIT {
            let Some((lightest, path)) = self.by_weight.pop_first() else { break };
            self.kept.remove(&path);
            self.weight -= lightest;
        }
    }

    /// The scripts' tables and those of the Python files, by file.
    pub fn into_parts(self) -> (HashMap<String, tsast::Ast>, HashMap<String, pyast::Ast>) {
        let (mut scripts, mut python) = (HashMap::new(), HashMap::new());
        for (path, table) in self.kept {
            match table {
                Table::Script(ast) => drop(scripts.insert(path, ast)),
                Table::Python(ast) => drop(python.insert(path, ast)),
            }
        }
        (scripts, python)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn of_too_many_tables_the_smallest_go() {
        // @param bytes: how long its first line is.
        let script = |bytes: usize| Table::Script(tsast::read("javascript", &format!("// {}\nf();", "x".repeat(bytes))).unwrap());
        // @param bytes: how long its first line is.
        let python = |bytes: usize| Table::Python(pyast::read(&format!("# {}\nf()", "x".repeat(bytes))).unwrap());
        let mut tables = KeptTables::default();
        for (path, table) in [("small", script(1 << 20)), ("large", script(30 << 20)), ("middle", python(20 << 20)), ("other", script(10 << 20)), ("large", python(31 << 20)), ("last", script(5 << 20))] {
            tables.keep(path, table);
        }
        assert!(tables.weight <= KeptTables::LIMIT);
        let (scripts, python) = tables.into_parts();
        assert_eq!(scripts.into_keys().collect::<Vec<_>>(), ["other"]);
        let mut kept: Vec<String> = python.into_keys().collect();
        kept.sort();
        assert_eq!(kept, ["large", "middle"]);
    }
}

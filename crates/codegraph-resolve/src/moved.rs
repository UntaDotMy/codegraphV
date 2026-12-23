//! Which references a sync has to ask again when names it changed are declared another way: the names that moved are followed through the declarations that name them until no more do, and every function that names one of them is asked (`docs/design/type-aware-sync.md`).
//! A script takes the type of a name only from the modules it imports, so there the names are followed only through files that import, over any number of others, one that the sync touched.

use crate::ctx::Ctx;
use crate::{py_types, ts_types};
use codegraph_extract::declared::{is_script, mentions, Declared, Names};
use codegraph_extract::shape::hash_of;
use codegraph_types::Language;
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};

/// What a module gives whoever does not name what they take.
const DEFAULT: &str = "default";

/// A file of the project and its language.
type File = (String, Language);

/// The scripts whose types can come from a file that the sync touched, or nothing where any can.
pub type Reach = Option<HashSet<String>>;

/// The files that name something that moved, each with what of it reads that.
pub struct Readers {
    files: HashMap<String, Reader>,
    /// The names the sync found declared another way.
    moved: Names,
    /// Those, and the names whose types are read from them.
    names: Names,
}

/// What of a file reads what.
struct Reader {
    declared: Declared,
    /// Whether the names whose types follow from those that moved count in it.
    is_reached: bool,
    /// The lines of the statements that name one, for a script and a Python file.
    statements: Option<Vec<(u32, u32)>>,
}

/// How a file names something that moved.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Naming {
    No,
    /// By a name that moved itself, in a script that takes no type from what the sync touched.
    Apart,
    Yes,
}

impl Readers {
    /// Follow the names that moved. @param ctx: the resolver's view; @param files: the project's files; @param moved: the hashes of the names; @param reach: the scripts whose types can have moved.
    pub fn new(ctx: &Ctx, files: Vec<File>, moved: &Names, reach: &Reach) -> Readers {
        let mut waiting = files;
        let mut readers = Readers { files: HashMap::new(), moved: moved.clone(), names: moved.clone() };
        readers.moved.remove(&hash_of(DEFAULT));
        let mut fresh = moved.clone();
        let (scripts, python) = (ts_types::Declarations::new(ctx), py_types::Declarations::new(ctx));
        let mut is_first = true;
        while !fresh.is_empty() {
            let named = naming(Path::new(ctx.project_root()), &waiting, &fresh, reach);
            let mut rest = Vec::new();
            for (file, naming) in waiting.into_iter().zip(named) {
                let is_reached = naming == Naming::Yes;
                let Some(text) = (naming != Naming::No).then(|| ctx.read_file(&file.0)).flatten() else {
                    if is_first || !is_script(file.1) || reach.as_ref().is_none_or(|reach| reach.contains(&file.0)) {
                        rest.push(file);
                    }
                    continue;
                };
                let declared = Declared::new(ctx.get_nodes_in_file(&file.0).iter().map(|n| &**n), &text, file.1);
                readers.files.insert(file.0, Reader { declared, is_reached, statements: None });
            }
            waiting = rest;
            let mut next = Names::new();
            for (path, reader) in readers.files.iter().filter(|(_, reader)| reader.is_reached) {
                if !scripts.dependents(path, &fresh, &mut next) && !python.dependents(path, &fresh, &mut next) {
                    reader.declared.moved(&fresh, &mut next);
                }
            }
            next.retain(|name| !readers.names.contains(name));
            readers.names.extend(&next);
            fresh = next;
            is_first = false;
        }
        for (path, reader) in &mut readers.files {
            let names = if reader.is_reached { &readers.names } else { &readers.moved };
            reader.statements = scripts.statements_naming(path, names).or_else(|| python.statements_naming(path, names));
        }
        readers
    }

    /// The files that hold such a reference, in order.
    pub fn files(&self) -> Vec<String> {
        let mut files: Vec<String> = self.files.keys().cloned().collect();
        files.sort_unstable();
        files
    }

    /// Whether the answer to a reference may be another now. @param file_path: the file it is in; @param line: its line.
    pub fn reads(&self, file_path: &str, line: u32) -> bool {
        let Some(file) = self.files.get(file_path) else { return false };
        file.declared.reads(line, if file.is_reached { &self.names } else { &self.moved }).unwrap_or_else(|| {
            // @param statements: the lines of statements.
            let names_one = |statements: &Vec<(u32, u32)>| statements.iter().any(|(from, to)| (*from..=*to).contains(&line));
            file.statements.as_ref().is_none_or(names_one)
        })
    }
}

/// How each of some files names one of `names`, or takes a module whole while its default is one. @param root: the project's folder; @param files: the files; @param names: the hashes of the names; @param reach: the scripts whose types can have moved.
fn naming(root: &Path, files: &[File], names: &Names, reach: &Reach) -> Vec<Naming> {
    let mut of_scripts = names.clone();
    if of_scripts.contains(&hash_of(DEFAULT)) {
        of_scripts.extend([hash_of("import"), hash_of("require")]);
    }
    let mut apart = names.clone();
    apart.remove(&hash_of(DEFAULT));
    // @param path: a file; @param language: its language.
    let look = |path: &str, language: Language| {
        let Ok(bytes) = std::fs::read(root.join(path)) else { return Naming::No };
        let text = String::from_utf8_lossy(&bytes);
        let is_reached = !is_script(language) || reach.as_ref().is_none_or(|reach| reach.contains(path)) || text.contains("import(");
        let looked_for = match (is_script(language), is_reached) {
            (true, true) => &of_scripts,
            (true, false) => &apart,
            _ => names,
        };
        match mentions(&text, language, looked_for) {
            false => Naming::No,
            true if is_reached => Naming::Yes,
            true => Naming::Apart,
        }
    };
    let next = AtomicUsize::new(0);
    let search = || {
        let mut found = Vec::new();
        loop {
            let number = next.fetch_add(1, Ordering::Relaxed);
            let Some((path, language)) = files.get(number) else { return found };
            match look(path, *language) {
                Naming::No => (),
                naming => found.push((number, naming)),
            }
        }
    };
    let threads = std::thread::available_parallelism().map_or(1, usize::from).min(files.len().div_ceil(64)).max(1);
    let mut named = vec![Naming::No; files.len()];
    std::thread::scope(|scope| {
        let others: Vec<_> = (1..threads).map(|_| scope.spawn(search)).collect();
        for (number, naming) in search().into_iter().chain(others.into_iter().flat_map(|other| other.join().unwrap_or_default())) {
            named[number] = naming;
        }
    });
    named
}

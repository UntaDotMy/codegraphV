//! The source files that the type readers hold parsed, shared between the threads of a run and dropped when they take too much memory.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError, Weak};

/// A file, by its place in a reader's table.
pub type FileId = u32;

/// A node of a file.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct At {
    pub file: FileId,
    pub node: codegraph_extract::tsast::Id,
}

/// A file that was read.
pub trait Source {
    /// What reading makes of a file's text.
    type Tree;

    /// The file of a tree that is there already. @param path: its path in the project; @param tree: its tree.
    fn of(path: &str, tree: Self::Tree) -> Self;

    /// The memory it holds, in bytes.
    fn weight(&self) -> usize;
}

/// The files read in a run, so that each is parsed once however many threads ask for it. Whoever asked keeps the file; this only knows where it is.
pub struct Parsed<F: Source> {
    files: Mutex<HashMap<String, Arc<Mutex<Weak<F>>>>>,
    /// The trees extraction made, each until its file is first asked for.
    handed_on: Mutex<HashMap<String, F::Tree>>,
}

impl<F: Source> Default for Parsed<F> {
    fn default() -> Self {
        Parsed { files: Mutex::default(), handed_on: Mutex::default() }
    }
}

impl<F: Source> Parsed<F> {
    /// Take the trees that extraction made. @param trees: the trees by file.
    pub fn hand_on(&self, trees: HashMap<String, F::Tree>) {
        *self.handed_on.lock().unwrap_or_else(PoisonError::into_inner) = trees;
    }

    /// A file that a thread still holds, or that is read now. @param path: the file; @param read: reads it.
    pub fn get(&self, path: &str, read: impl FnOnce() -> Option<F>) -> Option<Arc<F>> {
        let slot = Arc::clone(self.files.lock().unwrap_or_else(PoisonError::into_inner).entry(path.to_string()).or_default());
        let mut place = slot.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(file) = place.upgrade() {
            return Some(file);
        }
        let handed_on = self.handed_on.lock().unwrap_or_else(PoisonError::into_inner).remove(path);
        let file = Arc::new(match handed_on {
            Some(tree) => F::of(path, tree),
            None => read()?,
        });
        *place = Arc::downgrade(&file);
        Some(file)
    }
}

/// The most memory the files of one reader may take, in bytes.
const FILES_LIMIT: usize = 96 << 20;

struct Slot<F> {
    path: String,
    data: Option<Arc<F>>,
    /// When it was last read.
    used: u64,
}

/// The files one reader has asked for.
pub struct Files<F> {
    slots: RefCell<Vec<Slot<F>>>,
    by_path: RefCell<HashMap<String, FileId>>,
    weight: Cell<usize>,
    clock: Cell<u64>,
}

impl<F> Default for Files<F> {
    fn default() -> Self {
        Files { slots: RefCell::default(), by_path: RefCell::default(), weight: Cell::default(), clock: Cell::default() }
    }
}

impl<F: Source> Files<F> {
    /// Whether no file was asked for yet.
    pub fn is_empty(&self) -> bool {
        self.slots.borrow().is_empty()
    }

    /// Adds a file that comes with the program and is never dropped. @param data: the file.
    pub fn add_own(&self, data: Option<Arc<F>>) {
        self.slots.borrow_mut().push(Slot { path: String::new(), data, used: u64::MAX });
    }

    /// The place of a file in the table. @param path: the file.
    pub fn id(&self, path: &str) -> FileId {
        if let Some(id) = self.by_path.borrow().get(path) {
            return *id;
        }
        let mut slots = self.slots.borrow_mut();
        slots.push(Slot { path: path.to_string(), data: None, used: 0 });
        let id = slots.len() as FileId - 1;
        self.by_path.borrow_mut().insert(path.to_string(), id);
        id
    }

    /// The path of a file. @param id: the file.
    pub fn path(&self, id: FileId) -> String {
        self.slots.borrow()[id as usize].path.clone()
    }

    /// A file, read when it is not held; the ones not used for longest go when they take too much memory. @param id: the file; @param read: reads the file at a path.
    pub fn get(&self, id: FileId, read: impl FnOnce(&str) -> Option<Arc<F>>) -> Option<Arc<F>> {
        let now = self.clock.get() + 1;
        self.clock.set(now);
        let path = {
            let mut slots = self.slots.borrow_mut();
            let slot = slots.get_mut(id as usize)?;
            if let Some(data) = &slot.data {
                slot.used = slot.used.max(now);
                return Some(Arc::clone(data));
            }
            slot.path.clone()
        };
        let data = read(&path)?;
        self.weight.set(self.weight.get() + data.weight());
        let mut slots = self.slots.borrow_mut();
        slots[id as usize].data = Some(Arc::clone(&data));
        slots[id as usize].used = now;
        while self.weight.get() > FILES_LIMIT {
            let oldest = slots.iter_mut().filter(|f| f.data.is_some() && f.used < now).min_by_key(|f| f.used);
            let Some(slot) = oldest else { break };
            if let Some(gone) = slot.data.take() {
                self.weight.set(self.weight.get().saturating_sub(gone.weight()));
            }
        }
        Some(data)
    }
}

//! Questions that may come back to themselves, answered once and kept: what the type readers (`ts_types`, `py_types`) stand on.
//! An answer that ran into a question still open holds only as long as that is open, so it does not depend on which question came first.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::hash::Hash;

/// How many steps one question may take.
const FUEL: u32 = 100_000;
/// How many answers are kept before they are all dropped.
const KEPT_ANSWERS: usize = 400_000;
/// How often a type is looked into inside itself before it counts as one that never ends.
const UNFOLDED: usize = 3;
/// The most questions that may be open at once. One that needs more waits until the question at that depth has been answered on its own.
const DEEPEST: usize = 160;
/// How many questions may be answered on their own first.
const FIRST: usize = 2_000;
/// How many questions may be open for [`Questions::again`] to open one more.
const DEEP: usize = 120;
/// How often [`Questions::settle`] works an answer out before it gives up.
const ROUNDS: usize = 6;

/// What a question is about.
pub trait Asked: Copy + Eq + Hash {
    /// Whether it can be answered on its own, before the question that it lies in.
    fn stands_alone(self) -> bool;
}

/// Which open questions an answer ran into, by their depth.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct Met([u64; 3]);

impl Met {
    /// @param depth: the question's depth.
    fn one(depth: usize) -> Met {
        let mut out = Met::default();
        out.0[depth / 64] = 1 << (depth % 64);
        out
    }

    /// @param other: more of them.
    fn with(self, other: Met) -> Met {
        Met(std::array::from_fn(|i| self.0[i] | other.0[i]))
    }

    /// Only the ones less deep. @param depth: the depth.
    fn below(self, depth: usize) -> Met {
        Met(std::array::from_fn(|i| match depth.saturating_sub(i * 64) {
            0 => 0,
            bits if bits >= 64 => self.0[i],
            bits => self.0[i] & ((1 << bits) - 1),
        }))
    }

    /// Whether the question at a depth is among them. @param depth: the depth.
    fn has(self, depth: usize) -> bool {
        self.with(Met::one(depth)) == self
    }

    /// The deepest one.
    fn deepest(self) -> Option<usize> {
        (0..3).rev().find(|i| self.0[*i] != 0).map(|i| i * 64 + 63 - self.0[i].leading_zeros() as usize)
    }
}

/// A question that is being answered.
struct Open<A> {
    ask: A,
    /// The answers that hold only while this question is open.
    passing: Vec<A>,
}

/// What the last call took: the steps of all its questions, the most of one question, and the most open at once.
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Effort {
    pub hardest: u32,
    pub deepest: usize,
    pub steps: u32,
}

/// The questions asked so far, and their answers.
pub struct Questions<A, T> {
    kept: RefCell<HashMap<A, T>>,
    open: RefCell<Vec<Open<A>>>,
    /// The answers that ran into a question still open, and which.
    passing: RefCell<HashMap<A, (T, Met)>>,
    /// What the open questions of [`Questions::settle`] are taken to give.
    assumed: RefCell<HashMap<A, T>>,
    /// The open questions that the current answer ran into so far.
    met: Cell<Met>,
    /// The steps the question being answered may still take on its own.
    fuel: Cell<u32>,
    /// The question that has to be answered before the one asked, because it lies too deep in it.
    wanted: Cell<Option<A>>,
    effort: Cell<Effort>,
}

impl<A, T> Default for Questions<A, T> {
    fn default() -> Self {
        Questions {
            kept: RefCell::default(),
            open: RefCell::default(),
            passing: RefCell::default(),
            assumed: RefCell::default(),
            met: Cell::default(),
            fuel: Cell::new(FUEL),
            wanted: Cell::new(None),
            effort: Cell::default(),
        }
    }
}

impl<A: Asked, T: Clone> Questions<A, T> {
    /// Gets ready for another call: its effort counts from nothing, and too many answers are dropped.
    pub fn begin(&self) {
        self.effort.set(Effort::default());
        if self.kept.borrow().len() > KEPT_ANSWERS {
            self.kept.borrow_mut().clear();
        }
        self.start();
    }

    /// Forgets what was under way.
    fn start(&self) {
        self.fuel.set(FUEL);
        self.met.set(Met::default());
        self.wanted.set(None);
        self.open.borrow_mut().clear();
        self.passing.borrow_mut().clear();
        self.assumed.borrow_mut().clear();
    }

    /// Asks about code of any depth. @param work: the asking, done again after each question that lay too deep in it has been answered; @param answer: answers one question.
    pub fn ask<R>(&self, work: impl Fn() -> R, answer: impl Fn(A) -> T) -> R {
        let mut first: Vec<A> = Vec::new();
        for _ in 0..FIRST {
            self.start();
            let out = match first.last() {
                Some(ask) => {
                    answer(*ask);
                    None
                }
                None => Some(work()),
            };
            match (self.wanted.take(), out) {
                (Some(ask), _) if first.contains(&ask) => break,
                (Some(ask), _) => first.push(ask),
                (None, Some(out)) => return out,
                (None, None) => {
                    first.pop();
                }
            }
        }
        self.start();
        work()
    }

    /// The work done since `begin`.
    pub fn effort(&self) -> Effort {
        self.effort.get()
    }

    /// Drops every answer that is kept, so the next question is worked out from the start.
    pub fn forget(&self) {
        self.kept.borrow_mut().clear();
    }

    /// One step of work; false when the question being answered may take no more. A question inside it takes one step of it, answered before or not, so what is kept changes no answer.
    pub fn spend(&self) -> bool {
        let left = self.fuel.get();
        let mut effort = self.effort.get();
        effort.steps += 1;
        effort.hardest = effort.hardest.max(FUEL - left + 1);
        self.effort.set(effort);
        self.fuel.set(left.saturating_sub(1));
        if codegraph_extract::exhausted() {
            self.want(None);
        }
        left > 0 && self.wanted.get().is_none()
    }

    /// Notes the innermost question as one to be answered on its own first. @param ask: one that could not be opened.
    fn want(&self, ask: Option<A>) {
        let open = self.open.borrow();
        let mut inner = ask.into_iter().chain(open.iter().rev().map(|o| o.ask));
        self.wanted.set(inner.find(|a| a.stands_alone()));
    }

    /// Opens a question, or has it answered on its own first when too many are open. @param ask: the question.
    fn enter(&self, ask: A) -> Option<usize> {
        if self.open.borrow().len() >= DEEPEST {
            self.want(Some(ask));
            return None;
        }
        let mut open = self.open.borrow_mut();
        open.push(Open { ask, passing: Vec::new() });
        let mut effort = self.effort.get();
        effort.deepest = effort.deepest.max(open.len());
        self.effort.set(effort);
        Some(open.len() - 1)
    }

    /// Looks into something that may contain itself. @param ask: what; @param none: what one that never ends gives; @param work: the look.
    pub fn unfold<R>(&self, ask: A, none: R, work: impl FnOnce() -> R) -> R {
        let (count, inside) = self.open.borrow().iter().enumerate().filter(|(_, o)| o.ask == ask).fold((0, Met::default()), |(count, met), (at, _)| (count + 1, met.with(Met::one(at))));
        if count >= UNFOLDED {
            self.met.set(self.met.get().with(inside));
            return none;
        }
        let Some(at) = self.enter(ask) else { return none };
        let before = self.met.take();
        let out = work();
        self.met.set(before.with(self.met.get().below(at)));
        self.close(at);
        out
    }

    /// Looks into something twice inside itself at most, and not too deep; nothing where it is not looked into. @param ask: what; @param work: the look.
    pub fn again<R>(&self, ask: A, work: impl FnOnce() -> R) -> Option<R> {
        let depth = self.open.borrow().len();
        if depth > DEEP || self.open.borrow().iter().filter(|o| o.ask == ask).count() > 1 {
            return None;
        }
        self.open.borrow_mut().push(Open { ask, passing: Vec::new() });
        let out = work();
        self.close(depth);
        Some(out)
    }

    /// The answer to a question; one that ran into a question still open is kept only as long as that is.
    /// @param ask: the question; @param unknown: what stands for no answer; @param work: works it out.
    pub fn answer(&self, ask: A, unknown: T, work: impl FnOnce() -> T) -> T {
        match self.known(ask, &unknown) {
            Some(known) => known,
            None => self.work_out(ask, unknown, |_| work()),
        }
    }

    /// The answer to a question that may need itself: it is worked out anew, from what it gave before, until it gives the same again.
    /// @param ask: the question; @param start: what it is taken to give at first; @param unknown: what stands for no answer; @param join: puts what it gave before and what it gives now together; @param work: works it out.
    pub fn settle(&self, ask: A, start: T, unknown: T, join: impl Fn(&T, &T) -> T, work: impl Fn() -> T) -> T
    where
        T: PartialEq,
    {
        if let Some(known) = self.known(ask, &unknown) {
            return known;
        }
        let none = unknown.clone();
        self.work_out(ask, unknown, |at| {
            let mut assumed = start;
            for _ in 0..ROUNDS {
                self.assumed.borrow_mut().insert(ask, assumed.clone());
                let out = work();
                self.assumed.borrow_mut().remove(&ask);
                if !self.met.get().has(at) {
                    return out;
                }
                let next = join(&assumed, &out);
                if next == assumed || self.wanted.get().is_some() {
                    return next;
                }
                assumed = next;
                self.drop_passing(at);
            }
            none
        })
    }

    /// The answer that is there already, or what an open question is taken to give. @param ask: the question; @param unknown: what stands for no answer.
    fn known(&self, ask: A, unknown: &T) -> Option<T> {
        if !self.spend() {
            return Some(unknown.clone());
        }
        if let Some(known) = self.kept.borrow().get(&ask) {
            return Some(known.clone());
        }
        if let Some((known, met)) = self.passing.borrow().get(&ask) {
            self.met.set(self.met.get().with(*met));
            return Some(known.clone());
        }
        let at = self.open.borrow().iter().position(|o| o.ask == ask)?;
        self.met.set(self.met.get().with(Met::one(at)));
        Some(self.assumed.borrow().get(&ask).unwrap_or(unknown).clone())
    }

    /// Opens a question, answers it and keeps the answer. @param ask: the question; @param unknown: what stands for no answer; @param work: works it out, given its depth.
    fn work_out(&self, ask: A, unknown: T, work: impl FnOnce(usize) -> T) -> T {
        let Some(at) = self.enter(ask) else { return unknown };
        let before = self.met.take();
        let left = self.fuel.replace(FUEL);
        let out = work(at);
        self.fuel.set(left);
        let met = self.met.get().below(at);
        self.met.set(before.with(met));
        self.close(at);
        if self.wanted.get().is_some() {
            return out;
        }
        if let Some(deepest) = met.deepest() {
            self.open.borrow_mut()[deepest].passing.push(ask);
            self.passing.borrow_mut().insert(ask, (out.clone(), met));
        } else {
            self.kept.borrow_mut().insert(ask, out.clone());
        }
        out
    }

    /// Drops the answers that hold only as long as an open question gives what it was taken to give. @param at: its depth.
    fn drop_passing(&self, at: usize) {
        let gone = std::mem::take(&mut self.open.borrow_mut()[at].passing);
        for ask in gone {
            self.passing.borrow_mut().remove(&ask);
        }
    }

    /// Closes the questions from a depth on, with the answers that held only for them. @param from: the depth.
    fn close(&self, from: usize) {
        for closed in self.open.borrow_mut().drain(from..) {
            for ask in closed.passing {
                self.passing.borrow_mut().remove(&ask);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    impl Asked for u32 {
        fn stands_alone(self) -> bool {
            true
        }
    }

    type Set = Option<BTreeSet<u32>>;

    /// All that can be reached from a point: an answer that needs itself wherever the ways go round. @param questions: the questions; @param ways: where each point leads; @param from: the point.
    fn reached(questions: &Questions<u32, Set>, ways: &[Vec<u32>], from: u32) -> Set {
        // @param a: one set; @param b: the other.
        let join = |a: &Set, b: &Set| Some(a.as_ref()?.union(b.as_ref()?).copied().collect());
        questions.settle(from, Some(BTreeSet::new()), None, join, || {
            let mut out = BTreeSet::from([from]);
            for to in &ways[from as usize] {
                out.extend(reached(questions, ways, *to)?);
            }
            Some(out)
        })
    }

    /// The answers for all points, asked in an order. @param ways: where each point leads; @param order: the order.
    fn all(ways: &[Vec<u32>], order: impl Iterator<Item = u32>) -> Vec<(u32, Set)> {
        let questions = Questions::default();
        questions.begin();
        let mut out: Vec<(u32, Set)> = order.map(|from| (from, questions.ask(|| reached(&questions, ways, from), |ask| reached(&questions, ways, ask)))).collect();
        out.sort();
        out
    }

    #[test]
    fn an_answer_that_needs_itself_does_not_depend_on_what_was_asked_first() {
        let ways = [vec![1], vec![2, 3], vec![0], vec![4], vec![3, 5], vec![]];
        let found = all(&ways, 0..6);
        let sets: Vec<Vec<u32>> = found.iter().map(|(_, set)| set.iter().flatten().copied().collect()).collect();
        assert_eq!(sets, [vec![0, 1, 2, 3, 4, 5], vec![0, 1, 2, 3, 4, 5], vec![0, 1, 2, 3, 4, 5], vec![3, 4, 5], vec![3, 4, 5], vec![5]]);
        for first in 1..6 {
            assert_eq!(all(&ways, (first..6).chain(0..first)), found, "asked for {first} first");
        }
        assert_eq!(all(&ways, (0..6).rev()), found);
    }

    #[test]
    fn a_question_that_lies_too_deep_is_answered_on_its_own_first() {
        let ways: Vec<Vec<u32>> = (0..1_000).map(|n| if n < 999 { vec![n + 1] } else { vec![] }).collect();
        assert_eq!(all(&ways, 0..1)[0].1.as_ref().map(BTreeSet::len), Some(1_000));
    }

    #[test]
    fn an_answer_that_never_settles_is_unknown() {
        let questions: Questions<u32, u32> = Questions::default();
        questions.begin();
        /// One more than it gave before. @param questions: the questions.
        fn more(questions: &Questions<u32, u32>) -> u32 {
            questions.settle(7, 1, 0, |a, b| *a.max(b), || more_than(questions))
        }
        /// @param questions: the questions.
        fn more_than(questions: &Questions<u32, u32>) -> u32 {
            questions.answer(8, 0, || 9);
            more(questions) + 1
        }
        assert_eq!(more(&questions), 0);
    }
}

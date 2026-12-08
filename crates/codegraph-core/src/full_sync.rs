//! Hands a caller the outcome of a full sync that began after it asked: the daemon's answer to
//! `codegraphV sync` (owner decision 2026-12-09). The watcher's own idle state cannot say that:
//! a failed sync and a refused one also end idle, and steady file events keep it from idling.
//! Every way a run can end records something, and a close ends every wait begun before it, so
//! a ticket never waits forever on a watcher that is gone. A watcher degraded by lock contention
//! can re-arm itself later, so a close does not answer tickets taken after it.
use std::sync::{Arc, Condvar, Mutex, MutexGuard};

/// What a run that ended without recording a result reports (an early return or a panic).
pub const NO_RESULT: &str = "The full sync ended without a result.";
/// Why a wait ends when the watcher's owner stops it or goes away.
pub const WATCHER_GONE: &str = "The file watcher stopped before the full sync ran.";

struct State<T> {
    /// How many full runs have begun; a run's sequence number is this count when it began.
    started: u64,
    /// The most recent run to end, with its sequence number.
    finished: Option<(u64, Result<T, String>)>,
    /// How many times the watcher stopped or gave up, and the latest reason.
    closes: u64,
    closed: Option<String>,
}

pub struct FullSyncSlot<T> {
    inner: Arc<(Mutex<State<T>>, Condvar)>,
}

impl<T> Clone for FullSyncSlot<T> {
    fn clone(&self) -> Self {
        Self {
            inner: self.inner.clone(),
        }
    }
}

impl<T: Clone> Default for FullSyncSlot<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T: Clone> FullSyncSlot<T> {
    pub fn new() -> Self {
        let state = State {
            started: 0,
            finished: None,
            closes: 0,
            closed: None,
        };
        Self {
            inner: Arc::new((Mutex::new(state), Condvar::new())),
        }
    }
    /// A full run starts: record its outcome through the returned guard.
    pub fn begin(&self) -> RunGuard<T> {
        let mut state = self.state();
        state.started += 1;
        RunGuard {
            slot: self.clone(),
            seq: state.started,
            done: false,
        }
    }
    /// Wait for a run that begins after this call. Take it before requesting the run.
    pub fn ticket(&self) -> Ticket<T> {
        let state = self.state();
        Ticket {
            slot: self.clone(),
            after: state.started,
            closes: state.closes,
        }
    }
    /// The watcher stopped or gave up: every ticket taken before now ends with `reason`.
    pub fn close(&self, reason: &str) {
        let mut state = self.state();
        state.closes += 1;
        state.closed = Some(reason.to_string());
        drop(state);
        self.inner.1.notify_all();
    }
}

impl<T> FullSyncSlot<T> {
    /// A run panicking elsewhere never poisons this for the waiters.
    fn state(&self) -> MutexGuard<'_, State<T>> {
        self.inner.0.lock().unwrap_or_else(|e| e.into_inner())
    }
    fn record(&self, seq: u64, outcome: Result<T, String>) {
        let mut state = self.state();
        // Runs are serial, so a later run never ends first; keep the newest regardless.
        if state
            .finished
            .as_ref()
            .is_none_or(|(latest, _)| *latest <= seq)
        {
            state.finished = Some((seq, outcome));
        }
        drop(state);
        self.inner.1.notify_all();
    }
}

/// Closes its slot when dropped. The owner of a watcher holds one, so every way the watcher
/// goes away (unwatch, close, an evicted or dropped project) ends the waits on it.
pub struct CloseOnDrop<T: Clone>(pub FullSyncSlot<T>);

impl<T: Clone> Drop for CloseOnDrop<T> {
    fn drop(&mut self) {
        self.0.close(WATCHER_GONE);
    }
}

/// One run's outcome. Dropped without `finish` (an early return, a panic), it records
/// [`NO_RESULT`].
pub struct RunGuard<T: Clone> {
    slot: FullSyncSlot<T>,
    seq: u64,
    done: bool,
}

impl<T: Clone> RunGuard<T> {
    pub fn finish(mut self, outcome: Result<T, String>) {
        self.done = true;
        self.slot.record(self.seq, outcome);
    }
}

impl<T: Clone> Drop for RunGuard<T> {
    fn drop(&mut self) {
        if !self.done {
            self.slot.record(self.seq, Err(NO_RESULT.to_string()));
        }
    }
}

pub struct Ticket<T> {
    slot: FullSyncSlot<T>,
    /// Runs numbered above this began after the ticket.
    after: u64,
    /// Closes numbered above this happened after the ticket.
    closes: u64,
}

impl<T: Clone> Ticket<T> {
    /// The outcome once a run that began after the ticket has ended, or the close reason.
    pub fn try_result(&self) -> Option<Result<T, String>> {
        self.answer(&self.slot.state())
    }
    /// Block until [`try_result`](Self::try_result) has an answer.
    pub fn wait(&self) -> Result<T, String> {
        let mut state = self.slot.state();
        loop {
            if let Some(answer) = self.answer(&state) {
                return answer;
            }
            state = self
                .slot
                .inner
                .1
                .wait(state)
                .unwrap_or_else(|e| e.into_inner());
        }
    }
    fn answer(&self, state: &State<T>) -> Option<Result<T, String>> {
        match &state.finished {
            Some((seq, outcome)) if *seq > self.after => Some(outcome.clone()),
            _ if state.closes > self.closes => Some(Err(state
                .closed
                .clone()
                .unwrap_or_else(|| WATCHER_GONE.to_string()))),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_run_that_began_before_the_ticket_does_not_answer_it() {
        let slot = FullSyncSlot::<u32>::new();
        let earlier = slot.begin();
        let ticket = slot.ticket();
        earlier.finish(Ok(1));
        assert_eq!(ticket.try_result(), None);
        slot.begin().finish(Ok(2));
        assert_eq!(ticket.try_result(), Some(Ok(2)));
    }

    #[test]
    fn a_failed_later_run_answers_with_its_error() {
        let slot = FullSyncSlot::<u32>::new();
        let ticket = slot.ticket();
        slot.begin().finish(Err("locked".into()));
        assert_eq!(ticket.try_result(), Some(Err("locked".into())));
    }

    #[test]
    fn a_run_dropped_without_a_result_answers_with_an_error() {
        let slot = FullSyncSlot::<u32>::new();
        let ticket = slot.ticket();
        drop(slot.begin());
        assert_eq!(ticket.try_result(), Some(Err(NO_RESULT.into())));
    }

    #[test]
    fn a_panicking_run_answers_with_an_error() {
        let slot = FullSyncSlot::<u32>::new();
        let ticket = slot.ticket();
        let running = slot.clone();
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
            let _run = running.begin();
            panic!("extractor failed");
        }));
        assert_eq!(ticket.try_result(), Some(Err(NO_RESULT.into())));
    }

    #[test]
    fn closing_answers_the_tickets_taken_before_it() {
        let slot = FullSyncSlot::<u32>::new();
        let ticket = slot.ticket();
        slot.close("watcher stopped");
        assert_eq!(ticket.try_result(), Some(Err("watcher stopped".into())));
        // A re-armed watcher runs again: a ticket taken after the close waits for that run.
        let later = slot.ticket();
        assert_eq!(later.try_result(), None);
        slot.begin().finish(Ok(5));
        assert_eq!(later.try_result(), Some(Ok(5)));
    }

    #[test]
    fn a_result_beats_a_later_close() {
        let slot = FullSyncSlot::<u32>::new();
        let ticket = slot.ticket();
        slot.begin().finish(Ok(3));
        slot.close("watcher stopped");
        assert_eq!(ticket.try_result(), Some(Ok(3)));
    }

    #[test]
    fn dropping_the_holder_ends_the_waits() {
        let holder = CloseOnDrop(FullSyncSlot::<u32>::new());
        let ticket = holder.0.ticket();
        drop(holder);
        assert_eq!(ticket.try_result(), Some(Err(WATCHER_GONE.into())));
    }

    #[test]
    fn wait_wakes_when_another_thread_finishes() {
        let slot = FullSyncSlot::<u32>::new();
        let ticket = slot.ticket();
        let running = slot.clone();
        let finisher = std::thread::spawn(move || running.begin().finish(Ok(4)));
        assert_eq!(ticket.wait(), Ok(4));
        finisher.join().unwrap();
    }

    #[test]
    fn wait_wakes_when_another_thread_closes() {
        let slot = FullSyncSlot::<u32>::new();
        let ticket = slot.ticket();
        let closer = slot.clone();
        let handle = std::thread::spawn(move || closer.close("gone"));
        assert_eq!(ticket.wait(), Err("gone".into()));
        handle.join().unwrap();
    }
}

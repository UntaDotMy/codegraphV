//! Work that is shared between threads.

use std::sync::atomic::{AtomicUsize, Ordering};

/// What a work gives for each of some things, in their order. @param things: the things; @param share: how many of them are worth a thread; @param work: the work for one.
pub fn map<T: Sync, R: Send>(things: &[T], share: usize, work: impl Fn(&T) -> R + Sync) -> Vec<R> {
    let next = AtomicUsize::new(0);
    let run = || {
        let mut out = Vec::new();
        loop {
            let number = next.fetch_add(1, Ordering::Relaxed);
            let Some(thing) = things.get(number) else { return out };
            out.push((number, work(thing)));
        }
    };
    let threads = std::thread::available_parallelism().map_or(1, usize::from).min(things.len().div_ceil(share));
    let mut out = std::thread::scope(|scope| {
        let others: Vec<_> = (1..threads).map(|_| scope.spawn(run)).collect();
        let mut out = run();
        for other in others {
            match other.join() {
                Ok(part) => out.extend(part),
                Err(panic) => std::panic::resume_unwind(panic),
            }
        }
        out
    });
    out.sort_unstable_by_key(|(number, _)| *number);
    out.into_iter().map(|(_, result)| result).collect()
}

#[cfg(test)]
mod tests {
    #[test]
    fn what_threads_give_is_in_order() {
        for count in [0, 1, 7, 1000] {
            let things: Vec<usize> = (0..count).collect();
            assert_eq!(super::map(&things, 3, |n| n * 2), things.iter().map(|n| n * 2).collect::<Vec<_>>());
        }
    }
}

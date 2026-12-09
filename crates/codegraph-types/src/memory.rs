//! Handing freed memory back to the OS after heavy work. The binary knows its allocator; the
//! libraries that do the work don't, so the binary registers how, once, at start.

use std::sync::OnceLock;

static RELEASE: OnceLock<fn()> = OnceLock::new();

/// Set once, by the binary, before the first index or sync: what returns freed memory to the
/// OS. Later calls change nothing.
pub fn set_release_memory(release: fn()) {
    let _ = RELEASE.set(release);
}

/// Run the release hook on the calling thread; whether one is set.
pub fn release_memory() -> bool {
    RELEASE.get().map(|release| release()).is_some()
}

/// This process's anonymous resident memory in MB, for timing output; `None` off Linux.
pub fn rss_anon_mb() -> Option<u64> {
    if !cfg!(target_os = "linux") {
        return None;
    }
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    let line = status.lines().find(|l| l.starts_with("RssAnon:"))?;
    line.split_whitespace().nth(1)?.parse::<u64>().ok().map(|kb| kb >> 10)
}

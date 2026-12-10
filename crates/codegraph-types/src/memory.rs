//! Handing freed memory back to the OS after heavy work. The binary knows its allocator; the
//! libraries that do the work don't, so the binary registers how, once, at start. C code (the
//! tree-sitter parsers, SQLite) allocates through the platform's malloc whatever the binary's
//! allocator is, so its freed memory is trimmed separately ([`trim_c_heap`]).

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

/// Return what C code freed to the OS: glibc keeps freed memory in its arenas. On Linux with
/// glibc only; elsewhere it does nothing and says so. Measured: after an index's parse phase,
/// glibc held 200-300 MB free beside about 96 MB in use, and one trim lowered anonymous memory by
/// that much.
pub fn trim_c_heap() -> bool {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    {
        extern "C" {
            fn malloc_trim(pad: usize) -> std::os::raw::c_int;
        }
        // SAFETY: malloc_trim takes a byte count to keep and only releases free memory.
        unsafe { malloc_trim(0) };
        true
    }
    #[cfg(not(all(target_os = "linux", target_env = "gnu")))]
    {
        false
    }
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

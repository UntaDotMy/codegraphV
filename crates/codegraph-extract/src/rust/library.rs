//! What Rust's standard library declares: its items without the code in them, their documentation or their tests, packed by `examples/pack_rust_library.rs` of `codegraph-resolve` (`docs/design/rust-types.md`).

use std::sync::Arc;

/// The library's crates and their first files, in the order in which they need each other.
pub const ROOTS: [(&str, &str); 3] = [("core", "core/src/lib.rs"), ("alloc", "alloc/src/lib.rs"), ("std", "std/src/lib.rs")];

/// The files, one after the other: the path, a zero byte, the text, a zero byte.
static PACKED: &[u8] = include_bytes!("library.deflate");

/// The library's files by their paths.
pub fn files() -> Vec<(String, Arc<str>)> {
    let bytes = miniz_oxide::inflate::decompress_to_vec(PACKED).unwrap_or_default();
    let text = String::from_utf8(bytes).unwrap_or_default();
    let mut parts = text.split_terminator('\0');
    std::iter::from_fn(|| Some((parts.next()?.to_string(), Arc::from(parts.next()?)))).collect()
}

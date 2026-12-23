//! Reads Rust code as the compiler does, macros included, for the readers that follow its types.

pub mod lex;
pub mod library;
pub mod macros;
pub mod made;
pub mod parse;
pub mod tree;

/// The same things in no more memory than they need: a vector that shrinks may keep its place, and what it has left over is lost to the rest. @param things: a vector that is whole now.
fn exact<T: Copy>(things: Vec<T>) -> Vec<T> {
    if things.capacity() > things.len() + things.len() / 16 {
        things.as_slice().to_vec()
    } else {
        things
    }
}

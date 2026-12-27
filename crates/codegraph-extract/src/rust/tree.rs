//! The syntax tree of Rust code: nodes over a run of tokens, each with the token that says most about it.

use super::lex::{Tok, Tokens, NONE};
use std::sync::Arc;

/// A node of a [`Tree`].
pub type Id = u32;

/// What a node is. What its `tok` is and what its children are is told where that is not plain.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum N {
    Error,
    File,
    /// `cfg`, `cfg_attr`, `path`, `derive`, `macro_use`, `macro_export`, `test`: the token is its name.
    Attr,
    Vis,
    /// Code left for later: a function's block or the value of a constant.
    Unread,
    Mod,
    /// `mod x;`
    ModFile,
    Fn,
    Struct,
    Enum,
    Union,
    Trait,
    Impl,
    /// The `!` of `impl !Send`.
    Negative,
    /// `type X = T;`, also in traits and impls.
    Alias,
    Const,
    Static,
    Use,
    ExternCrate,
    ExternBlock,
    MacroRules,
    /// Its children are the path and the group that is its input.
    MacroCall,
    /// The tokens between two brackets, without a child.
    Group,
    UseTree,
    UseGroup,
    UseStar,
    /// `as x`
    Rename,
    Generics,
    TypeParam,
    ConstParam,
    Where,
    /// A type and its bounds.
    WherePred,
    Bounds,
    /// `?Sized`: a bound that says less, not more.
    MaybeBound,
    Params,
    Param,
    /// `self`, with a type if one is written; the token before `self` says whether it is borrowed.
    SelfParam,
    Ret,
    Fields,
    TupleFields,
    Field,
    Variant,
    /// A path: maybe `Root` or `QSelf`, then its segments.
    Path,
    /// The `::` a path begins with.
    Root,
    /// `<T>` or `<T as Trait>`
    QSelf,
    Seg,
    GenericArgs,
    /// `Fn(A, B) -> C`: the types and maybe a `Ret`.
    FnArgs,
    /// `Item = T` or `Item: Bounds`
    AssocArg,
    /// A value among the arguments of a type.
    ConstArg,
    TRef,
    TRefMut,
    TPtr,
    TPtrMut,
    TSlice,
    TArray,
    TTuple,
    TFn,
    TNever,
    TInfer,
    TDyn,
    TImpl,
    TMacro,
    PBind,
    PWild,
    PRest,
    PTuple,
    PTupleStruct,
    PStruct,
    PField,
    PPath,
    PRef,
    POr,
    PSlice,
    PLit,
    PMacro,
    Lit,
    /// What is called, then the arguments.
    Call,
    /// What it is called on, maybe `GenericArgs`, then the arguments; the token is the name.
    Method,
    FieldOf,
    Index,
    Deref,
    Not,
    Neg,
    AddrOf,
    AddrOfMut,
    /// The token is the operator's first.
    Binary,
    Assign,
    AssignOp,
    Cast,
    Try,
    Await,
    Range,
    Block,
    AsyncBlock,
    If,
    /// `let p = e` as a condition.
    LetCond,
    Match,
    /// `select! { a = b => c }`: a match on what each future gives.
    Select,
    Arm,
    Guard,
    Loop,
    While,
    For,
    Closure,
    Return,
    Break,
    Continue,
    StructLit,
    FieldInit,
    /// `..base`
    Base,
    Tuple,
    Array,
    Repeat,
    Underscore,
    Let,
    Else,
    /// An expression with a `;` after it.
    Semi,
}

/// One node.
#[derive(Clone, Copy, Debug)]
pub struct Node {
    pub kind: N,
    /// The token that says most about it: a name, an operator, a keyword.
    pub tok: Tok,
    /// Its tokens, from the first to before `to`.
    pub from: Tok,
    pub to: Tok,
    pub parent: Id,
    first: Id,
    next: Id,
}

/// The nodes of a file, or of one function's block.
#[derive(Clone)]
pub struct Tree {
    pub tokens: Arc<Tokens>,
    pub nodes: Vec<Node>,
    pub root: Id,
    /// The first token that was not understood, or [`NONE`].
    pub fault: Tok,
}

/// The children of a node.
pub struct Children<'t> {
    nodes: &'t [Node],
    next: Id,
}

impl Iterator for Children<'_> {
    type Item = Id;

    fn next(&mut self) -> Option<Id> {
        let id = self.next;
        self.next = self.nodes.get(id as usize)?.next;
        Some(id)
    }
}

impl Tree {
    /// @param id: a node.
    pub fn kind(&self, id: Id) -> N {
        self.nodes[id as usize].kind
    }

    /// @param id: a node.
    pub fn node(&self, id: Id) -> Node {
        self.nodes[id as usize]
    }

    /// @param id: a node.
    pub fn children(&self, id: Id) -> Children<'_> {
        Children { nodes: &self.nodes, next: self.nodes[id as usize].first }
    }

    /// The first child of a kind. @param id: a node; @param kind: the kind.
    pub fn child(&self, id: Id, kind: N) -> Option<Id> {
        self.children(id).find(|c| self.kind(*c) == kind)
    }

    /// The children that are neither attributes nor a visibility. @param id: a node.
    pub fn parts(&self, id: Id) -> impl Iterator<Item = Id> + '_ {
        self.children(id).filter(|c| !matches!(self.kind(*c), N::Attr | N::Vis))
    }

    /// The text of the node's token: its name, if it has one. @param id: a node.
    pub fn name(&self, id: Id) -> &str {
        match self.nodes[id as usize].tok {
            NONE => "",
            tok => self.tokens.text(tok),
        }
    }

    /// The name of a field that is asked for; in `t.0.1` the last two are one token. @param id: a [`N::FieldOf`].
    pub fn field_name(&self, id: Id) -> &str {
        let name = self.name(id);
        match name.split_once('.') {
            None => name,
            Some((first, second)) => {
                let is_second = self.children(id).next().is_some_and(|base| self.kind(base) == N::FieldOf && self.node(base).tok == self.node(id).tok);
                if is_second { second } else { first }
            }
        }
    }
}

/// Puts a tree together from its leaves up.
pub struct Builder {
    pub nodes: Vec<Node>,
}

impl Builder {
    /// Adds a node over nodes that are there. @param kind: what it is; @param tok: its token; @param range: its tokens; @param children: its children.
    pub fn node(&mut self, kind: N, tok: Tok, range: (Tok, Tok), children: &[Id]) -> Id {
        let id = self.nodes.len() as Id;
        for (at, child) in children.iter().enumerate() {
            let node = &mut self.nodes[*child as usize];
            node.parent = id;
            node.next = children.get(at + 1).copied().unwrap_or(NONE);
        }
        self.nodes.push(Node { kind, tok, from: range.0, to: range.1, parent: NONE, first: children.first().copied().unwrap_or(NONE), next: NONE });
        id
    }
}

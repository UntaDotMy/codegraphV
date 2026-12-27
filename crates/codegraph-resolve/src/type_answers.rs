//! What the types of the code say about a call, and how that is weighed against the strategies that go by names.

use crate::types::{AlsoTarget, NodeRef, ResolvedBy, ResolvedRef, UnresolvedRef};
use codegraph_types::{NodeKind, ReferenceKind};

/// What the types say about a call.
#[derive(Debug)]
pub enum Answer {
    /// The declarations it reaches: functions, methods or classes of the project.
    Declared(Vec<NodeRef>),
    /// What it calls is declared in the project but holds a value: a property, a variable, a parameter.
    Held(Vec<NodeRef>),
    /// It reaches nothing the project declares.
    Outside,
    Unknown,
}

/// Whether a call is of a method on an expression that no name stands for: `().method`, written where the method's name is. @param name: the reference's name.
pub fn is_unnamed(name: &str) -> bool {
    name.starts_with("().")
}

/// How many declarations one call may be linked to: a call on a union reaches one in each of its members.
const TARGET_LIMIT: usize = 8;

/// Settle a call by what its types say, or leave it to the other strategies. @param r: the reference; @param answer: what the types say;
/// @param is_framework: whether a framework may give the call a meaning of its own; @param others: what the other strategies say.
pub fn settle(r: &UnresolvedRef, answer: Answer, is_framework: impl FnOnce() -> bool, others: impl FnOnce() -> Option<ResolvedRef>) -> Option<ResolvedRef> {
    if matches!(answer, Answer::Unknown) {
        return others();
    }
    let is_open = matches!(answer, Answer::Held(_)) || is_framework();
    let other = if is_open { others() } else { None };
    if other.as_ref().is_some_and(|o| o.resolved_by == ResolvedBy::Framework) {
        return other;
    }
    match answer {
        Answer::Declared(nodes) => {
            let first = nodes.first()?;
            let is_method = first.kind == NodeKind::Method && !r.reference_name.contains(':');
            let by = match is_method || r.reference_name.contains('.') {
                _ if r.reference_kind == ReferenceKind::FunctionRef => ResolvedBy::FunctionRef,
                true => ResolvedBy::InstanceMethod,
                false if first.file_path == r.file_path => ResolvedBy::ExactMatch,
                false => ResolvedBy::Import,
            };
            let mut found = ResolvedRef::new(r, first.id.clone(), 0.95, by);
            if nodes.len() > 1 {
                found.also_targets = Some(nodes[1..].iter().take(TARGET_LIMIT - 1).map(|n| AlsoTarget { target_node_id: n.id.clone(), metadata: None }).collect());
            }
            Some(found)
        }
        Answer::Held(nodes) => other.filter(|o| nodes.iter().any(|n| n.id == o.target_node_id) || o.confidence >= 0.85),
        Answer::Outside => None,
        Answer::Unknown => other,
    }
}

//! Per-pair exact explore paths: the best recorded path for every
//! relevant named source-target pair, capped deterministically.
use crate::exact::Result;
use crate::render::lookup;
use codegraph_core::CodeGraph;
use codegraph_types::*;
use serde_json::Value;
use std::collections::{HashMap, HashSet, VecDeque};

const MAX_PAIRS: usize = 4;
const MAX_DEPTH: usize = 12;
const VISIT_CAP: usize = 20_000;

struct Named {
    name: String,
    nodes: Vec<Node>,
    precise: bool,
    occurrences: usize,
    first: usize,
}

struct PairPath {
    tier: u8,
    attempt: usize,
    span: usize,
    order: (usize, usize),
    steps: Vec<(Node, Option<String>)>,
}

/// @param kind: node kind being checked.
fn is_endpoint_kind(kind: &str) -> bool {
    matches!(
        kind,
        "function"
            | "method"
            | "component"
            | "route"
            | "class"
            | "struct"
            | "interface"
            | "trait"
            | "protocol"
            | "enum"
            | "type_alias"
            | "union"
            | "macro"
            | "variable"
            | "constant"
            | "property"
            | "field"
            | "enum_member"
    )
}

/// @param kind: node kind being canonicalised.
fn canonical_kind(kind: &str) -> &str {
    match kind {
        "class" | "struct" | "interface" | "trait" | "protocol" | "enum" | "type_alias"
        | "union" => "type",
        "component" | "route" => "function",
        other => other,
    }
}

/// @param kind: edge kind being labelled.
fn edge_label(kind: &str) -> &str {
    if kind == "instantiates" {
        "calls"
    } else {
        kind
    }
}

/// @param query: exact explore question text.
fn question_tokens(query: &str) -> Vec<String> {
    let chars: Vec<char> = query.chars().collect();
    /// @param c: character being classified.
    let start = |c: char| c.is_alphabetic() || c == '_' || c == '$';
    /// @param c: character being classified.
    let part = |c: char| c.is_alphanumeric() || c == '_' || c == '$';
    let mut tokens = Vec::new();
    let mut i = 0;
    while i < chars.len() && tokens.len() < 512 {
        if !start(chars[i]) {
            i += 1;
            continue;
        }
        let from = i;
        while i < chars.len() && part(chars[i]) {
            i += 1;
        }
        loop {
            let sep = if i + 1 < chars.len() && chars[i] == ':' && chars[i + 1] == ':' {
                2
            } else if i < chars.len() && chars[i] == '.' {
                1
            } else {
                0
            };
            if sep > 0 && i + sep < chars.len() && start(chars[i + sep]) {
                i += sep;
                while i < chars.len() && part(chars[i]) {
                    i += 1;
                }
            } else {
                break;
            }
        }
        let token: String = chars[from..i].iter().collect();
        let last = token.rsplit(['.', ':']).next().map(str::to_owned);
        match last {
            Some(last) if last != token && !last.is_empty() => {
                tokens.push(token);
                tokens.push(last);
            }
            _ => tokens.push(token),
        }
    }
    tokens
}

/// @param token: question token being classified.
fn precise_token(token: &str) -> bool {
    token.contains('_')
        || token.contains('$')
        || token.contains("::")
        || token.contains('.')
        || token.chars().next().is_some_and(|c| c.is_uppercase())
        || token
            .chars()
            .zip(token.chars().skip(1))
            .any(|(a, b)| a.is_lowercase() && b.is_uppercase())
}

/// @param cg: indexed graph; @param query: exact explore question text.
fn named_symbols(cg: &CodeGraph, query: &str) -> Result<Vec<Named>> {
    let mut order: Vec<String> = Vec::new();
    let mut stats: HashMap<String, (usize, usize)> = HashMap::new();
    for (i, token) in question_tokens(query).into_iter().enumerate() {
        let entry = stats.entry(token.clone()).or_insert_with(|| {
            order.push(token.clone());
            (i, 0)
        });
        entry.1 += 1;
    }
    let mut named = Vec::new();
    for token in order.into_iter().take(128) {
        let mut nodes: Vec<Node> = lookup(cg, &token)?
            .into_iter()
            .filter(|n| {
                (n.name == token || n.qualified_name == token) && is_endpoint_kind(n.kind.as_str())
            })
            .collect();
        if nodes.is_empty() {
            continue;
        }
        nodes.sort_by(|a, b| {
            (&a.file_path, a.start_line, &a.id).cmp(&(&b.file_path, b.start_line, &b.id))
        });
        nodes.dedup_by(|a, b| a.id == b.id);
        nodes.truncate(16);
        let (first, occurrences) = stats[&token];
        named.push(Named {
            precise: precise_token(&token),
            name: token,
            nodes,
            occurrences,
            first,
        });
    }
    if named.len() > 10 {
        named.sort_by_key(|s| (!s.precise, std::cmp::Reverse(s.occurrences), s.first));
        named.truncate(10);
        named.sort_by_key(|s| s.first);
    }
    Ok(named)
}

/// @param path: definition path; @param other: path compared against.
fn proximity(path: &str, other: &str) -> usize {
    if path == other {
        return usize::MAX / 2;
    }
    path.split('/')
        .zip(other.split('/'))
        .take_while(|(a, b)| a == b)
        .count()
}

/// @param kind: edge kind; @param metadata: edge metadata, when present; @param wide: follow context edges when true.
fn follow_edge(kind: &str, metadata: Option<&Metadata>, wide: bool) -> bool {
    let unproven_fnref = metadata.is_some_and(|m| {
        m.get("fnRef").and_then(Value::as_bool) == Some(true)
            && m.get("fnRefIdentity").and_then(Value::as_str) != Some("proven")
    });
    if matches!(kind, "calls" | "instantiates") {
        return !unproven_fnref;
    }
    wide && matches!(
        kind,
        "references"
            | "type_of"
            | "returns"
            | "extends"
            | "implements"
            | "decorates"
            | "navigates"
            | "overrides"
    )
}

/// @param cg: indexed graph; @param sources: starting definitions; @param targets: target definition ids; @param wide: follow context edges when true.
fn shortest_path(
    cg: &CodeGraph,
    sources: &[Node],
    targets: &HashSet<String>,
    wide: bool,
) -> Result<Option<Vec<(Node, Option<String>)>>> {
    let mut parent: HashMap<String, (Option<String>, Option<String>, Node)> = HashMap::new();
    let mut queue: VecDeque<(String, usize)> = VecDeque::new();
    for node in sources {
        if parent
            .insert(node.id.clone(), (None, None, node.clone()))
            .is_none()
        {
            queue.push_back((node.id.clone(), 0));
        }
    }
    while let Some((id, depth)) = queue.pop_front() {
        if depth > 0 && targets.contains(&id) {
            let mut steps = Vec::new();
            let mut current = Some(id);
            while let Some(at) = current {
                let (prev, kind, node) = &parent[&at];
                steps.push((node.clone(), kind.clone()));
                current = prev.clone();
            }
            steps.reverse();
            return Ok(Some(steps));
        }
        if depth >= MAX_DEPTH || parent.len() >= VISIT_CAP {
            continue;
        }
        let mut next: Vec<(Node, String)> = Vec::new();
        for edge in cg.get_outgoing_edges(&id)? {
            if !follow_edge(edge.kind.as_str(), edge.metadata.as_ref(), wide)
                || parent.contains_key(&edge.target)
            {
                continue;
            }
            if let Some(node) = cg.get_node(&edge.target)? {
                if !targets.contains(&node.id)
                    && matches!(
                        node.kind.as_str(),
                        "file" | "module" | "import" | "export" | "parameter"
                    )
                {
                    continue;
                }
                next.push((node, edge.kind.as_str().to_string()));
            }
        }
        next.sort_by(|a, b| {
            /// @param kind: edge kind being ranked.
            let rank = |kind: &str| match kind {
                "calls" => 0,
                "instantiates" => 1,
                "overrides" => 2,
                _ => 3,
            };
            (
                rank(&a.1),
                &a.0.name,
                &a.0.file_path,
                a.0.start_line,
                &a.0.id,
            )
                .cmp(&(
                    rank(&b.1),
                    &b.0.name,
                    &b.0.file_path,
                    b.0.start_line,
                    &b.0.id,
                ))
        });
        next.dedup_by(|a, b| a.0.id == b.0.id);
        for (node, kind) in next {
            if parent
                .insert(
                    node.id.clone(),
                    (Some(id.clone()), Some(kind), node.clone()),
                )
                .is_none()
            {
                queue.push_back((node.id.clone(), depth + 1));
            }
        }
    }
    Ok(None)
}

/// @param cg: indexed graph; @param from: source symbol; @param to: target symbol; @param wide: follow context edges when true.
fn directed_path(
    cg: &CodeGraph,
    from: &Named,
    to: &Named,
    wide: bool,
) -> Result<Option<Vec<(Node, Option<String>)>>> {
    let targets: HashSet<String> = to.nodes.iter().map(|n| n.id.clone()).collect();
    let mut sources = from.nodes.clone();
    sources.sort_by(|x, y| {
        /// @param n: source definition being ranked.
        let near = |n: &Node| {
            to.nodes
                .iter()
                .map(|t| proximity(&n.file_path, &t.file_path))
                .max()
                .unwrap_or(0)
        };
        near(y).cmp(&near(x)).then_with(|| {
            (&x.file_path, x.start_line, &x.id).cmp(&(&y.file_path, y.start_line, &y.id))
        })
    });
    shortest_path(cg, &sources, &targets, wide)
}

/// @param a: first named symbol; @param b: second named symbol.
fn pair_tier(a: &Named, b: &Named) -> u8 {
    if a.precise && b.precise {
        2
    } else if a.occurrences >= 2 && b.occurrences >= 2 {
        1
    } else {
        0
    }
}

/// @param cg: indexed graph; @param query: exact explore question text.
pub fn explore(cg: &CodeGraph, query: &str) -> Result<String> {
    let named = named_symbols(cg, query)?;
    if named.len() < 2 {
        return crate::exact::explore(cg, query);
    }
    let mut pairs: Vec<PairPath> = Vec::new();
    for (i, a) in named.iter().enumerate() {
        for b in named.iter().skip(i + 1) {
            if a.name == b.name {
                continue;
            }
            let attempts = [(a, b, false), (b, a, false), (a, b, true), (b, a, true)];
            for (attempt, (from, to, wide)) in attempts.into_iter().enumerate() {
                if let Some(steps) = directed_path(cg, from, to, wide)? {
                    pairs.push(PairPath {
                        tier: pair_tier(a, b),
                        attempt,
                        span: b.first.abs_diff(a.first),
                        order: (a.first, b.first),
                        steps,
                    });
                    break;
                }
            }
        }
    }
    let Some(best_tier) = pairs.iter().map(|p| p.tier).max() else {
        return crate::exact::explore(cg, query);
    };
    pairs.retain(|p| p.tier == best_tier);
    pairs.sort_by(|x, y| {
        (x.attempt, std::cmp::Reverse(x.span), x.steps.len(), x.order).cmp(&(
            y.attempt,
            std::cmp::Reverse(y.span),
            y.steps.len(),
            y.order,
        ))
    });
    let truncated = pairs.len().saturating_sub(MAX_PAIRS);
    pairs.truncate(MAX_PAIRS);

    let mut body = String::new();
    let mut n_facts = 0usize;
    let mut seen_p: HashSet<String> = HashSet::new();
    for pair in &pairs {
        if pair.steps.len() < 3 {
            continue;
        }
        let kinds: HashSet<&str> = pair
            .steps
            .iter()
            .filter_map(|(_, k)| k.as_deref())
            .map(edge_label)
            .collect();
        let label = if kinds.len() == 1 {
            kinds.into_iter().next().unwrap()
        } else {
            "mixed"
        };
        let names: Vec<&str> = pair.steps.iter().map(|(n, _)| n.name.as_str()).collect();
        let line = format!("P[{label}] {}\n", names.join(" -> "));
        if seen_p.insert(line.clone()) {
            body.push_str(&line);
            n_facts += 1;
        }
    }
    let mut seen_s: HashSet<String> = HashSet::new();
    for pair in &pairs {
        for (node, _) in &pair.steps {
            let line = format!(
                "S {} {} {}:{}",
                node.name,
                canonical_kind(node.kind.as_str()),
                node.file_path,
                node.start_line
            );
            if seen_s.insert(line.clone()) {
                body.push_str(&line);
                body.push('\n');
                n_facts += 1;
            }
        }
    }
    let mut seen_e: HashSet<String> = HashSet::new();
    for pair in &pairs {
        for window in pair.steps.windows(2) {
            if let Some(kind) = &window[1].1 {
                let line = format!(
                    "E {} -{}-> {}",
                    window[0].0.name,
                    edge_label(kind),
                    window[1].0.name
                );
                if seen_e.insert(line.clone()) {
                    body.push_str(&line);
                    body.push('\n');
                    n_facts += 1;
                }
            }
        }
    }
    if truncated > 0 {
        Ok(format!(
            "!exact explore n={n_facts} truncated={truncated}\n{body}"
        ))
    } else {
        Ok(format!("!exact explore n={n_facts}\n{body}"))
    }
}

#[cfg(test)]
mod tests {
    use super::follow_edge;

    #[test]
    fn overrides_only_followed_in_wide_traversal() {
        assert!(!follow_edge("overrides", None, false));
        assert!(follow_edge("overrides", None, true));
        assert!(follow_edge("calls", None, false));
        assert!(!follow_edge("contains", None, true));
    }
}

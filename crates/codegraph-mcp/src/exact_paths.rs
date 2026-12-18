//! Per-pair exact explore paths: the best recorded path for every
//! relevant named source-target pair under a deterministic cap.
use crate::exact::{
    best_proximity, edge_label, named_symbols, node_s, question_tokens, shortest_call_path,
    NamedSymbol, Result,
};
use codegraph_core::CodeGraph;
use codegraph_types::*;
use std::collections::HashSet;

const MAX_PAIRS: usize = 4;

struct PairPath {
    tier: u8,
    attempt: usize,
    cross_clause: bool,
    span: usize,
    order: (usize, usize),
    ends: (usize, usize),
    steps: Vec<(Node, Option<String>)>,
}

/// @param cg: indexed graph; @param from: source symbol; @param to: target symbol; @param wide: follow context edges when true.
fn directed_path(
    cg: &CodeGraph,
    from: &NamedSymbol,
    to: &NamedSymbol,
    wide: bool,
) -> Result<Option<Vec<(Node, Option<String>)>>> {
    let targets: HashSet<String> = to.nodes.iter().map(|n| n.id.clone()).collect();
    let mut sources = from.nodes.clone();
    sources.sort_by(|x, y| {
        best_proximity(&y.file_path, &to.nodes)
            .cmp(&best_proximity(&x.file_path, &to.nodes))
            .then_with(|| {
                (&x.file_path, x.start_line, &x.id).cmp(&(&y.file_path, y.start_line, &y.id))
            })
    });
    shortest_call_path(cg, &sources, &targets, wide, true)
}

/// @param a: first named symbol; @param b: second named symbol.
fn pair_tier(a: &NamedSymbol, b: &NamedSymbol) -> u8 {
    if a.precise && b.precise {
        2
    } else if a.occurrences >= 2 && b.occurrences >= 2 {
        1
    } else {
        0
    }
}

/// @param query: exact explore question text; @param named: named symbols in question order.
fn clause_ids(query: &str, named: &[NamedSymbol]) -> Vec<usize> {
    let tokens = question_tokens(query);
    let mut clause_at = vec![0usize; tokens.len()];
    let mut clause = 0usize;
    for (i, token) in tokens.iter().enumerate() {
        clause_at[i] = clause;
        if matches!(token.to_ascii_lowercase().as_str(), "and" | "or" | "then") {
            clause += 1;
        }
    }
    named
        .iter()
        .map(|s| clause_at.get(s.first).copied().unwrap_or(0))
        .collect()
}

/// @param steps: candidate path steps; @param other: path steps compared against.
fn is_subpath(steps: &[(Node, Option<String>)], other: &[(Node, Option<String>)]) -> bool {
    !steps.is_empty()
        && steps.len() <= other.len()
        && other.windows(steps.len()).any(|window| {
            window.iter().zip(steps).enumerate().all(|(i, (a, b))| {
                a.0.id == b.0.id && (i == 0 || a.1 == b.1)
            })
        })
}

/// @param pairs: candidate pair paths in relevance order.
fn select_pairs(pairs: Vec<PairPath>) -> (Vec<PairPath>, usize) {
    let mut selected: Vec<PairPath> = Vec::new();
    let mut used: HashSet<usize> = HashSet::new();
    let mut truncated = 0usize;
    // Multi-hop paths claim the cap before direct edges, whose facts are
    // still rendered from the remaining slots.
    for multi_hop in [true, false] {
        for pair in pairs.iter().filter(|p| (p.steps.len() >= 3) == multi_hop) {
            if selected
                .iter()
                .any(|s| is_subpath(&pair.steps, &s.steps) || is_subpath(&s.steps, &pair.steps))
            {
                continue;
            }
            if selected.len() >= MAX_PAIRS
                || (used.contains(&pair.ends.0) && used.contains(&pair.ends.1))
            {
                truncated += 1;
                continue;
            }
            used.insert(pair.ends.0);
            used.insert(pair.ends.1);
            selected.push(PairPath {
                tier: pair.tier,
                attempt: pair.attempt,
                cross_clause: pair.cross_clause,
                span: pair.span,
                order: pair.order,
                ends: pair.ends,
                steps: pair.steps.clone(),
            });
        }
    }
    (selected, truncated)
}

/// @param cg: indexed graph; @param query: exact explore question text.
pub fn explore(cg: &CodeGraph, query: &str) -> Result<String> {
    let named = named_symbols(cg, query)?;
    if named.len() < 2 {
        return crate::exact::explore(cg, query);
    }
    let clauses = clause_ids(query, &named);
    let mut pairs: Vec<PairPath> = Vec::new();
    for (i, a) in named.iter().enumerate() {
        for (j, b) in named.iter().enumerate().skip(i + 1) {
            if a.name == b.name {
                continue;
            }
            let attempts = [(a, b, false), (b, a, false), (a, b, true), (b, a, true)];
            for (attempt, (from, to, wide)) in attempts.into_iter().enumerate() {
                if let Some(steps) = directed_path(cg, from, to, wide)? {
                    pairs.push(PairPath {
                        tier: pair_tier(a, b),
                        attempt,
                        cross_clause: clauses[i] != clauses[j],
                        span: b.first.abs_diff(a.first),
                        order: (a.first, b.first),
                        ends: (i, j),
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
        (
            x.attempt,
            x.cross_clause,
            std::cmp::Reverse(x.span),
            x.steps.len(),
            x.order,
        )
            .cmp(&(
                y.attempt,
                y.cross_clause,
                std::cmp::Reverse(y.span),
                y.steps.len(),
                y.order,
            ))
    });
    // A qualified name and its last segment name the same definitions;
    // identical step sequences are one pair, not two cap slots.
    let mut seen_steps: HashSet<Vec<(String, Option<String>)>> = HashSet::new();
    pairs.retain(|p| {
        seen_steps.insert(
            p.steps
                .iter()
                .map(|(n, k)| (n.id.clone(), k.clone()))
                .collect(),
        )
    });
    let (pairs, truncated) = select_pairs(pairs);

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
            let line = node_s(node);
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

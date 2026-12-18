//! Per-pair exact explore paths: the best recorded path for every
//! relevant named source-target pair under a deterministic cap.
use crate::exact::{
    best_proximity, edge_label, follow_edge, named_symbols, node_s, question_tokens,
    shortest_call_path, NamedSymbol, Result,
};
use codegraph_core::CodeGraph;
use codegraph_types::*;
use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};

const MAX_PAIRS: usize = 4;
const MAX_BRIDGE_NEIGHBORS: usize = 512;
const MAX_BRIDGE_DEGREE: usize = 32;
const MAX_BRIDGE_SCANS: usize = 20_000;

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

/// Multi-hop pairs claim the cap before direct edges; identical step sequences are one pair.
/// @param pairs: candidate pair paths in relevance order.
fn select_pairs(pairs: Vec<PairPath>) -> (Vec<PairPath>, usize) {
    let mut selected: Vec<PairPath> = Vec::new();
    let mut used: HashSet<usize> = HashSet::new();
    let mut truncated = 0usize;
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

#[derive(Clone)]
struct BridgeEdge {
    from: Node,
    kind: String,
    to: Node,
}

struct Bridge {
    nodes: Vec<Node>,
    edges: Vec<BridgeEdge>,
}

struct SideLink {
    mid: Node,
    end: Node,
    edge: BridgeEdge,
}

struct BridgeCandidate {
    score: usize,
    degree: usize,
    key: String,
    bridge: Bridge,
}

/// @param kind: node kind checked as a bridge intermediate.
fn is_bridge_hub(kind: &str) -> bool {
    matches!(kind, "file" | "module" | "import" | "export" | "parameter")
}

/// @param path: file path scored; @param others: nodes compared against.
fn capped_proximity(path: &str, others: &[Node]) -> usize {
    best_proximity(path, others).min(64)
}

/// @param node: node rendered into a deterministic sort key.
fn node_key(node: &Node) -> String {
    format!(
        "{}\0{}\0{:020}\0{}",
        node.name, node.file_path, node.start_line, node.id
    )
}

/// Asserted call/instantiation edges incident to one node, in recorded direction.
/// @param cg: indexed graph; @param node: node whose incident edges are read; @param skip_hubs: drop hub neighbours when true.
fn asserted_neighbors(cg: &CodeGraph, node: &Node, skip_hubs: bool) -> Result<Vec<BridgeEdge>> {
    let mut edges: Vec<BridgeEdge> = Vec::new();
    let mut seen: HashSet<(String, String, String)> = HashSet::new();
    for edge in cg.get_outgoing_edges(&node.id)? {
        let kind = edge.kind.as_str();
        if !follow_edge(kind, edge.metadata.as_ref(), false, false) || edge.target == node.id {
            continue;
        }
        if let Some(target) = cg.get_node(&edge.target)? {
            if skip_hubs && is_bridge_hub(target.kind.as_str()) {
                continue;
            }
            let key = (node.id.clone(), kind.to_string(), target.id.clone());
            if seen.insert(key) {
                edges.push(BridgeEdge {
                    from: node.clone(),
                    kind: kind.to_string(),
                    to: target,
                });
            }
        }
    }
    for edge in cg.get_incoming_edges(&node.id)? {
        let kind = edge.kind.as_str();
        if !follow_edge(kind, edge.metadata.as_ref(), false, false) || edge.source == node.id {
            continue;
        }
        if let Some(source) = cg.get_node(&edge.source)? {
            if skip_hubs && is_bridge_hub(source.kind.as_str()) {
                continue;
            }
            let key = (source.id.clone(), kind.to_string(), node.id.clone());
            if seen.insert(key) {
                edges.push(BridgeEdge {
                    from: source,
                    kind: kind.to_string(),
                    to: node.clone(),
                });
            }
        }
    }
    Ok(edges)
}

/// One link per unnamed intermediate beside a named symbol, nearest definitions first.
/// @param cg: indexed graph; @param symbol: named symbol on this side; @param other: named symbol on the far side; @param ends: every endpoint definition id.
fn side_links(
    cg: &CodeGraph,
    symbol: &NamedSymbol,
    other: &NamedSymbol,
    ends: &HashSet<String>,
) -> Result<HashMap<String, SideLink>> {
    let mut links: Vec<SideLink> = Vec::new();
    for end in &symbol.nodes {
        for edge in asserted_neighbors(cg, end, true)? {
            let mid = if edge.from.id == end.id {
                edge.to.clone()
            } else {
                edge.from.clone()
            };
            if ends.contains(&mid.id) {
                continue;
            }
            links.push(SideLink {
                mid,
                end: end.clone(),
                edge,
            });
        }
    }
    links.sort_by(|x, y| {
        /// @param link: side link ranked.
        let rank = |link: &SideLink| {
            (
                if link.edge.kind == "calls" { 0 } else { 1 },
                Reverse(capped_proximity(&link.end.file_path, &other.nodes)),
                node_key(&link.mid),
                node_key(&link.end),
            )
        };
        rank(x).cmp(&rank(y))
    });
    let mut by_mid: HashMap<String, SideLink> = HashMap::new();
    for link in links {
        by_mid.entry(link.mid.id.clone()).or_insert(link);
    }
    let mut kept: Vec<SideLink> = by_mid.into_values().collect();
    kept.sort_by(|x, y| {
        (
            Reverse(capped_proximity(&x.mid.file_path, &other.nodes)),
            node_key(&x.mid),
        )
            .cmp(&(
                Reverse(capped_proximity(&y.mid.file_path, &other.nodes)),
                node_key(&y.mid),
            ))
    });
    kept.truncate(MAX_BRIDGE_NEIGHBORS);
    Ok(kept
        .into_iter()
        .map(|link| (link.mid.id.clone(), link))
        .collect())
}

/// @param cg: indexed graph; @param node: intermediate whose asserted degree is counted.
fn bridge_degree(cg: &CodeGraph, node: &Node) -> Result<usize> {
    Ok(asserted_neighbors(cg, node, false)?.len())
}

/// @param mid: intermediate scored; @param a: first named symbol; @param b: second named symbol.
fn bridge_score(mid: &Node, a: &NamedSymbol, b: &NamedSymbol) -> usize {
    capped_proximity(&mid.file_path, &a.nodes) + capped_proximity(&mid.file_path, &b.nodes)
}

/// A bridge intermediate must sit in an endpoint neighbourhood, not merely share a root.
/// @param mid: intermediate checked; @param a: first named symbol; @param b: second named symbol.
fn is_local_bridge(mid: &Node, a: &NamedSymbol, b: &NamedSymbol) -> bool {
    capped_proximity(&mid.file_path, &a.nodes) >= 2
        || capped_proximity(&mid.file_path, &b.nodes) >= 2
}

/// @param candidates: bridge candidates in any order.
fn best_bridge(mut candidates: Vec<BridgeCandidate>) -> Option<Bridge> {
    candidates.sort_by(|x, y| {
        (Reverse(x.score), x.degree, &x.key).cmp(&(Reverse(y.score), y.degree, &y.key))
    });
    candidates.into_iter().next().map(|c| c.bridge)
}

/// Bridge over one unnamed intermediate, or two same-file intermediates both named symbols call into.
/// @param cg: indexed graph; @param a: first named symbol; @param b: second named symbol.
fn find_bridge(cg: &CodeGraph, a: &NamedSymbol, b: &NamedSymbol) -> Result<Option<Bridge>> {
    let a_ids: HashSet<String> = a.nodes.iter().map(|n| n.id.clone()).collect();
    let b_ids: HashSet<String> = b.nodes.iter().map(|n| n.id.clone()).collect();
    if !a_ids.is_disjoint(&b_ids) {
        return Ok(None);
    }
    let ends: HashSet<String> = a_ids.union(&b_ids).cloned().collect();
    let left = side_links(cg, a, b, &ends)?;
    let right = side_links(cg, b, a, &ends)?;
    let mut candidates: Vec<BridgeCandidate> = Vec::new();
    for (id, link) in &left {
        if let Some(far) = right.get(id) {
            if !is_local_bridge(&link.mid, a, b) {
                continue;
            }
            let degree = bridge_degree(cg, &link.mid)?;
            if degree > MAX_BRIDGE_DEGREE {
                continue;
            }
            candidates.push(BridgeCandidate {
                score: bridge_score(&link.mid, a, b),
                degree,
                key: node_key(&link.mid),
                bridge: Bridge {
                    nodes: vec![link.end.clone(), link.mid.clone(), far.end.clone()],
                    edges: vec![link.edge.clone(), far.edge.clone()],
                },
            });
        }
    }
    if !candidates.is_empty() {
        return Ok(best_bridge(candidates));
    }
    let mut left_mids: Vec<&SideLink> = left.values().collect();
    left_mids.sort_by(|x, y| {
        (Reverse(bridge_score(&x.mid, a, b)), node_key(&x.mid))
            .cmp(&(Reverse(bridge_score(&y.mid, a, b)), node_key(&y.mid)))
    });
    let mut degrees: HashMap<String, usize> = HashMap::new();
    let mut seen_pairs: HashSet<(String, String)> = HashSet::new();
    let mut scans = 0usize;
    'outer: for link in left_mids {
        let x_degree = match degrees.get(&link.mid.id) {
            Some(degree) => *degree,
            None => {
                let degree = bridge_degree(cg, &link.mid)?;
                degrees.insert(link.mid.id.clone(), degree);
                degree
            }
        };
        if x_degree > MAX_BRIDGE_DEGREE || !is_local_bridge(&link.mid, a, b) {
            continue;
        }
        for edge in asserted_neighbors(cg, &link.mid, true)? {
            scans += 1;
            if scans > MAX_BRIDGE_SCANS {
                break 'outer;
            }
            let far_id = if edge.from.id == link.mid.id {
                &edge.to.id
            } else {
                &edge.from.id
            };
            if far_id == &link.mid.id || !seen_pairs.insert((link.mid.id.clone(), far_id.clone()))
            {
                continue;
            }
            let Some(far) = right.get(far_id) else {
                continue;
            };
            if link.edge.from.id != link.end.id
                || far.edge.from.id != far.end.id
                || link.end.file_path != link.mid.file_path
                || link.mid.file_path != far.mid.file_path
                || far.mid.file_path != far.end.file_path
            {
                continue;
            }
            let y_degree = match degrees.get(far_id) {
                Some(degree) => *degree,
                None => {
                    let degree = bridge_degree(cg, &far.mid)?;
                    degrees.insert(far_id.clone(), degree);
                    degree
                }
            };
            if y_degree > MAX_BRIDGE_DEGREE || !is_local_bridge(&far.mid, a, b) {
                continue;
            }
            candidates.push(BridgeCandidate {
                score: bridge_score(&link.mid, a, b) + bridge_score(&far.mid, a, b),
                degree: x_degree + y_degree,
                key: format!("{}\0{}", node_key(&link.mid), node_key(&far.mid)),
                bridge: Bridge {
                    nodes: vec![
                        link.end.clone(),
                        link.mid.clone(),
                        far.mid.clone(),
                        far.end.clone(),
                    ],
                    edges: vec![link.edge.clone(), edge, far.edge.clone()],
                },
            });
        }
    }
    Ok(best_bridge(candidates))
}

/// Bridge facts only: no path line, because no directed path was recorded.
/// @param bridge: bridge nodes and asserted edges to render.
fn render_bridge(bridge: &Bridge) -> String {
    let mut body = String::new();
    let mut n_facts = 0usize;
    let mut seen_s: HashSet<String> = HashSet::new();
    for node in &bridge.nodes {
        let line = node_s(node);
        if seen_s.insert(line.clone()) {
            body.push_str(&line);
            body.push('\n');
            n_facts += 1;
        }
    }
    let mut seen_e: HashSet<String> = HashSet::new();
    for edge in &bridge.edges {
        let line = format!(
            "E {} -{}-> {}",
            edge.from.name,
            edge_label(&edge.kind),
            edge.to.name
        );
        if seen_e.insert(line.clone()) {
            body.push_str(&line);
            body.push('\n');
            n_facts += 1;
        }
    }
    body.push_str("~no-path\n");
    format!("!exact explore n={n_facts}\n{body}")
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
        if named.len() == 2 {
            if let Some(bridge) = find_bridge(cg, &named[0], &named[1])? {
                return Ok(render_bridge(&bridge));
            }
        }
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

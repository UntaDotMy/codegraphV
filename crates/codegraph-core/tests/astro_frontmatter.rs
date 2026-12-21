//! Source-ground graph regression for tag-shaped string values inside an Astro frontmatter fence.
use codegraph_core::CodeGraph;
use codegraph_types::{EdgeKind, NodeKind};

#[test]
fn astro_frontmatter_strings_neither_define_functions_nor_hide_component_edges() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("Page.astro"),
        r#"---
import VisibleCard from "./VisibleCard.astro";
const note = `<script>
function ghostPreview() { return 1; }
</script>`;
const opener = '<script>';
---
<VisibleCard />
<script>
function realClient() { return 2; }
realClient();
</script>
"#,
    )
    .unwrap();
    std::fs::write(dir.path().join("VisibleCard.astro"), "<div>Card</div>\n").unwrap();
    let graph = CodeGraph::init_and_index(dir.path().to_str().unwrap(), None).unwrap();
    let page = graph
        .get_nodes_by_name("Page")
        .unwrap()
        .into_iter()
        .find(|node| node.kind == NodeKind::Component && node.file_path == "Page.astro")
        .unwrap();
    let child = graph
        .get_nodes_by_name("VisibleCard")
        .unwrap()
        .into_iter()
        .find(|node| node.kind == NodeKind::Component && node.file_path == "VisibleCard.astro")
        .unwrap();
    let ghost_count = graph.get_nodes_by_name("ghostPreview").unwrap().len();
    let client_sites: Vec<_> = graph
        .get_nodes_by_name("realClient")
        .unwrap()
        .into_iter()
        .map(|node| node.start_line)
        .collect();
    let child_sites: Vec<_> = graph
        .get_outgoing_edges(&page.id)
        .unwrap()
        .into_iter()
        .filter(|edge| edge.kind == EdgeKind::References && edge.target == child.id)
        .map(|edge| edge.line)
        .collect();
    assert_eq!((ghost_count, client_sites, child_sites), (0, vec![10], vec![Some(8)]));
}

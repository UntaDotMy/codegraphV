//! Upstream 7c838508 (#3576): two faults in the external scanners of the bundled cfscript and
//! cfquery grammars (tree-sitter-cfml v0.26.29, patched in docs/grammars/tree-sitter-cfml.patch).
//!
//! 1. After `queryExecute(` and an opening quote of either kind, the cfscript scanner reads the
//!    query text up to the next double quote, with no test for the end of the input. At the end
//!    `advance()` no longer moves, so when no `"` followed anywhere in the text the scanner spun
//!    forever inside WebAssembly. That made the valid statement `x = queryExecute( 'SELECT 1' );`
//!    hang when nothing after it held a double quote (Lucee's test/tickets/LDEV5143.cfc). The
//!    scanner now stops at the end of the input, and the parser reads the string as the plain call
//!    it reads when a double quote does follow.
//! 2. The tag scanner is shared by the cfml and cfquery grammars, and names tags (`<cfscript>`,
//!    `<cfquery>`, `<cffunction>`, `<cfsavecontent>`, `<cfxml>`, `<cfcomponent>`, `</#x#>`) with
//!    tokens only the cfml grammar has. Inside a query body the cfquery parser looked such a token
//!    up past the end of its own table. Upstream's engine read an unrelated node there; this build
//!    runs the wasm scanner under the native tree-sitter runtime, whose assertion
//!    (`symbol < self->token_count`) aborts the whole process, so before the fix the last two
//!    tests here did not fail, they killed the test binary. The cfquery scanner now refuses those
//!    tokens.
//!
//! A regression is an infinite loop inside wasm that nothing in the process can interrupt, so
//! every parse here runs on its own thread under a deadline: the test fails instead of the suite
//! hanging (the stuck thread ends with the process). Ported from
//! `__tests__/cfml-query-scanner.test.ts`.
use codegraph_extract::{extract_source, grammar_for, ts};
use codegraph_types::{ExtractionResult, Language};
use std::sync::mpsc;
use std::time::Duration;

/// Under the 30 s a hung file would be given anywhere else.
const DEADLINE: Duration = Duration::from_secs(20);

/// `f` on its own thread; a panic naming `what` when it does not return within [`DEADLINE`]. The
/// three CFML grammars are compiled first, outside the clock: a slow first compile on a loaded
/// runner must not read as a hang.
fn within_deadline<T: Send + 'static>(what: &str, f: impl FnOnce() -> T + Send + 'static) -> T {
    for language in ["cfml", "cfscript", "cfquery"] {
        assert!(grammar_for(language).is_some(), "{language} grammar");
    }
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(f());
    });
    match rx.recv_timeout(DEADLINE) {
        Ok(value) => value,
        Err(mpsc::RecvTimeoutError::Timeout) => panic!("{what} did not finish within {DEADLINE:?}"),
        Err(mpsc::RecvTimeoutError::Disconnected) => panic!("{what} panicked"),
    }
}

#[derive(Debug, PartialEq)]
struct Extracted {
    nodes: Vec<String>,
    refs: Vec<String>,
    /// `severity code line: message`.
    errors: Vec<String>,
}

fn summarize(r: &ExtractionResult) -> Extracted {
    Extracted {
        nodes: r.nodes.iter().map(|n| format!("{}:{}", n.kind.as_str(), n.name)).collect(),
        refs: r.unresolved_references.iter().map(|x| format!("{}:{}@{}", x.reference_kind.as_str(), x.reference_name, x.line)).collect(),
        errors: r
            .errors
            .iter()
            .map(|e| format!("{} {} {}: {}", e.severity.as_str(), e.code.as_deref().unwrap_or("-"), e.line.map_or("-".to_string(), |l| l.to_string()), e.message))
            .collect(),
    }
}

/// Each `(file, source)` extracted `runs` times, every run's result in order.
fn extract_all(sources: &[(&str, &str)], runs: usize) -> Vec<(String, Vec<Extracted>)> {
    let sources: Vec<(String, String)> = sources.iter().map(|(f, s)| (f.to_string(), s.to_string())).collect();
    let names: Vec<&str> = sources.iter().map(|(f, _)| f.as_str()).collect();
    let what = format!("CFML extraction of {names:?}");
    within_deadline(&what, move || {
        sources
            .into_iter()
            .map(|(file, source)| {
                // As detection names them: `.cfs` is pure CFScript, `.cfc` and `.cfm` the tag grammar.
                let language = if file.ends_with(".cfs") { Language::CfScript } else { Language::Cfml };
                let results = (0..runs).map(|_| summarize(&extract_source(&file, &source, language).expect("extract"))).collect();
                (file, results)
            })
            .collect()
    })
}

fn component(body: &str) -> String {
    format!("component {{\n\tfunction list() {{\n{body}\n\t}}\n}}\n")
}

/// The one error a result must carry: `severity code line` and a part of its message.
fn assert_one_error(file: &str, errors: &[String], head: &str, message_part: &str) {
    assert_eq!(errors.len(), 1, "{file}: {errors:?}");
    assert!(errors[0].starts_with(head) && errors[0].contains(message_part), "{file}: {errors:?}");
}

#[test]
fn reads_a_single_quoted_query_execute_as_a_call_when_no_double_quote_follows_it() {
    let svc = component("\t\treturn queryExecute( 'SELECT * FROM t WHERE id = :id', { id: 1 } );");
    let out = extract_all(
        &[
            ("alone.cfs", "x = queryExecute( 'SELECT 1' );"),
            ("alone-crlf.cfs", "x = queryExecute( 'SELECT 1' );\r\n"),
            ("svc.cfc", &svc),
            ("page.cfm", "<cfscript>\n\tx = queryExecute( 'SELECT 1' );\n</cfscript>\n"),
        ],
        1,
    );
    for (file, runs) in &out {
        let r = &runs[0];
        assert!(r.errors.is_empty(), "{file}: {:?}", r.errors);
        let line = match file.as_str() {
            "svc.cfc" => 3,
            "page.cfm" => 2,
            _ => 1,
        };
        assert_eq!(r.refs, [format!("calls:queryExecute@{line}")], "{file}");
        if file == "svc.cfc" {
            assert_eq!(r.nodes, ["file:svc.cfc", "class:svc", "method:list"]);
        }
    }
}

#[test]
fn returns_for_an_unterminated_query_string_and_records_the_parse_error() {
    let svc = component("\t\treturn queryExecute( \"SELECT 1 );");
    let out = extract_all(
        &[
            ("dq.cfs", "x = queryExecute( \"SELECT 1 );"),
            ("sq.cfs", "x = queryExecute( 'SELECT 1 );"),
            ("concat.cfs", "x = queryExecute( \"a\" & \"b );"),
            ("bare.cfs", "queryExecute(\"x"),
            ("then-code.cfs", "x = queryExecute( \"SELECT 1 ); y = 2; function f() {}"),
            ("svc.cfc", &svc),
        ],
        1,
    );
    for (file, runs) in &out {
        let r = &runs[0];
        assert!(r.refs.is_empty(), "{file}: {:?}", r.refs);
        assert_one_error(file, &r.errors, "warning parse_error", "parse produced no symbols");
    }

    let tag = extract_all(&[("page.cfm", "<cfoutput>hi</cfoutput>\n<cfscript>\n\tqueryExecute( \"x\n</cfscript>\n")], 1);
    assert_one_error("page.cfm", &tag[0].1[0].errors, "warning partial_parse 2:", "<cfscript> at line 2");
}

/// Each of these makes the shared tag scanner name a token the cfquery grammar does not have.
const TAGS: [(&str, &str); 9] = [
    ("cfscript", "<cfscript>x = 1;</cfscript>"),
    ("cfscript-open", "<cfscript>"),
    ("cffunction", "<cffunction name=\"f\">"),
    ("cfquery", "<cfquery name=\"q2\">SELECT 2"),
    ("cfsavecontent", "<cfsavecontent variable=\"v\">x</cfsavecontent>"),
    ("cfxml", "<cfxml variable=\"v\"><a/></cfxml>"),
    ("cfcomponent", "<cfcomponent name=\"Zip\">"),
    ("cfcomponent-close", "</cfcomponent>"),
    ("dynamic-close", "</#x#>"),
];

#[test]
fn reports_a_query_block_with_such_a_tag_as_failed_keeps_the_calls_around_it_on_every_run() {
    let pages: Vec<(String, String)> = TAGS
        .iter()
        .map(|(name, tag)| {
            (format!("{name}.cfm"), format!("<cfquery name=\"q\">\n\tSELECT a FROM t WHERE id = #getId()#\n\t{tag}\n</cfquery>\n<cfset y = other()>\n"))
        })
        .collect();
    let sources: Vec<(&str, &str)> = pages.iter().map(|(f, s)| (f.as_str(), s.as_str())).collect();
    let mut failures = Vec::new();
    for (file, runs) in extract_all(&sources, 3) {
        let first = &runs[0];
        let ok = runs[1] == *first
            && runs[2] == *first
            && first.nodes == [format!("file:{file}")]
            && first.refs == ["calls:getId@2", "calls:other@5"]
            && first.errors.len() == 1
            && first.errors[0].starts_with("warning partial_parse 1:")
            && first.errors[0].contains("<cfquery> at line 1");
        if !ok {
            failures.push(format!("{file}: {runs:?}"));
        }
    }
    assert!(failures.is_empty(), "\n{}", failures.join("\n"));
}

#[test]
fn reads_the_tag_name_as_text_of_the_query_never_as_a_token_of_the_tag_grammar() {
    let trees: Vec<(String, String)> = within_deadline("cfquery parse", || {
        let grammar = grammar_for("cfquery").expect("cfquery grammar");
        TAGS.iter()
            .map(|(name, tag)| {
                let text = format!("SELECT a {tag}");
                let tree = ts::with_parser(&grammar, "cfquery", |p| p.parse(&text, None).expect("tree")).expect("parser");
                (name.to_string(), tree.root_node().to_sexp())
            })
            .collect()
    });
    // On the unpatched grammar the out-of-table token came back as an unrelated `cf_var` node.
    let with_cf_var: Vec<&(String, String)> = trees.iter().filter(|(_, tree)| tree.contains("cf_var")).collect();
    assert!(with_cf_var.is_empty(), "{with_cf_var:#?}");
    let tree = |name: &str| trees.iter().find(|(n, _)| n == name).unwrap().1.clone();
    assert_eq!(
        tree("cfscript"),
        "(program (query_keyword) (query_identifier) (ERROR (identifier)) (query_operator) (query_assignment_expression left: (query_identifier) right: (query_number (number))) (query_semicolon) (erroneous_cf_end_tag (erroneous_cf_end_tag_name)))"
    );
    assert_eq!(tree("cfscript-open"), "(program (query_keyword) (query_identifier) (ERROR (identifier)) (query_operator))");
}

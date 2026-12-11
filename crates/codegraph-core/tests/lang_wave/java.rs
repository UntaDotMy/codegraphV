//! Java: upstream bc81faa1 (the class a call names is the one its file can see).

/// Upstream bc81faa1 (`java-class-visibility.test.ts`, #2976, #3290, #3291): a Java class named at a
/// call is the one the calling file can see, as javac looks a simple type name up: the file's own
/// type, a single-type import, the file's package, then its on-demand imports. A fully qualified
/// receiver names its class outright; two on-demand imports that both supply the name link nothing.
mod java_class_visibility {
    use crate::*;
    use std::collections::HashMap;
    use std::sync::OnceLock;

    fn util(pkg: &str) -> String {
        format!("package {pkg};\npublic class Util {{\n    public static void log(String s) {{}}\n    public void run() {{}}\n}}\n")
    }

    fn main(pkg: &str, cls: &str, imports: &str, body: &str) -> String {
        format!("package {pkg};\n{imports}\npublic class {cls} {{\n    void go() {{ {body} }}\n}}\n")
    }

    /// The qualified names `calls` edges from `<pkg>::<cls>::go` reach, sorted, edges not deduped.
    fn calls(pkg: &str, cls: &str) -> Vec<String> {
        static CALLS: OnceLock<HashMap<String, Vec<String>>> = OnceLock::new();
        let all = CALLS.get_or_init(|| {
            let files: Vec<(&str, String)> = vec![
                ("src/com/x/a/Util.java", util("com.x.a")),
                ("src/com/x/b/Util.java", util("com.x.b")),
                // #2976
                ("src/com/x/m/Wildcard.java", main("com.x.m", "Wildcard", "import com.x.b.*;", "Util.log(\"x\"); new Util().run();")),
                // #3291
                ("src/com/x/m/Typed.java", main("com.x.m", "Typed", "import com.x.b.*;", "Util u = new Util(); u.run();")),
                // #3290, under each import
                ("src/com/x/m/QualifiedOther.java", main("com.x.m", "QualifiedOther", "import com.x.a.*;", "com.x.b.Util.log(\"q\");")),
                ("src/com/x/m/QualifiedBare.java", main("com.x.m", "QualifiedBare", "", "com.x.b.Util.log(\"q\");")),
                ("src/com/x/m/QualifiedSingle.java", main("com.x.m", "QualifiedSingle", "import com.x.a.Util;", "com.x.b.Util.log(\"q\");")),
                // javac's order: the file's package before an on-demand import, a single-type import before both.
                (
                    "src/com/x/a/SamePackage.java",
                    main("com.x.a", "SamePackage", "import com.x.b.*;", "Util.log(\"x\"); Util u = new Util(); u.run(); new Util().run();"),
                ),
                ("src/com/x/a/Single.java", main("com.x.a", "Single", "import com.x.b.Util;", "Util.log(\"x\"); Util u = new Util(); u.run();")),
                // Two on-demand imports that both supply `Util`: ambiguous.
                ("src/com/x/m/Ambiguous.java", main("com.x.m", "Ambiguous", "import com.x.a.*;\nimport com.x.b.*;", "Util.log(\"x\");")),
                // A nested type written through its package and owner.
                (
                    "src/com/x/c/Outer.java",
                    "package com.x.c;\npublic class Outer {\n    public static class Inner {\n        public static void ping() {}\n    }\n}\n".to_string(),
                ),
                ("src/com/x/d/Inner.java", "package com.x.d;\npublic class Inner {\n    public static void ping() {}\n}\n".to_string()),
                ("src/com/x/m/Nested.java", main("com.x.m", "Nested", "import com.x.d.*;", "com.x.c.Outer.Inner.ping();")),
            ];
            let borrowed: Vec<(&str, &str)> = files.iter().map(|(f, c)| (*f, c.as_str())).collect();
            let p = index(&borrowed);
            p.by_kinds(&[NodeKind::Method])
                .into_iter()
                .filter(|m| m.name == "go")
                .map(|m| {
                    let mut out: Vec<String> = p.out(&m.id, &[EdgeKind::Calls]).iter().map(|e| p.node_of(&e.target).qualified_name).collect();
                    out.sort();
                    (m.qualified_name, out)
                })
                .collect()
        });
        all.get(&format!("{pkg}::{cls}::go")).cloned().unwrap_or_else(|| panic!("no {pkg}::{cls}::go in {:?}", all.keys()))
    }

    #[test]
    fn a_static_call_and_a_chained_new_under_a_wildcard_import() {
        assert_eq!(calls("com.x.m", "Wildcard"), strs(&["com.x.b::Util::log", "com.x.b::Util::run"]));
    }

    #[test]
    fn a_call_through_a_local_typed_by_a_wildcard_imported_class() {
        assert_eq!(calls("com.x.m", "Typed"), strs(&["com.x.b::Util::run"]));
    }

    #[test]
    fn a_fully_qualified_static_call_whatever_the_file_imports() {
        assert_eq!(calls("com.x.m", "QualifiedOther"), strs(&["com.x.b::Util::log"]));
        assert_eq!(calls("com.x.m", "QualifiedBare"), strs(&["com.x.b::Util::log"]));
        assert_eq!(calls("com.x.m", "QualifiedSingle"), strs(&["com.x.b::Util::log"]));
        assert_eq!(calls("com.x.m", "Nested"), strs(&["com.x.c::Outer::Inner::ping"]));
    }

    #[test]
    fn follows_javacs_order_own_package_before_a_wildcard_a_single_type_import_before_both() {
        assert_eq!(calls("com.x.a", "SamePackage"), strs(&["com.x.a::Util::log", "com.x.a::Util::run", "com.x.a::Util::run"]));
        assert_eq!(calls("com.x.a", "Single"), strs(&["com.x.b::Util::log", "com.x.b::Util::run"]));
    }

    #[test]
    fn links_nothing_for_a_name_two_wildcard_imports_both_supply() {
        assert_eq!(calls("com.x.m", "Ambiguous"), Vec::<String>::new());
    }
}

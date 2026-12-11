//! Kotlin: upstream 3e4d8697 (an extension on an import alias) and e4068cf2 (aliases through a
//! property, three deep).

/// Upstream 3e4d8697 (`kotlin-extension-receiver-alias.test.ts`, #3084): a Kotlin extension on a
/// type from outside the project, declared on an import alias of it, is the extension a call on
/// that type reaches, under whatever name the calling file imports the type.
mod kotlin_extension_receiver_alias {
    use crate::*;

    fn type_import(alias: &str) -> String {
        if alias == "Modifier" { "import androidx.compose.ui.Modifier".to_string() } else { format!("import androidx.compose.ui.Modifier as {alias}") }
    }

    /// The files of what `calls` edges from the function `name` reach.
    fn callee_files(p: &Project, name: &str) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for f in p.by_kinds(&[NodeKind::Function]).into_iter().filter(|n| n.name == name) {
            for e in p.out(&f.id, &[EdgeKind::Calls]) {
                out.push(p.node_of(&e.target).file_path.replace('\\', "/"));
            }
        }
        out.sort();
        out
    }

    #[test]
    fn a_receiver_declared_on_an_alias_links_a_call_written_on_the_type_under_any_name() {
        for (declared, called) in [("DeclAlias", "CallAlias"), ("SameAlias", "SameAlias"), ("DeclAlias", "Modifier"), ("Modifier", "CallAlias")] {
            let p = index(&[
                ("extensions/Extensions.kt", &format!("package extensions\n{}\nfun {declared}.pad() {{}}\n", type_import(declared))),
                // An extension of the same name on another type behind the same alias.
                ("decoy/Extensions.kt", &format!("package decoy\nimport javax.lang.model.element.Modifier as {declared}\nfun {declared}.pad() {{}}\n")),
                ("caller/Calls.kt", &format!("package caller\n{}\nimport extensions.pad\nfun caller() {{ {called}.pad() }}\n", type_import(called))),
                // A file that doesn't import the extension can't call it.
                ("unimported/Calls.kt", &format!("package unimported\n{}\nfun hidden() {{ {called}.pad() }}\n", type_import(called))),
            ]);
            assert_eq!(callee_files(&p, "caller"), strs(&["extensions/Extensions.kt"]), "{declared} / {called}");
            assert_eq!(callee_files(&p, "hidden"), Vec::<String>::new(), "{declared} / {called}");
        }
    }
}

/// Upstream e4068cf2 (`kotlin-alias-cycle.test.ts`, #3527): a property's initializer is read where
/// it is written, and aliases are followed three deep on every path. The backing-property pattern
/// (`private val _prefs = prefs` / `val prefs = _prefs`) recursed without end. Every project has two
/// interfaces declaring `method`, so a call linked to `Prefs::method` is one whose receiver was typed.
mod kotlin_alias_cycle {
    use crate::*;

    const TYPES: &str = "interface Prefs {\n    fun method(): Int\n}\n\ninterface Other {\n    fun method(): Int\n}\n";

    /// `Types.kt` and the given files, indexed; then, for each `(name, want)`, the methods `name`
    /// calls (a function or a method, or, for code outside any function, its property or class).
    fn check(files: &[(&str, &str)], want: &[(&str, &[&str])]) {
        let mut all = vec![("Types.kt", TYPES)];
        all.extend_from_slice(files);
        let p = index(&all);
        let kinds = [NodeKind::Function, NodeKind::Method, NodeKind::Constant, NodeKind::Field, NodeKind::Variable, NodeKind::Class];
        for (name, expected) in want {
            let from = p.by_kinds(&kinds).into_iter().find(|n| n.name == *name).unwrap_or_else(|| panic!("no {name}"));
            let mut got: Vec<String> = p.out(&from.id, &[EdgeKind::Calls]).iter().map(|e| p.node_of(&e.target).qualified_name).collect();
            got.sort();
            assert_eq!(got, strs(expected), "{name}");
        }
    }

    const PM: &[&str] = &["Prefs::method"];
    const OM: &[&str] = &["Other::method"];
    const NONE: &[&str] = &[];

    #[test]
    fn indexes_the_issues_file() {
        check(&[("User.kt", "class User(\n    prefs: Prefs,\n) {\n    private val _prefs = prefs\n\n    fun work(): Int {\n        val prefs = _prefs\n        return prefs.method()\n    }\n}\n")], &[("work", PM)]);
    }

    #[test]
    fn types_the_call_by_the_constructor_parameter() {
        check(&[("User.kt", "class User(\n    item: Prefs,\n) {\n    private val _item = item\n\n    fun work(): Int {\n        val item = _item\n        return item.method()\n    }\n}\n")], &[("work", PM)]);
    }

    #[test]
    fn through_a_local_of_another_name_or_none() {
        check(
            &[("User.kt", "class User(\n    item: Prefs,\n) {\n    private val _item = item\n\n    fun renamed(): Int {\n        val local = _item\n        return local.method()\n    }\n\n    fun direct(): Int {\n        return _item.method()\n    }\n}\n")],
            &[("renamed", PM), ("direct", PM)],
        );
    }

    #[test]
    fn with_the_property_written_below_the_method() {
        check(&[("User.kt", "class User(\n    item: Prefs,\n) {\n    fun work(): Int {\n        val item = _item\n        return item.method()\n    }\n\n    private val _item = item\n}\n")], &[("work", PM)]);
    }

    #[test]
    fn read_through_elvis_return_and_not_null_assertion() {
        check(
            &[("User.kt", "class User(\n    item: Prefs?,\n) {\n    private var _item = item\n\n    fun work(): Int {\n        val item = _item ?: return 0\n        return item.method()\n    }\n\n    fun sure(): Int {\n        val item = _item!!\n        return item.method()\n    }\n}\n")],
            &[("work", PM), ("sure", PM)],
        );
    }

    #[test]
    fn through_two_properties_in_a_row() {
        check(&[("User.kt", "class User(\n    item: Prefs,\n) {\n    private val first = item\n    private val second = first\n\n    fun work(): Int {\n        val item = second\n        return item.method()\n    }\n}\n")], &[("work", PM)]);
    }

    #[test]
    fn in_an_object_expression_whose_code_sees_the_class_around_it() {
        check(
            &[("Outer.kt", "class Outer(\n    cb: Prefs,\n) {\n    private val _cb = cb\n\n    val listener = object : Runnable {\n        override fun run() {\n            val cb = _cb\n            cb.method()\n        }\n    }\n}\n")],
            &[("run", PM)],
        );
    }

    #[test]
    fn declared_by_a_superclass_in_the_same_file_or_another() {
        check(
            &[
                ("Base.kt", "open class Base(\n    item: Prefs,\n) {\n    protected val _item = item\n}\n"),
                ("Child.kt", "class Child(p: Prefs) : Base(p) {\n    fun work(): Int {\n        val item = _item\n        return item.method()\n    }\n}\n"),
                ("Both.kt", "class Lower(p: Prefs) : Upper(p) {\n    fun lower(): Int {\n        val held = _held\n        return held.method()\n    }\n}\n\nopen class Upper(\n    held: Prefs,\n) {\n    protected val _held = held\n}\n"),
            ],
            &[("work", PM), ("lower", PM)],
        );
    }

    #[test]
    fn indexes_a_local_and_a_property_with_no_type_between_them_and_links_nothing() {
        check(&[("User.kt", "class User {\n    private val _item = item\n\n    fun work(): Int {\n        val item = _item\n        return item.method()\n    }\n}\n")], &[("work", NONE)]);
    }

    #[test]
    fn indexes_two_properties_and_two_in_an_object_expression() {
        check(
            &[("Loop.kt", "class Loop {\n    private val a = b\n    private val b = a\n\n    fun run(): Int {\n        return a.method()\n    }\n\n    val listener = object : Runnable {\n        private val c = d\n        private val d = c\n        override fun inside() {\n            val d = c\n            d.method()\n        }\n    }\n}\n")],
            &[("run", NONE), ("inside", NONE)],
        );
    }

    #[test]
    fn indexes_two_locals_and_follows_three_aliases_in_a_row_not_four() {
        check(
            &[("Locals.kt", "fun locals(): Int {\n    val a = b\n    val b = a\n    return a.method()\n}\n\nclass Chain(\n    start: Prefs,\n) {\n    private val one = start\n    private val two = one\n    private val three = two\n    private val four = three\n\n    fun far(): Int {\n        return four.method()\n    }\n\n    fun near(): Int {\n        return three.method()\n    }\n}\n")],
            &[("locals", NONE), ("near", PM), ("far", NONE)],
        );
    }

    #[test]
    fn does_not_take_a_propertys_initializer_for_a_local_of_the_calling_method() {
        check(
            &[("User.kt", "class User(\n    item: Prefs,\n) {\n    private val held = item\n\n    fun work(item: Other): Int {\n        return held.method() + item.method()\n    }\n\n    fun shadowed(swap: Other): Int {\n        val item = swap\n        return held.method() + item.method()\n    }\n}\n")],
            &[("work", &["Other::method", "Prefs::method"]), ("shadowed", &["Other::method", "Prefs::method"])],
        );
    }

    #[test]
    fn nor_for_a_local_of_a_method_written_above_the_property() {
        check(
            &[("User.kt", "class User(\n    item: Prefs,\n) {\n    fun first(swap: Other): Int {\n        val item = swap\n        return item.method()\n    }\n\n    private val held = item\n\n    fun second(): Int {\n        return held.method()\n    }\n}\n")],
            &[("first", OM), ("second", PM)],
        );
    }

    #[test]
    fn nor_for_a_parameter_of_a_method_written_above_the_property() {
        check(
            &[("User.kt", "class User(\n    item: Prefs,\n) {\n    fun first(item: Other): Int {\n        return item.method()\n    }\n\n    private val held = item\n\n    fun second(): Int {\n        return held.method()\n    }\n}\n\nclass Bare {\n    fun third(item: Other): Int {\n        return item.method()\n    }\n\n    private val held = item\n\n    fun fourth(): Int {\n        return held.method()\n    }\n}\n")],
            // Nothing in `Bare` says what `item` is.
            &[("first", OM), ("second", PM), ("third", OM), ("fourth", NONE)],
        );
    }

    #[test]
    fn nor_for_another_classs_constructor_parameter_or_property() {
        check(
            &[("User.kt", "class Before(private val item: Other) {\n    val kept: Other = item\n    fun before(): Int = item.method()\n}\n\nclass User(item: Prefs) {\n    private val held = item\n    fun second(): Int = held.method()\n}\n\nclass Bare {\n    private val held = item\n    private val again = kept\n    fun fourth(): Int = held.method() + again.method()\n}\n")],
            &[("before", OM), ("second", PM), ("fourth", NONE)],
        );
    }

    #[test]
    fn nor_a_local_alias_for_a_local_declared_after_it() {
        check(&[("User.kt", "class User(\n    private val item: Prefs,\n) {\n    fun work(swap: Other): Int {\n        val held = item\n        val item = swap\n        return held.method()\n    }\n}\n")], &[("work", PM)]);
    }

    #[test]
    fn takes_it_from_the_class_around_an_inner_class_and_from_a_top_level_property() {
        check(
            &[("User.kt", "val shared: Prefs = make()\n\nclass Outer(item: Prefs) {\n    inner class In {\n        private val held = item\n        fun inner(): Int = held.method()\n    }\n}\n\nclass User {\n    private val held = shared\n    fun top(): Int = held.method()\n}\n")],
            &[("inner", PM), ("top", PM)],
        );
    }

    #[test]
    fn code_outside_any_function_reads_a_receiver_from_its_own_class_not_from_a_method_above_it() {
        check(
            &[("User.kt", "class User(item: Prefs) {\n    fun first(item: Other): Int = item.method()\n    val now = item.method()\n}\n\nclass Bare {\n    fun second(item: Other): Int = item.method()\n    val later = item.method()\n}\n")],
            &[("first", OM), ("now", PM), ("second", OM), ("later", NONE)],
        );
    }

    #[test]
    fn still_reads_a_lambdas_typed_parameter_and_an_initializer_blocks_local() {
        check(
            &[("User.kt", "class User(item: Prefs) {\n    val handler = { ws: Prefs ->\n        val w = ws\n        w.method()\n    }\n    val direct = { ws: Other -> ws.method() }\n}\n\nclass Block(item: Prefs) {\n    private val held: Prefs\n    init {\n        val local = item\n        held = local\n        local.method()\n    }\n}\n")],
            &[("handler", PM), ("direct", OM), ("Block", PM)],
        );
    }

    #[test]
    fn still_types_a_local_alias_of_a_typed_property_and_of_a_constructor_property() {
        check(
            &[("User.kt", "class Typed(\n    item: Prefs,\n) {\n    private val _item: Prefs = item\n\n    fun typed(): Int {\n        val item = _item\n        return item.method()\n    }\n}\n\nclass Held(\n    private val item: Prefs,\n) {\n    private val _item = item\n\n    fun held(): Int {\n        val item = _item\n        return item.method()\n    }\n}\n")],
            &[("typed", PM), ("held", PM)],
        );
    }
}

//! PHP: upstream 8e38e7c3 + 6dea2fb5 (its native-kernel half), 8fb8b91d and b4be1c70.

/// Upstream 8e38e7c3 (`php-dir-includes.test.ts`, #3298), whose native-kernel half is 6dea2fb5:
/// an include built from the including file's own directory (`__DIR__ . '/x.php'`,
/// `dirname(__FILE__) . '/x.php'`) links its file like a plain literal. The file's later upstream
/// edit (67178d8f, `webRoot` includes) is a feature ported on its own.
mod dir_includes {
    use crate::*;

    /// The files anything in `file` imports (the file, or its namespace), sorted.
    fn imports_of(p: &Project, file: &str) -> Vec<String> {
        let mut out: Vec<String> = p
            .in_file(file)
            .iter()
            .flat_map(|n| p.out(&n.id, &[EdgeKind::Imports]))
            .map(|e| p.node_of(&e.target))
            .filter(|t| t.kind == NodeKind::File)
            .map(|t| t.file_path)
            .collect();
        out.sort();
        out.dedup();
        out
    }

    fn func(name: &str) -> String {
        format!("<?php\nfunction {name}() {{}}\n")
    }

    #[test]
    fn links_dir_and_dirname_file_paths_like_a_plain_literal() {
        let (lib, a, b, c, d) = (func("lib_fn"), func("a_fn"), func("b_fn"), func("c_fn"), func("d_fn"));
        let p = index(&[
            (
                "app/index.php",
                &lines(&[
                    "<?php",
                    "require_once 'lib.php';",
                    "require_once __DIR__ . '/inc/a.php';",
                    "require_once dirname(__FILE__) . \"/inc/b.php\";",
                    "include(__DIR__ . '/inc/c.php');",
                    "include_once __DIR__.'/inc/d.php';",
                    "",
                ]),
            ),
            ("app/lib.php", &lib),
            ("app/inc/a.php", &a),
            ("app/inc/b.php", &b),
            ("app/inc/c.php", &c),
            ("app/inc/d.php", &d),
        ]);
        assert_eq!(imports_of(&p, "app/index.php"), strs(&["app/inc/a.php", "app/inc/b.php", "app/inc/c.php", "app/inc/d.php", "app/lib.php"]));
    }

    #[test]
    fn climbs_a_directory_for_dirname_dir_dirname_file_2_and_a_dot_dot_in_the_literal() {
        let (a, b, c, d) = (func("a_fn"), func("b_fn"), func("c_fn"), func("d_fn"));
        let p = index(&[
            (
                "app/web/index.php",
                &lines(&[
                    "<?php",
                    "require dirname(__DIR__) . '/config/a.php';",
                    "require dirname(__FILE__, 2) . '/config/b.php';",
                    "require __DIR__ . '/../config/c.php';",
                    "require dirname(__DIR__, 2) . '/shared/d.php';",
                    "",
                ]),
            ),
            ("app/config/a.php", &a),
            ("app/config/b.php", &b),
            ("app/config/c.php", &c),
            ("shared/d.php", &d),
        ]);
        assert_eq!(imports_of(&p, "app/web/index.php"), strs(&["app/config/a.php", "app/config/b.php", "app/config/c.php", "shared/d.php"]));
    }

    #[test]
    fn links_nothing_for_a_path_built_at_run_time_a_missing_file_or_one_leaving_the_project() {
        let (a, nested) = (func("a_fn"), func("nested_fn"));
        let p = index(&[
            (
                "index.php",
                &lines(&[
                    "<?php",
                    "require_once $_SERVER['DOCUMENT_ROOT'] . '/inc/a.php';",
                    "require_once $base . '/inc/a.php';",
                    "require_once __DIR__ . \"/inc/{$name}.php\";",
                    "require_once __DIR__ . 'inc/a.php';",
                    "require_once __DIR__ . '/inc/missing.php';",
                    "require_once dirname(__DIR__) . '/outside.php';",
                    "require_once dirname(__FILE__, $n) . '/inc/a.php';",
                    "",
                ]),
            ),
            ("inc/a.php", &a),
            ("inc/b/a.php", &nested),
        ]);
        assert_eq!(imports_of(&p, "index.php"), Vec::<String>::new());
    }

    #[test]
    fn folds_directory_separator_and_further_literals_and_the_fully_qualified_dirname() {
        let (c, e, b) = (func("c_fn"), func("e_fn"), func("b_fn"));
        let p = index(&[
            (
                "app/web/index.php",
                &lines(&[
                    "<?php",
                    "require __DIR__ . DIRECTORY_SEPARATOR . 'c.php';",
                    "require __DIR__ . '/inc/' . 'e.php';",
                    "require \\dirname(__DIR__) . '/b.php';",
                    "",
                ]),
            ),
            ("app/web/c.php", &c),
            ("app/web/inc/e.php", &e),
            ("app/b.php", &b),
        ]);
        assert_eq!(imports_of(&p, "app/web/index.php"), strs(&["app/b.php", "app/web/c.php", "app/web/inc/e.php"]));
    }

    #[test]
    fn links_exactly_the_path_written_never_one_with_php_guessed_onto_it() {
        let (config, settings, k) = (func("config_fn"), func("settings_fn"), func("k_fn"));
        let p = index(&[
            (
                "app/index.php",
                &lines(&["<?php", "require __DIR__ . '/config';", "require __DIR__ . '/settings.local';", "require __DIR__ . '/inc/k.inc';", ""]),
            ),
            ("app/config.php", &config),
            ("lib/config.php", "<?php\nclass config {}\n"),
            ("app/settings.local.php", &settings),
            ("app/inc/k.inc.php", &k),
        ]);
        assert_eq!(imports_of(&p, "app/index.php"), Vec::<String>::new());
    }

    #[test]
    fn reads_a_levels_argument_as_php_does_decimal_at_least_1_a_trailing_comma_allowed() {
        let (zero, zero_up, two, here) = (func("zero_fn"), func("zero_up_fn"), func("two_fn"), func("here_fn"));
        let p = index(&[
            (
                "app/web/index.php",
                &lines(&[
                    "<?php",
                    "require dirname(__FILE__, 01) . '/zero.php';",
                    "require dirname(__DIR__, 0) . '/zero.php';",
                    "require dirname(__FILE__, 2,) . '/two.php';",
                    "require dirname(__FILE__,) . '/here.php';",
                    "",
                ]),
            ),
            ("app/web/zero.php", &zero),
            ("app/zero.php", &zero_up),
            ("app/two.php", &two),
            ("app/web/here.php", &here),
        ]);
        assert_eq!(imports_of(&p, "app/web/index.php"), strs(&["app/two.php", "app/web/here.php"]));
    }

    #[test]
    fn leaves_an_unqualified_dirname_alone_where_the_file_declares_or_imports_one_of_its_own() {
        let (d, e) = (func("d_fn"), func("e_fn"));
        let p = index(&[
            (
                "app/declared.php",
                "<?php\nnamespace App;\nfunction dirname($p) { return '/srv/shared'; }\nrequire dirname(__FILE__) . '/d.php';\nrequire \\dirname(__FILE__) . '/e.php';\n",
            ),
            ("app/imported.php", "<?php\nnamespace App;\nuse function Foo\\{dirname};\nrequire dirname(__FILE__) . '/d.php';\n"),
            ("app/listed.php", "<?php\nnamespace App;\nuse function Foo\\bar, Foo\\dirname;\nrequire dirname(__FILE__) . '/d.php';\n"),
            ("app/mixed.php", "<?php\nnamespace App;\nuse Foo\\ { Bar, function dirname };\nrequire dirname(__FILE__) . '/d.php';\n"),
            ("app/d.php", &d),
            ("app/e.php", &e),
        ]);
        assert_eq!(imports_of(&p, "app/declared.php"), strs(&["app/e.php"]));
        for f in ["imported", "listed", "mixed"] {
            assert_eq!(imports_of(&p, &format!("app/{f}.php")), Vec::<String>::new(), "{f}");
        }
    }

    #[test]
    fn still_takes_the_built_in_dirname_past_a_method_a_comment_an_alias_or_a_global_import_of_that_name() {
        let (d, up) = (func("d_fn"), func("up_fn"));
        let p = index(&[
            ("app/method.php", "<?php\nrequire dirname(__FILE__) . '/d.php';\nclass Fs { public function dirname($p) {} }\n"),
            ("app/comment.php", "<?php\n// function dirname() polyfill lived here\nrequire dirname(__FILE__) . '/d.php';\n"),
            ("app/alias.php", "<?php\nnamespace App;\nuse function Foo\\dirname as dn;\nrequire dirname(__FILE__) . '/d.php';\n"),
            ("app/global.php", "<?php\nnamespace App;\nuse function dirname;\nrequire dirname(__DIR__) . '/up.php';\n"),
            ("app/d.php", &d),
            ("up.php", &up),
        ]);
        for f in ["method", "comment", "alias"] {
            assert_eq!(imports_of(&p, &format!("app/{f}.php")), strs(&["app/d.php"]), "{f}");
        }
        assert_eq!(imports_of(&p, "app/global.php"), strs(&["up.php"]));
    }

    #[test]
    fn loads_a_plain_dot_slash_or_dot_dot_slash_literal_exactly_as_written_too_as_php_does() {
        // main guessed `.php` onto these; PHP loads a file literally named `config`.
        let (config, helpers, setup) = (func("config_fn"), func("helpers_fn"), func("setup_fn"));
        let p = index(&[
            ("app/index.php", "<?php\nrequire './config';\ninclude '../lib/helpers';\ninclude 'inc/setup';\n"),
            ("app/config.php", &config),
            ("lib/helpers.php", &helpers),
            ("app/inc/setup.php", &setup),
        ]);
        assert_eq!(imports_of(&p, "app/index.php"), strs(&["app/inc/setup.php"]));
    }

    #[test]
    fn does_not_take_a_same_named_file_elsewhere_for_one_the_path_does_not_reach() {
        let a = func("a_fn");
        let p = index(&[("app/index.php", "<?php\nrequire_once __DIR__ . '/inc/a.php';\n"), ("other/inc/a.php", &a)]);
        assert_eq!(imports_of(&p, "app/index.php"), Vec::<String>::new());
    }
}

/// Upstream 8fb8b91d (`laravel-route-controller-imports.test.ts`, #2975, #3292): a route's
/// controller is the class PHP resolves the written name to in the routes file, through its
/// `use` imports, aliases, group uses, namespace uses or a leading `\`.
mod laravel_route_controller_imports {
    use crate::*;
    use std::collections::HashMap;
    use std::sync::OnceLock;

    fn controller(ns: &str, name: &str, methods: &[&str]) -> String {
        let body: Vec<String> = methods.iter().map(|m| format!("    public function {m}($id = null) {{ return '{ns}'; }}")).collect();
        format!("<?php\n\nnamespace {ns};\n\nclass {name}\n{{\n{}\n}}\n", body.join("\n"))
    }

    fn routes(head: &str, body: &str) -> String {
        format!("<?php\n\n{head}\nuse Illuminate\\Support\\Facades\\Route;\n\n{body}\n")
    }

    /// Every route's outgoing edges' targets, `name file`, by route name.
    fn served() -> &'static HashMap<String, Vec<String>> {
        static S: OnceLock<HashMap<String, Vec<String>>> = OnceLock::new();
        S.get_or_init(|| {
            let files: Vec<(String, String)> = vec![
                ("artisan".into(), "#!/usr/bin/env php\n".into()),
                ("composer.json".into(), r#"{"require":{"laravel/framework":"^11.0"}}"#.into()),
                ("app/Http/Controllers/UserController.php".into(), controller("App\\Http\\Controllers", "UserController", &["show", "index"])),
                (
                    "app/Http/Controllers/Admin/UserController.php".into(),
                    controller("App\\Http\\Controllers\\Admin", "UserController", &["show", "index"]),
                ),
                ("app/Http/Controllers/ShowDashboard.php".into(), controller("App\\Http\\Controllers", "ShowDashboard", &["__invoke"])),
                (
                    "app/Http/Controllers/Admin/ShowDashboard.php".into(),
                    controller("App\\Http\\Controllers\\Admin", "ShowDashboard", &["__invoke"]),
                ),
                // #2975: a plain use, and an alias.
                (
                    "routes/plain.php".into(),
                    routes(
                        "use App\\Http\\Controllers\\Admin\\UserController;",
                        "Route::get('/plain/{id}', [UserController::class, 'show']);\nRoute::resource('plain-users', UserController::class);",
                    ),
                ),
                (
                    "routes/alias.php".into(),
                    routes("use App\\Http\\Controllers\\Admin\\UserController as AdminUsers;", "Route::get('/alias/{id}', [AdminUsers::class, 'show']);"),
                ),
                // #3292: a group use, a namespace use and a fully qualified name.
                (
                    "routes/group.php".into(),
                    routes(
                        "use App\\Http\\Controllers\\{Admin\\UserController, Admin\\ShowDashboard as Dashboard};",
                        "Route::get('/group/{id}', [UserController::class, 'show']);\nRoute::get('/group-dashboard', Dashboard::class);",
                    ),
                ),
                (
                    "routes/nsuse.php".into(),
                    routes("use App\\Http\\Controllers\\Admin;", "Route::get('/nsuse/{id}', [Admin\\UserController::class, 'show']);"),
                ),
                (
                    "routes/fq.php".into(),
                    routes(
                        "",
                        "Route::get('/fq/{id}', [\\App\\Http\\Controllers\\Admin\\UserController::class, 'show']);\nRoute::resource('fq-users', \\App\\Http\\Controllers\\Admin\\UserController::class);",
                    ),
                ),
                // A comma list of uses.
                (
                    "routes/listed.php".into(),
                    "<?php\n\nuse App\\Http\\Controllers\\Admin\\UserController, Illuminate\\Support\\Facades\\Route;\n\nRoute::get('/listed/{id}', [UserController::class, 'index']);\n".into(),
                ),
                // The top-level controller imported, and no import at all: the convention.
                (
                    "routes/top.php".into(),
                    routes("use App\\Http\\Controllers\\UserController;", "Route::get('/imported-top/{id}', [UserController::class, 'show']);"),
                ),
                (
                    "routes/web.php".into(),
                    routes(
                        "",
                        "Route::get('/top/{id}', [UserController::class, 'show']);\nRoute::get('/rel/{id}', [Admin\\UserController::class, 'index']);\nRoute::get('/str/{id}', 'Admin\\UserController@show');",
                    ),
                ),
            ];
            let refs: Vec<(&str, &str)> = files.iter().map(|(a, b)| (a.as_str(), b.as_str())).collect();
            let p = index(&refs);
            let mut out = HashMap::new();
            for route in p.by_kinds(&[NodeKind::Route]) {
                let targets: Vec<String> = p
                    .cg
                    .get_outgoing_edges(&route.id)
                    .unwrap()
                    .iter()
                    .map(|e| p.node_of(&e.target))
                    .map(|n| format!("{} {}", n.name, n.file_path))
                    .collect();
                out.entry(route.name.clone()).or_insert(targets);
            }
            out
        })
    }

    fn served_by(route: &str) -> Vec<String> {
        served().get(route).cloned().unwrap_or_else(|| panic!("{route} indexed"))
    }

    const ADMIN: &str = "app/Http/Controllers/Admin/UserController.php";
    const TOP: &str = "app/Http/Controllers/UserController.php";

    #[test]
    fn a_plain_use_and_an_aliased_use_reach_the_class_they_import() {
        assert_eq!(served_by("GET /plain/{id}"), vec![format!("show {ADMIN}")]);
        assert_eq!(served_by("GET /alias/{id}"), vec![format!("show {ADMIN}")]);
    }

    #[test]
    fn a_group_use_a_namespace_use_and_a_fully_qualified_name_reach_that_class() {
        for route in ["GET /group/{id}", "GET /nsuse/{id}", "GET /fq/{id}"] {
            assert_eq!(served_by(route), vec![format!("show {ADMIN}")], "{route}");
        }
        assert_eq!(served_by("GET /listed/{id}"), vec![format!("index {ADMIN}")]);
    }

    #[test]
    fn an_invokable_or_resource_controller_named_by_its_class_reaches_the_imported_class() {
        assert_eq!(served_by("GET /group-dashboard"), strs(&["ShowDashboard app/Http/Controllers/Admin/ShowDashboard.php"]));
        assert_eq!(served_by("resource:plain-users"), vec![format!("UserController {ADMIN}")]);
        assert_eq!(served_by("resource:fq-users"), vec![format!("UserController {ADMIN}")]);
    }

    #[test]
    fn keeps_the_controllers_root_convention_for_a_name_the_file_does_not_import() {
        assert_eq!(served_by("GET /imported-top/{id}"), vec![format!("show {TOP}")]);
        assert_eq!(served_by("GET /top/{id}"), vec![format!("show {TOP}")]);
        assert_eq!(served_by("GET /rel/{id}"), vec![format!("index {ADMIN}")]);
        assert_eq!(served_by("GET /str/{id}"), vec![format!("show {ADMIN}")]);
    }
}

/// Upstream b4be1c70 (`php-legacy-string-offsets.test.ts`, #3299): a pre-8.0 brace string offset
/// (`$code{0}`) no longer drops the function around it. The case on the rewrite itself
/// (`preParse`) lands with the fix as a unit test in codegraph-extract, where `pre_parse` lives.
mod legacy_string_offsets {
    use crate::*;

    const CURLY: &str = "<?php\nfunction helper($v)\n{\n    return $v;\n}\n\nfunction first_two($code)\n{\n    $a = $code{0} . $code{1};\n    return helper($a);\n}\n\nfunction after()\n{\n    return helper(2);\n}\n";

    const SHAPES: &str = "<?php\nclass Name\n{\n    private $name = 'x';\n\n    public function initial()\n    {\n        return strtoupper($this->name{0}) . $this->tail();\n    }\n\n    public function tail()\n    {\n        $s = $this->name;\n        return $s{strlen($s) - 1} . $s{$s{0}};\n    }\n}\n";

    fn project() -> Project {
        index(&[("curly.php", CURLY), ("shapes.php", SHAPES)])
    }

    #[test]
    fn keeps_the_function_around_a_brace_offset_and_gives_it_its_own_calls() {
        let p = &project();
        let mut fns: Vec<(String, u32, u32)> = p
            .in_file("curly.php")
            .into_iter()
            .filter(|n| n.kind == NodeKind::Function)
            .map(|n| (n.name, n.start_line, n.end_line))
            .collect();
        fns.sort_by_key(|f| f.1);
        assert_eq!(fns, vec![("helper".to_string(), 2, 5), ("first_two".to_string(), 7, 11), ("after".to_string(), 13, 16)]);
        let helper = p.in_file("curly.php").into_iter().find(|n| n.name == "helper").unwrap();
        let mut callers: Vec<(NodeKind, String)> =
            p.incoming(&helper.id, &[EdgeKind::Calls]).iter().map(|e| p.node_of(&e.source)).map(|n| (n.kind, n.name)).collect();
        callers.sort_by(|a, b| a.1.cmp(&b.1));
        assert_eq!(callers, vec![(NodeKind::Function, "after".to_string()), (NodeKind::Function, "first_two".to_string())]);
    }

    #[test]
    fn reads_a_property_an_expression_and_a_nested_offset_too() {
        let p = &project();
        assert_eq!(p.calls_from_file("shapes.php").iter().filter(|c| *c == "initial -> shapes.php:Name::tail").count(), 1);
        let mut methods: Vec<String> = p.in_file("shapes.php").into_iter().filter(|n| n.kind == NodeKind::Method).map(|n| n.name).collect();
        methods.sort();
        assert_eq!(methods, strs(&["initial", "tail"]));
    }
}

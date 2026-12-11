//! C#: upstream 1a161dc9 (ASP.NET attribute routes), 70decd12 and 9253fea5.

/// Upstream 1a161dc9 (`aspnet-attribute-routes.test.ts`, #2905): ASP.NET attribute routing read as
/// ASP.NET Core builds it.
mod aspnet_attribute_routes {
    use crate::*;
    use codegraph_resolve::frameworks::csharp::AspnetResolver;
    use codegraph_resolve::types::FrameworkResolver;

    /// `<line> <route name> -> <handler>` for every route extract() gives a file.
    fn routes(file: &str, src: &str) -> Vec<String> {
        let result = AspnetResolver.extract(file, src).unwrap_or_default();
        result
            .nodes
            .iter()
            .map(|n| {
                let handler = result.references.iter().find(|r| r.from_node_id == n.id).map(|r| r.reference_name.as_str()).unwrap_or("?");
                format!("{} {} -> {handler}", n.start_line, n.name)
            })
            .collect()
    }

    /// The issue's two files.
    const ORDERS: &str = r#"using Microsoft.AspNetCore.Mvc;

[ApiController]
[Route("api/[controller]")]
public class OrdersController : ControllerBase
{
    [HttpGet]
    public IActionResult List() => Ok();

    [HttpGet("{id}")]
    public IActionResult Get(int id) => Ok();

    [HttpPost]
    [Route("import")]
    public IActionResult Import() => Ok();

    [HttpGet()]
    public IActionResult Count() => Ok();

    [HttpPut("{id}"), Produces("application/json")]
    public IActionResult Update(int id) => Ok();

    [AcceptVerbs("GET", "HEAD")]
    [Route("ping")]
    public IActionResult Ping() => Ok();

    [HttpGet("~/health")]
    public IActionResult Health() => Ok();

    [HttpGet("[action]")]
    public IActionResult Stats() => Ok();
}
"#;

    const CATALOG: &str = r#"using Microsoft.AspNetCore.Mvc;

[Route("api/v{version:apiVersion}/products")]
[Route("api/products")]
public class ProductsController : Controller
{
    [HttpGet("{id}")]
    public IActionResult Get(int id) => Ok();
}

[Route("api/brands")]
public class BrandsController : Controller
{
    [HttpGet("{id}")]
    public IActionResult Get(int id) => Ok();

    [HttpHead("{id}")]
    public IActionResult Exists(int id) => Ok();
}
"#;

    #[test]
    fn names_the_issues_routes_as_aspnet_core_serves_them() {
        assert_eq!(
            routes("Controllers/OrdersController.cs", ORDERS),
            strs(&[
                "7 GET /api/Orders -> List",
                "10 GET /api/Orders/{id} -> Get",
                "14 POST /api/Orders/import -> Import",
                "17 GET /api/Orders -> Count",
                "20 PUT /api/Orders/{id} -> Update",
                "24 GET /api/Orders/ping -> Ping",
                "24 HEAD /api/Orders/ping -> Ping",
                "27 GET /health -> Health",
                "30 GET /api/Orders/Stats -> Stats",
            ])
        );
    }

    #[test]
    fn gives_each_class_its_own_templates_all_of_them() {
        assert_eq!(
            routes("Controllers/CatalogControllers.cs", CATALOG),
            strs(&[
                "7 GET /api/v{version:apiVersion}/products/{id} -> Get",
                "7 GET /api/products/{id} -> Get",
                "14 GET /api/brands/{id} -> Get",
                "17 HEAD /api/brands/{id} -> Exists",
            ])
        );
    }

    #[test]
    fn reads_verbs_names_and_templates_as_aspnet_core_combines_them() {
        let src = r#"namespace App.Controllers
{
    [Area("Admin")]
    [Route("[area]/[controller]")]
    public sealed class UsersController : Controller
    {
        [HttpGet("a")]
        [HttpPost]
        public IActionResult Both() => Ok();

        [HttpGet(Name = "List")]
        public async Task<ActionResult<IEnumerable<User>>> ListAsync() => Ok();

        [HttpOptions("[action]")]
        [ActionName("Opts")]
        public IActionResult Options() => Ok();

        [HttpGet("[action]")]
        public Task<IActionResult> ExportAsync() => Ok();

        [Microsoft.AspNetCore.Mvc.HttpDeleteAttribute(template: "{id:int}")]
        public IActionResult Remove(int id) => Ok();

        [Route("any")]
        public IActionResult Anything() => Ok();

        [HttpGet(Routes.Report)]
        public IActionResult Report() => Ok();

        [NonAction]
        [HttpGet("helper")]
        public IActionResult Helper() => Ok();

        [JsonIgnore]
        public string Name { get; set; }

        public IActionResult Create([FromBody] User user, [FromQuery(Name = "x")] string x) => Ok();

        public class Nested
        {
            [HttpGet("inner")]
            public void Inner() { }
        }
    }
}
"#;
        assert_eq!(
            routes("Controllers/UsersController.cs", src),
            strs(&[
                "7 GET /Admin/Users/a -> Both",
                "8 POST /Admin/Users -> Both",
                // `ListAsync` is the action `List`; `Name` makes a route of the controller's template.
                "11 GET /Admin/Users -> ListAsync",
                // `[action]` is the `[ActionName]`, or the method's name without `Async`.
                "14 OPTIONS /Admin/Users/Opts -> Options",
                "18 GET /Admin/Users/Export -> ExportAsync",
                "21 DELETE /Admin/Users/{id:int} -> Remove",
                // A `[Route]` with no verb attribute serves every verb.
                "24 ANY /Admin/Users/any -> Anything",
                // A nested class is a class of its own, with no template.
                "41 GET /inner -> Inner",
            ])
        );
    }

    #[test]
    fn keeps_an_action_outside_any_class_and_skips_commented_attributes() {
        let src = "\n// [HttpGet(\"/fake\")]\n/* [Route(\"api/[controller]\")] */\n[HttpGet(\"/users\")]\npublic IActionResult ListUsers() { return Ok(); }\n";
        assert_eq!(routes("UserController.cs", src), strs(&["4 GET /users -> ListUsers"]));
    }

    #[test]
    fn reads_past_preprocessor_lines_around_attributes() {
        let src = r#"[Route("api/[controller]")]
public class ItemsController : ControllerBase
{
    #region Queries

    [HttpGet]
    public IActionResult List() => Ok();

#if DEBUG
    [HttpGet("debug")]
#endif
    public IActionResult Debug() => Ok();

    [HttpDelete("{id}")]
    #pragma warning disable CS1998
    public async Task<IActionResult> Remove(int id) => Ok();
    #pragma warning restore CS1998

    #endregion
}
"#;
        assert_eq!(
            routes("Controllers/ItemsController.cs", src),
            strs(&["6 GET /api/Items -> List", "10 GET /api/Items/debug -> Debug", "14 DELETE /api/Items/{id} -> Remove"])
        );
    }

    fn base_project() -> Project {
        index(&[
            (
                "App.csproj",
                "<Project Sdk=\"Microsoft.NET.Sdk.Web\"><PropertyGroup><TargetFramework>net8.0</TargetFramework></PropertyGroup></Project>\n",
            ),
            (
                "Api/BaseApiController.cs",
                "using Microsoft.AspNetCore.Mvc;\n\nnamespace App.Api;\n\n[ApiController]\n[Route(\"[controller]\")]\npublic class BaseApiController : ControllerBase\n{\n}\n\npublic class VersionedController : BaseApiController\n{\n}\n",
            ),
            (
                "Api/Controllers/AudioController.cs",
                r#"using Microsoft.AspNetCore.Mvc;

namespace App.Api.Controllers;

public class AudioController : VersionedController
{
    [HttpGet("{itemId}/stream", Name = "GetAudioStream")]
    [HttpHead("{itemId}/stream", Name = "HeadAudioStream")]
    public IActionResult GetAudioStream(string itemId) => Ok();

    [HttpGet]
    public IActionResult Root() => Ok();

    [HttpGet("~/ping")]
    public IActionResult Ping() => Ok();
}
"#,
            ),
            (
                "Api/Controllers/SystemController.cs",
                "using Microsoft.AspNetCore.Mvc;\n\nnamespace App.Api.Controllers;\n\n[Route(\"System/Info\")]\npublic class SystemController : BaseApiController\n{\n    [HttpGet(\"Public\")]\n    public IActionResult Public() => Ok();\n}\n",
            ),
        ])
    }

    /// `<route name> -> <handler>` for every route of a file, sorted.
    fn routes_of(p: &Project, file: &str) -> Vec<String> {
        let mut out: Vec<String> = p
            .in_file(file)
            .into_iter()
            .filter(|n| n.kind == NodeKind::Route)
            .map(|n| {
                let targets: Vec<String> = p.cg.get_outgoing_edges(&n.id).unwrap().iter().map(|e| p.node_of(&e.target).name).collect();
                format!("{} -> {}", n.name, targets.join(","))
            })
            .collect();
        out.sort();
        out
    }

    #[test]
    fn a_controller_with_no_route_takes_its_nearest_bases_template_two_levels_and_a_file_away() {
        let p = base_project();
        assert_eq!(
            routes_of(&p, "Api/Controllers/AudioController.cs"),
            strs(&[
                "GET /Audio -> Root",
                "GET /Audio/{itemId}/stream -> GetAudioStream",
                "GET /ping -> Ping",
                "HEAD /Audio/{itemId}/stream -> GetAudioStream",
            ])
        );
        // A controller's own [Route] replaces its base's.
        assert_eq!(routes_of(&p, "Api/Controllers/SystemController.cs"), strs(&["GET /System/Info/Public -> Public"]));
    }
}

/// Upstream 70decd12 (`csharp-extension-receivers.test.ts`, #2906): a C# call of a method the
/// receiver's type doesn't declare is a call of the extension method whose `this` parameter takes
/// that type. Upstream runs it on both of its parser backends; this port has one.
mod csharp_extension_receivers {
    use crate::*;
    use std::sync::OnceLock;

    const EXT: &str = r#"using System.Collections.Generic;

namespace App;

public interface IMailer { }

public class Mailer : IMailer { }

public class Queue { }

public static class TextExtensions
{
    public static string Shout(this string text) => text;
    public static int Twice(this int n) => n * 2;
}

public static class MailerExtensions
{
    public static void Shout(this Mailer mailer) { }
    public static void Drain(this Queue queue) { }
    public static void Drain(this Mailer mailer, int n) { }
    public static void Ping(this IMailer mailer) { }
    public static void Tag<T>(this T item, string tag) { }
}
"#;

    const HIDDEN: &str = "namespace Other;\n\npublic static class HiddenExtensions\n{\n    public static void Ping(this App.Mailer mailer, int times) { }\n}\n";

    const CONSUMER: &str = r#"namespace App;

public class Consumer
{
    private readonly Mailer _mailer = new Mailer();

    public string Literal() => "hi".Shout();
    public int Number() => 21.Twice();
    public string Local() { string s = "x"; return s.Shout(); }
    public void OnMailer() { _mailer.Shout(); }
    public void DrainQueue(Queue q) { q.Drain(); }
    public void DrainMailer() { _mailer.Drain(3); }
    public void Interface() { _mailer.Ping(); }
    public void Generic() { _mailer.Tag("x"); }
    public string Trim(string s) => s.Trim();
}
"#;

    /// `<line> <qualified>` for every call each Consumer method makes, indexed once.
    fn calls(name: &str) -> Vec<String> {
        static CALLS: OnceLock<Vec<(String, Vec<String>)>> = OnceLock::new();
        let all = CALLS.get_or_init(|| {
            let p = index(&[
                (
                    "App.csproj",
                    "<Project Sdk=\"Microsoft.NET.Sdk\"><PropertyGroup><TargetFramework>net8.0</TargetFramework><Nullable>enable</Nullable></PropertyGroup></Project>\n",
                ),
                ("Ext.cs", EXT),
                ("Other/Hidden.cs", HIDDEN),
                ("Consumer.cs", CONSUMER),
            ]);
            p.in_file("Consumer.cs")
                .into_iter()
                .filter(|n| n.kind == NodeKind::Method)
                .map(|m| {
                    let mut out: Vec<String> = p
                        .out(&m.id, &[EdgeKind::Calls])
                        .iter()
                        .map(|e| {
                            let t = p.node_of(&e.target);
                            format!("{} {}", t.start_line, t.qualified_name)
                        })
                        .collect();
                    out.sort();
                    (m.name, out)
                })
                .collect()
        });
        all.iter().find(|(n, _)| n == name).unwrap_or_else(|| panic!("no method {name}")).1.clone()
    }

    #[test]
    fn links_a_call_on_a_literal_to_the_extension_that_takes_its_type() {
        assert_eq!(calls("Literal"), strs(&["13 App::TextExtensions::Shout"]));
        assert_eq!(calls("Number"), strs(&["14 App::TextExtensions::Twice"]));
    }

    #[test]
    fn picks_the_extension_by_the_receivers_declared_type_not_by_its_name_alone() {
        assert_eq!(calls("Local"), strs(&["13 App::TextExtensions::Shout"]));
        assert_eq!(calls("OnMailer"), strs(&["19 App::MailerExtensions::Shout"]));
        assert_eq!(calls("DrainQueue"), strs(&["20 App::MailerExtensions::Drain"]));
        assert_eq!(calls("DrainMailer"), strs(&["21 App::MailerExtensions::Drain"]));
    }

    #[test]
    fn reaches_one_for_an_interface_the_type_implements_or_any_type_but_not_one_in_an_unused_namespace() {
        assert_eq!(calls("Interface"), strs(&["22 App::MailerExtensions::Ping"]));
        assert_eq!(calls("Generic"), strs(&["23 App::MailerExtensions::Tag"]));
    }

    #[test]
    fn links_nothing_for_a_strings_own_method() {
        assert_eq!(calls("Trim"), Vec::<String>::new());
    }

    /// One extension class copied into two projects, as .NET Aspire's ServiceDefaults template leaves it.
    const SERVICE_DEFAULTS: &str = "namespace Microsoft.Extensions.Hosting;\n\npublic static class Extensions\n{\n    public static TBuilder AddServiceDefaults<TBuilder>(this TBuilder builder) where TBuilder : IHostApplicationBuilder\n    {\n        builder.ConfigureTelemetry();\n        return builder;\n    }\n\n    public static TBuilder ConfigureTelemetry<TBuilder>(this TBuilder builder) where TBuilder : IHostApplicationBuilder => builder;\n}\n";

    #[test]
    fn links_each_call_to_its_own_projects_copy() {
        let program = "using Microsoft.Extensions.Hosting;\n\nnamespace B.Web;\n\npublic class Builder { }\n\npublic static class Program\n{\n    public static void Main(Builder builder)\n    {\n        builder.AddServiceDefaults();\n    }\n}\n";
        let p = index(&[
            ("A/A.ServiceDefaults/Extensions.cs", SERVICE_DEFAULTS),
            ("B/B.ServiceDefaults/Extensions.cs", SERVICE_DEFAULTS),
            ("B/B.Web/Program.cs", program),
        ]);
        let calls_in = |file: &str, name: &str| -> Vec<String> {
            let m = p.in_file(file).into_iter().find(|n| n.name == name && n.kind == NodeKind::Method).unwrap_or_else(|| panic!("{file} {name}"));
            let mut out: Vec<String> = p
                .out(&m.id, &[EdgeKind::Calls])
                .iter()
                .map(|e| {
                    let t = p.node_of(&e.target);
                    format!("{}::{}", t.file_path, t.name)
                })
                .collect();
            out.sort();
            out
        };
        assert_eq!(calls_in("A/A.ServiceDefaults/Extensions.cs", "AddServiceDefaults"), strs(&["A/A.ServiceDefaults/Extensions.cs::ConfigureTelemetry"]));
        assert_eq!(calls_in("B/B.ServiceDefaults/Extensions.cs", "AddServiceDefaults"), strs(&["B/B.ServiceDefaults/Extensions.cs::ConfigureTelemetry"]));
        assert_eq!(calls_in("B/B.Web/Program.cs", "Main"), strs(&["B/B.ServiceDefaults/Extensions.cs::AddServiceDefaults"]));
    }
}

/// Upstream 9253fea5 (`csharp-method-groups.test.ts`, #2906): a C# method group through a receiver
/// (`Task.Run(worker.Run)`, `Action later = worker.Run;`) names a method as a value, kept with its
/// receiver, and links the method of the receiver's declared type (or of the type it names), or
/// nothing.
mod csharp_method_groups {
    use crate::*;
    use codegraph_types::{Language, ReferenceKind};

    const CONSUMER: &str = r#"using System;
using System.Threading.Tasks;

namespace App;

public class Worker
{
    public string Name { get; set; } = "";
    public void Run() { }
    public static void Tick() { }
}

public class Runner
{
    public void Run() { }
}

public class Consumer
{
    private readonly Worker _worker = new Worker();

    public Task MethodGroupArgument()
    {
        var worker = new Worker();
        return Task.Run(worker.Run);
    }

    public Action MethodGroupAssignment()
    {
        var worker = new Worker();
        Action later = worker.Run;
        return later;
    }

    public void Field() { Task.Run(this._worker.Run); }

    public void Static() { Task.Run(Worker.Tick); }

    public string Property(Worker w) { var name = w.Name; return name; }

    public void Keyword(string s) { Func<string> f = s.Trim; }
}
"#;

    #[test]
    fn method_groups_through_a_receiver_are_recorded_with_it() {
        let mut refs: Vec<String> = codegraph_extract::extract_source("Consumer.cs", CONSUMER, Language::CSharp)
            .expect("extracts")
            .unresolved_references
            .iter()
            .filter(|r| r.reference_kind == ReferenceKind::FunctionRef)
            .map(|r| format!("{} {}:{}", r.reference_name, r.line, r.column))
            .collect();
        refs.sort();
        let mut want = strs(&["Worker.Tick 37:43", "_worker.Run 35:48", "w.Name 39:52", "worker.Run 25:31", "worker.Run 31:30", "s.Trim 41:55"]);
        want.sort();
        assert_eq!(refs, want);
    }

    #[test]
    fn links_worker_run_to_workers_run_never_runners_and_a_property_read_or_a_strings_method_to_nothing() {
        let p = index(&[
            (
                "App.csproj",
                "<Project Sdk=\"Microsoft.NET.Sdk\"><PropertyGroup><TargetFramework>net8.0</TargetFramework></PropertyGroup></Project>\n",
            ),
            ("Consumer.cs", CONSUMER),
        ]);
        let mut out: Vec<String> = Vec::new();
        for m in p.in_file("Consumer.cs").into_iter().filter(|n| n.kind == NodeKind::Method && n.qualified_name.contains("Consumer::")) {
            for e in p.out(&m.id, &[EdgeKind::References]) {
                let t = p.node_of(&e.target);
                if t.kind == NodeKind::Method {
                    out.push(format!("{} -> {}", m.name, t.qualified_name));
                }
            }
        }
        out.sort();
        assert_eq!(
            out,
            strs(&[
                "Field -> App::Worker::Run",
                "MethodGroupArgument -> App::Worker::Run",
                "MethodGroupAssignment -> App::Worker::Run",
                "Static -> App::Worker::Tick",
            ])
        );
    }
}

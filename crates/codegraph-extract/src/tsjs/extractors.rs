//! The extract_* family — continuation of the Walker impl (see mod.rs for the
//! porting contract). Each function mirrors its namesake in
//! src/extraction/tree-sitter.ts; TS-file line references are as of the R2
//! port. Bug-for-bug fidelity is deliberate — fix the TS side first.

use crate::textutil as util;
use super::{
    body_of, is_builtin_type, is_host_global_root, is_literal_receiver, is_object_member_function,
    is_react_hoc, is_sfc_script_host, is_static_object_key, is_variable_type, is_vue_collection_name, Extra, Scope,
    Variant, Walker,
};
use crate::buffers::edge_kind_index;
use std::collections::HashSet;
use crate::ts::Node;

/// What `constructor_member` finds (upstream bb0f254e, their #2966): the owner's row, kind and
/// name, the method's name, and whether it is static (`Ctor.m`, not `Ctor.prototype.m`).
pub(super) struct ConstructorMember {
    row: u32,
    kind: &'static str,
    owner: String,
    name: String,
    is_static: bool,
}

impl<'t> Walker<'t> {
    // --- extractFunction --------------------------------------------------------

    /// Extracts a function and walks its body. @param node: the function; @param name_override: the name it is known by, if not its own.
    pub(super) fn extract_function(&mut self, node: Node<'t>, name_override: Option<String>) {
        // `Ctor.prototype.m = function () {…}` / `Ctor.m = function () {…}`: a method of the
        // constructor (or class) the scope declares (#2966).
        if name_override.is_none() && matches!(node.kind(), "function_expression" | "arrow_function" | "generator_function") {
            if let Some(assignment) = node.parent().filter(|p| p.kind() == "assignment_expression") {
                if let Some(member) = self.constructor_member(assignment, node) {
                    self.extract_constructor_member(node, assignment, member);
                    return;
                }
            }
        }

        let mut name = name_override
            .clone()
            .unwrap_or_else(|| self.extract_name(node));

        // Arrow/function-expression values: resolve the name from the parent
        // variable_declarator (`export const useAuth = () => {}`), or from a
        // CommonJS export assignment (`exports.getItems = async () => {}`,
        // #1675). Mirrors TreeSitterExtractor.extractFunction.
        let mut common_js_export = false;
        if name_override.is_none()
            && name == "<anonymous>"
            && matches!(node.kind(), "arrow_function" | "function_expression" | "generator_function")
        {
            if let Some(parent) = node.parent() {
                if parent.kind() == "variable_declarator" {
                    if let Some(var_name) = parent.child_by_field_name("name") {
                        name = self.text(var_name).to_string();
                    }
                } else if parent.kind() == "assignment_expression" {
                    if let Some(export_name) = self.common_js_export_name(parent, node) {
                        name = export_name;
                        common_js_export = true;
                    }
                }
            }
        }
        if name == "<anonymous>" && self.variant.is_chain() && node.parent().is_some_and(|p| is_default_export(p, node)) {
            name = "default".to_string();
        }
        if name == "<anonymous>" {
            // Still walk the body: module wrappers hold named inner functions
            // and calls that would otherwise be lost (#528).
            let body = body_of(node);
            self.visit_parameter_defaults(node, body);
            if let Some(body) = body {
                self.visit_function_body(body);
            }
            return;
        }

        let extra = Extra {
            docstring: crate::docstring::preceding_docstring(node, self.src),
            signature: self.signature_of(node),
            visibility: self.visibility_of(node),
            // `commonJsExport || isExported?.()`: absent when the language has no hook.
            is_exported: if common_js_export || self.exported_member_fn == Some(node.id()) { Some(true) } else { self.exported_flag(node) },
            is_async: self.async_flag(node),
            is_static: self.is_static(node),
            ..Extra::default()
        };
        let Some(row) = self.create_node("function", &name, node, extra) else {
            return;
        };

        self.extract_type_annotations(node, row);
        self.extract_decorators_for(node, row);

        self.stack.push(Scope { row, kind: "function", name });
        self.visit_owned_body(node);
        self.stack.pop();
    }

    /// Walks the parameters' defaults and the body of a function that has a node. @param node: the function.
    fn visit_owned_body(&mut self, node: Node<'t>) {
        let around = self.body_of_fn.replace(node.id());
        let body = body_of(node);
        self.visit_parameter_defaults(node, body);
        if let Some(body) = body {
            self.visit_function_body(body);
        }
        self.body_of_fn = around;
    }

    /// Whether an object literal is what the function being walked returns: `=> ({…})` or `return {…}`, with a function among its members. @param object: the literal.
    pub(super) fn returned_by_walked_function(&self, object: Node<'t>) -> bool {
        let Some(function) = self.body_of_fn.filter(|_| self.owned_object_value(Some(object)).is_some()) else { return false };
        let mut below = object;
        let mut is_returned = false;
        while let Some(node) = below.parent() {
            match node.kind() {
                "parenthesized_expression" | "as_expression" | "satisfies_expression" if !is_returned => {}
                "return_statement" => is_returned = true,
                kind if super::is_function_type(kind) || kind == "method_definition" => {
                    let is_body = node.child_by_field_name("body").is_some_and(|b| b.id() == below.id());
                    return node.id() == function && is_body && (is_returned || kind == "arrow_function");
                }
                _ if !is_returned || super::is_class_node(self.variant, node) => return false,
                _ => {}
            }
            below = node;
        }
        false
    }

    /// Gives the functions of an object their nodes, under what is on the stack, and walks its other members. @param object: the literal.
    pub(super) fn extract_returned_members(&mut self, object: Node<'t>) {
        for i in 0..object.named_child_count() {
            let Some(member) = object.named_child(i) else { continue };
            match self.owned_member_function(member) {
                Some((function, name)) => self.extract_function(function, Some(name)),
                None => self.visit_function_body(member),
            }
        }
    }

    /// A parameter's default value is code the function runs, each time a
    /// call leaves that argument out (#2588). Each default, and a computed key
    /// in a destructured parameter, is walked as the body is, with the same
    /// scope on the stack; the names a parameter binds and its type annotation
    /// are not. A function with no body never runs. Mirrors
    /// TreeSitterExtractor.visitParameterDefaults.
    fn visit_parameter_defaults(&mut self, func: Node<'t>, body: Option<Node<'t>>) {
        let Some(body) = body.filter(|_| self.variant.is_chain()) else { return };
        // A class field holds its function: `onPick = (item = first()) => {…}`.
        let owner = if matches!(func.kind(), "public_field_definition" | "field_definition") {
            body.parent()
        } else {
            Some(func)
        };
        if let Some(params) = owner.and_then(|o| o.child_by_field_name("parameters")) {
            self.visit_pattern_defaults(params);
        }
    }

    /// The defaults in a parameter list or a destructuring pattern, in source order.
    /// @param node: parameter list or pattern node.
    fn visit_pattern_defaults(&mut self, node: Node<'t>) {
        stack_guard!();
        match node.kind() {
            "formal_parameters" | "object_pattern" | "array_pattern" | "rest_pattern" => {
                for i in 0..node.named_child_count() {
                    if let Some(child) = node.named_child(i) {
                        self.visit_pattern_defaults(child);
                    }
                }
            }
            "required_parameter" | "optional_parameter" => {
                let pattern = node.child_by_field_name("pattern");
                let value = node.child_by_field_name("value");
                if let (Some(p), Some(obj)) = (pattern, self.owned_object_value(value)) {
                    if p.kind() == "identifier" && self.extract_param_default_owner(p, obj, node) {
                        return;
                    }
                }
                if let (Some(p), Some(v)) = (pattern, value) {
                    if p.kind() == "identifier" && self.unwrap_paren_node(v).kind() == "class" && self.extract_name(self.unwrap_paren_node(v)) == "<anonymous>" {
                        self.extract_class(self.unwrap_paren_node(v));
                        return;
                    }
                }
                if let Some(pattern) = pattern {
                    self.visit_pattern_defaults(pattern);
                }
                if let Some(value) = value {
                    self.visit_function_body(value);
                }
            }
            "assignment_pattern" | "object_assignment_pattern" => {
                let left = node.child_by_field_name("left").or_else(|| node.named_child(0));
                let right = node.child_by_field_name("right").or_else(|| node.named_child(1));
                if let (Some(l), Some(obj)) = (left, self.owned_object_value(right)) {
                    if matches!(l.kind(), "identifier" | "shorthand_property_identifier_pattern") && self.extract_param_default_owner(l, obj, node) {
                        return;
                    }
                }
                if let (Some(l), Some(v)) = (left, right) {
                    if matches!(l.kind(), "identifier" | "shorthand_property_identifier_pattern") && self.unwrap_paren_node(v).kind() == "class" && self.extract_name(self.unwrap_paren_node(v)) == "<anonymous>" {
                        self.extract_class(self.unwrap_paren_node(v));
                        return;
                    }
                    if l.kind() == "array_pattern" && v.kind() == "array" && self.extract_array_pattern_owners(l, v, "variable", false, false, node) {
                        return;
                    }
                }
                if let Some(left) = left {
                    self.visit_pattern_defaults(left);
                }
                if let Some(right) = right {
                    self.visit_function_body(right);
                }
            }
            "pair_pattern" => {
                if let Some(key) = node.child_by_field_name("key").filter(|k| k.kind() == "computed_property_name") {
                    self.visit_function_body(key);
                }
                if let Some(value) = node.child_by_field_name("value").or_else(|| node.named_child(1)) {
                    self.visit_pattern_defaults(value);
                }
            }
            _ => {
                for i in 0..node.named_child_count() {
                    if let Some(child) = node.named_child(i) {
                        self.visit_pattern_defaults(child);
                    }
                }
            }
        }
    }

    /// Owner node for a parameter default object literal, members under it.
    /// @param name_node: parameter identifier; @param obj: owned object literal; @param span: owner span.
    fn extract_param_default_owner(&mut self, name_node: Node<'t>, obj: Node<'t>, span: Node<'t>) -> bool {
        let name = self.text(name_node).to_string();
        let extra = Extra {
            signature: Some(util::init_signature(self.text(obj))),
            is_exported: Some(false),
            not_value_target: true,
            ..Extra::default()
        };
        let Some(row) = self.create_node("variable", &name, span, extra) else { return false };
        self.extract_owned_object_members(obj, row, "variable", &name, false, false, false);
        true
    }

    /// The property a CommonJS export assignment binds a function to —
    /// `exports.NAME = <node>` / `module.exports.NAME = <node>` — or None for
    /// any other assignment. The node must be the assignment's whole
    /// right-hand side. Mirrors TreeSitterExtractor.commonJsExportName.
    fn common_js_export_name(&self, assignment: Node<'t>, value: Node<'t>) -> Option<String> {
        if !self.variant.is_chain() {
            return None;
        }
        let right = assignment.child_by_field_name("right")?;
        if right.start_byte() != value.start_byte() || right.end_byte() != value.end_byte() {
            return None;
        }
        let left = assignment.child_by_field_name("left")?;
        let object = match left.kind() {
            "member_expression" => left.child_by_field_name("object")?,
            // `exports["name"] = …` is the same export as `exports.name = …`; a computed
            // `exports[key]` or a template is not a name.
            "subscript_expression" => left.child_by_field_name("object")?,
            _ => return None,
        };
        if !matches!(self.text(object), "exports" | "module.exports") {
            return None;
        }
        if left.kind() == "member_expression" {
            let property = left.child_by_field_name("property")?;
            return (property.kind() == "property_identifier").then(|| self.text(property).to_string());
        }
        let index = left.child_by_field_name("index").or_else(|| left.named_child(1))?;
        if !matches!(index.kind(), "string" | "string_fragment") {
            return None;
        }
        let raw = self.text(index);
        let name = raw.trim_matches(|c| c == '"' || c == '\'' || c == '`');
        let valid = !name.is_empty()
            && name.chars().next().is_some_and(|c| c.is_ascii_alphabetic() || c == '_' || c == '$')
            && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '$');
        valid.then(|| name.to_string())
    }

    /// The function or class that a function assigned to `Ctor.prototype.m` or `Ctor.m` is a method of, when that is declared before it in the scope the assignment is written in; none for a constructor declared elsewhere, or in a generated or minified file.
    /// @param assignment: the assignment; @param value: its right-hand side.
    pub(super) fn constructor_member(&self, assignment: Node<'t>, value: Node<'t>) -> Option<ConstructorMember> {
        if !self.owns_object_literals() {
            return None;
        }
        let right = assignment.child_by_field_name("right")?;
        if right.start_byte() != value.start_byte() || right.end_byte() != value.end_byte() {
            return None;
        }
        let left = assignment.child_by_field_name("left")?;
        if left.kind() != "member_expression" {
            return None;
        }
        let property = left.child_by_field_name("property")?;
        if property.kind() != "property_identifier" {
            return None;
        }
        let name = self.text(property);
        if name == "prototype" {
            return None;
        }
        let object = left.child_by_field_name("object")?;
        let is_static = object.kind() != "member_expression";
        let (row, kind, owner) = if is_static { self.declared_owner(object) } else { self.prototype_owner(object) }?;
        Some(ConstructorMember { row, kind, owner, name: name.to_string(), is_static })
    }

    /// The function or class that a name stands for in the scope being walked: its row, kind and name. @param name: the name's node.
    fn declared_owner(&self, name: Node<'t>) -> Option<(u32, &'static str, String)> {
        if name.kind() != "identifier" {
            return None;
        }
        let owner = self.text(name).to_string();
        let &(row, kind) = self.scope_declarations.get(&(self.top_row(), owner.clone()))?;
        Some((row, kind, owner))
    }

    /// The constructor whose prototype `Ctor.prototype` is. @param target: what is written or assigned to.
    fn prototype_owner(&self, target: Node<'t>) -> Option<(u32, &'static str, String)> {
        let link = target.child_by_field_name("property")?;
        if target.kind() != "member_expression" || link.kind() != "property_identifier" || self.text(link) != "prototype" {
            return None;
        }
        self.declared_owner(target.child_by_field_name("object")?)
    }

    /// The functions of an object put in the place of a constructor's prototype, `Ctor.prototype = { run() {…} }`, are its methods as one hung on it by name is.
    /// @param obj: the object; @param row: the constructor's row; @param kind: its kind; @param owner: its name.
    fn extract_prototype_members(&mut self, obj: Node<'t>, row: u32, kind: &'static str, owner: &str) {
        self.maybe_capture_fn_refs(obj);
        for i in 0..obj.named_child_count() {
            let Some(member) = obj.named_child(i) else { continue };
            if let Some((function, name)) = self.owned_member_function(member) {
                self.extract_constructor_member(function, member, ConstructorMember { row, kind, owner: owner.to_string(), name, is_static: false });
            } else {
                self.visit_function_body(member);
            }
        }
    }

    /// Extracts a function assigned to `Ctor.prototype.m` or `Ctor.m` as method `m` of `Ctor`, contained by it and qualified under it as the method of a class is, and static for `Ctor.m`. Its body is walked under the method.
    /// @param node: the function; @param assignment: the assignment or the member it stands in; @param member: what it is a method of.
    fn extract_constructor_member(&mut self, node: Node<'t>, assignment: Node<'t>, member: ConstructorMember) {
        let statement = assignment.parent().filter(|p| p.kind() == "expression_statement").unwrap_or(assignment);
        let extra = Extra {
            docstring: crate::docstring::preceding_docstring(statement, self.src),
            signature: self.signature_of(node),
            visibility: self.visibility_of(node),
            is_async: self.async_flag(node),
            is_static: Some(member.is_static),
            ..Extra::default()
        };
        self.stack.push(Scope { row: member.row, kind: member.kind, name: member.owner });
        if let Some(row) = self.create_node("method", &member.name, node, extra) {
            self.extract_type_annotations(node, row);
            self.extract_decorators_for(node, row);
            self.stack.push(Scope { row, kind: "method", name: member.name });
            let body = body_of(node);
            self.visit_parameter_defaults(node, body);
            if let Some(body) = body {
                self.visit_function_body(body);
            }
            self.stack.pop();
        }
        self.stack.pop();
    }

    // --- reactComponentHoc / extractReactComponentNode (#841) --------------------

    /// Some(inner) when the initializer is a recognized component wrapper —
    /// inner is the inline render function, or None for `styled.x`/`memo(Ref)`.
    /// Outer None = not a component wrapper.
    fn react_component_hoc(&self, value: Node<'t>) -> Option<Option<Node<'t>>> {
        if self.is_typed_styled_template(value) {
            return Some(None);
        }
        if value.kind() != "call_expression" {
            return None;
        }
        let callee = value.child_by_field_name("function")?;
        let callee_text = self.text(callee);
        if util::styled_callee().is_match(callee_text) {
            return Some(None);
        }
        if !is_react_hoc(callee_text) {
            return None;
        }
        let mut inner: Option<Node> = None;
        if let Some(args) = value.child_by_field_name("arguments") {
            for i in 0..args.named_child_count() {
                if let Some(a) = args.named_child(i) {
                    if matches!(a.kind(), "arrow_function" | "function_expression") {
                        inner = Some(a);
                        break;
                    }
                }
            }
        }
        Some(inner)
    }

    /// A typed styled tag, `styled.div<Props>` before a template literal, which
    /// parses as comparisons: `(styled.div < Props) > template`. The leftmost
    /// operand is the `styled` tag against a `<`; the rightmost is the
    /// template_string against a `>` (`>>` when the type argument ends in its
    /// own `<…>`). Mirrors TreeSitterExtractor.isTypedStyledTemplate.
    fn is_typed_styled_template(&self, value: Node<'t>) -> bool {
        if value.kind() != "binary_expression" {
            return false;
        }
        let (mut tag_parent, mut tag) = (value, value.child_by_field_name("left"));
        while let Some(t) = tag.filter(|t| t.kind() == "binary_expression") {
            (tag_parent, tag) = (t, t.child_by_field_name("left"));
        }
        let (mut template_parent, mut template) = (value, value.child_by_field_name("right"));
        while let Some(t) = template.filter(|t| t.kind() == "binary_expression") {
            (template_parent, template) = (t, t.child_by_field_name("right"));
        }
        let (Some(tag), Some(template)) = (tag, template) else {
            return false;
        };
        let operator = |n: Node<'t>| n.child_by_field_name("operator").map(|o| o.kind()).unwrap_or("");
        let closing = operator(template_parent);
        template.kind() == "template_string"
            && operator(tag_parent) == "<"
            && !closing.is_empty()
            && closing.bytes().all(|b| b == b'>')
            && util::styled_callee().is_match(self.text(tag))
    }

    fn extract_react_component_node(
        &mut self,
        name: &str,
        declarator: Node<'t>,
        inner_fn: Option<Node<'t>>,
        extra: Extra,
    ) {
        let Some(row) = self.create_node("component", name, declarator, extra) else {
            return;
        };
        self.stack.push(Scope { row, kind: "component", name: name.to_string() });
        match inner_fn {
            Some(inner) => {
                let body = body_of(inner);
                self.visit_parameter_defaults(inner, body);
                if let Some(body) = body {
                    self.visit_function_body(body);
                }
            }
            // Without a render function, the initializer is walked instead.
            None => {
                if let Some(value) = declarator.child_by_field_name("value") {
                    self.walk_component_wrapper(value);
                }
            }
        }
        self.stack.pop();
    }

    /// A wrapper with no render function of its own (``styled.div`…` ``, ``styled(Base).attrs(…)<P>`…` ``, `styled(Base)(styles)`, `memo(Base)`), walked with its component on the stack as a constant's initializer is (#693): the template's interpolations and the `.attrs()` / options / style-function / comparator arguments are the component's code. The wrapper's own chain (`styled`, `styled.div`, `.attrs`, `memo`) is not recorded, the component it wraps is left to the JSX synthesizer (it is what this one renders), and a typed tag's type operands are not walked. Mirrors TreeSitterExtractor.walkComponentWrapper.
    /// @param link: the outermost call or template of the wrapper.
    fn walk_component_wrapper(&mut self, link: Node<'t>) {
        stack_guard!();
        match link.kind() {
            "binary_expression" => {
                // `(styled(Base) < Props) > \`…\``: the tag is the leftmost
                // operand and the template the rightmost; between is the type.
                let mut tag = Some(link);
                while let Some(t) = tag.filter(|t| t.kind() == "binary_expression") {
                    tag = t.child_by_field_name("left");
                }
                let mut template = Some(link);
                while let Some(t) = template.filter(|t| t.kind() == "binary_expression") {
                    template = t.child_by_field_name("right");
                }
                if let Some(tag) = tag {
                    self.walk_component_wrapper(tag);
                }
                if let Some(template) = template {
                    self.visit_function_body(template);
                }
            }
            "call_expression" => {
                let callee = link.child_by_field_name("function");
                if let Some(c) = callee {
                    self.walk_component_wrapper(c);
                }
                let Some(args) = link.child_by_field_name("arguments") else { return };
                // A tagged template's argument is its template: the styles.
                if args.kind() != "arguments" {
                    self.visit_function_body(args);
                    return;
                }
                // `styled(Base)`, `memo(Base)`: the first argument is the
                // component wrapped, or a wrapper around it.
                let callee_text = callee.map(|c| self.text(c)).unwrap_or("");
                let root = callee_text == "styled" || is_react_hoc(callee_text);
                let base = args
                    .named_child(0)
                    .filter(|f| root && matches!(f.kind(), "identifier" | "member_expression"));
                for i in 0..args.named_child_count() {
                    let Some(arg) = args.named_child(i) else { continue };
                    if base.map(|b| b.start_byte() == arg.start_byte()).unwrap_or(false) {
                        continue;
                    }
                    if root && i == 0 && arg.kind() == "call_expression" && self.is_component_wrapper_call(arg) {
                        self.walk_component_wrapper(arg);
                    } else if matches!(arg.kind(), "arrow_function" | "function_expression") {
                        // A style or `.attrs()` function runs as the component's
                        // code: its body is walked, the function never named.
                        let body = body_of(arg);
                        self.visit_parameter_defaults(arg, body);
                        if let Some(body) = body {
                            self.visit_function_body(body);
                        }
                    } else {
                        self.visit_function_body(arg);
                    }
                }
                self.capture_wrapper_argument_refs(args, base);
            }
            "member_expression" | "subscript_expression" => {
                if let Some(object) = link.child_by_field_name("object") {
                    self.walk_component_wrapper(object);
                }
            }
            "non_null_expression" | "parenthesized_expression" | "instantiation_expression" => {
                // `styled.div<{ open: boolean }>` error-recovers into a call on
                // `non_null_expression(instantiation_expression(styled.div, …))`.
                if let Some(inner) = link.child_by_field_name("function").or_else(|| link.named_child(0)) {
                    self.walk_component_wrapper(inner);
                }
            }
            _ => {}
        }
    }

    /// A call reactComponentHoc reads as a component wrapper: `styled…(…)`,
    /// `memo(…)`, `forwardRef(…)`. Mirrors isComponentWrapperCall.
    fn is_component_wrapper_call(&self, call: Node<'t>) -> bool {
        let Some(callee) = call.child_by_field_name("function") else { return false };
        let text = self.text(callee);
        util::styled_callee().is_match(text) || is_react_hoc(text)
    }

    /// Function-as-value candidates (#756) among a wrapper call's arguments,
    /// attributed to the component — never the component the call wraps.
    /// Mirrors captureWrapperArgumentRefs.
    fn capture_wrapper_argument_refs(&mut self, args: Node<'t>, base: Option<Node<'t>>) {
        // Only a language with a function-as-value spec (FN_REF_SPECS) captures.
        if !self.variant.is_chain() {
            return;
        }
        let Some(mode) = super::fnref::dispatch(args.kind()) else { return };
        if self.stack.is_empty() {
            return;
        }
        let from = self.top_row();
        for (cand, _mode) in super::fnref::capture(args, mode, self.src) {
            if base.map(|b| b.start_byte() == cand.column_byte).unwrap_or(false) {
                continue;
            }
            self.fn_ref_cands.push((from, cand));
        }
    }

    // --- extractClass ------------------------------------------------------------

    /// @param node: class declaration or expression node.
    pub(super) fn extract_class(&mut self, node: Node<'t>) {
        let resolved_body = body_of(node); // skipBodilessClass unset for TS/JS
        let mut name = self.extract_name(node);
        // A class expression's name is bound inside the expression alone:
        // never exported by it, and its head is its signature, which a
        // declaration lacks (#2499). Mirrors TreeSitterExtractor.extractClass.
        let expression = node.kind() == "class";
        let bound = if expression && name == "<anonymous>" {
            self.class_expression_bound_name(node)
        } else {
            None
        };
        if let Some(bound_name) = &bound {
            name = bound_name.clone();
        }
        let extra = Extra {
            docstring: crate::docstring::preceding_docstring(node, self.src),
            visibility: self.visibility_of(node),
            is_exported: if expression && bound.is_none() { Some(false) } else { self.exported_flag(node) },
            signature: if expression && bound.is_none() { resolved_body.map(|body| class_expression_head(self.src, node, body)) } else { None },
            ..Extra::default()
        };
        let Some(row) = self.create_node("class", &name, node, extra) else {
            return;
        };

        self.extract_inheritance(node, row);
        self.extract_type_parameter_refs(node, row);
        self.extract_decorators_for(node, row);

        self.stack.push(Scope { row, kind: "class", name });
        if self.variant.is_chain() {
            self.visit_heritage(node);
        }
        let body = resolved_body.unwrap_or(node);
        for i in 0..body.named_child_count() {
            if let Some(c) = body.named_child(i) {
                self.visit_node(c);
            }
        }
        self.stack.pop();
    }

    /// Walks a superclass that is worked out where it is written: `class A extends mixin(make(1), B)` calls both. @param class: the class.
    fn visit_heritage(&mut self, class: Node<'t>) {
        let mut heritage: Vec<Node<'t>> = (0..class.named_child_count()).filter_map(|i| class.named_child(i)).filter(|c| c.kind() == "class_heritage").collect();
        while let Some(node) = heritage.pop() {
            for i in 0..node.named_child_count() {
                match node.named_child(i) {
                    Some(clause) if clause.kind() == "extends_clause" => heritage.push(clause),
                    Some(value) if matches!(value.kind(), "call_expression" | "instantiation_expression" | "parenthesized_expression" | "new_expression" | "class" | "ternary_expression" | "binary_expression") => {
                        self.visit_function_body(value);
                    }
                    _ => {}
                }
            }
        }
    }

    /// Whether an assignment uses plain `=`, read between its sides with comments stripped.
    /// @param node: assignment expression node.
    fn assignment_is_plain(&self, node: Node<'t>) -> bool {
        let (Some(left), Some(right)) = (node.child_by_field_name("left"), node.child_by_field_name("right")) else {
            return false;
        };
        let between = &self.src[left.end_byte()..right.start_byte()];
        let mut operator = String::new();
        let mut rest = between;
        while let Some(at) = rest.find('/') {
            operator.push_str(&rest[..at]);
            rest = &rest[at..];
            if let Some(end) = rest.strip_prefix("/*").and_then(|r| r.find("*/")) {
                rest = &rest[end + 4..];
            } else if rest.starts_with("//") {
                rest = rest
                    .find(['\n', '\r', '\u{2028}', '\u{2029}'])
                    .map_or("", |end| &rest[end..]);
            } else {
                break;
            }
        }
        operator.push_str(rest);
        operator.trim() == "="
    }

    /// Whole-value binding name of an anonymous class expression, if any.
    /// @param node: anonymous class expression node.
    fn class_expression_bound_name(&self, node: Node<'t>) -> Option<String> {
        let mut node = node;
        while node.parent().is_some_and(|p| p.kind() == "parenthesized_expression") {
            node = node.parent()?;
        }
        let parent = node.parent()?;
        // @param n: candidate node.
        let ident = |n: Option<Node<'t>>| {
            n.filter(|x| x.kind() == "identifier").map(|x| self.text(x).to_string())
        };
        // @param n: candidate node.
        let is_node = |n: Option<Node<'t>>| n.is_some_and(|x| x.id() == node.id());
        match parent.kind() {
            "variable_declarator" if is_node(parent.child_by_field_name("value")) => {
                ident(parent.child_by_field_name("name"))
            }
            "assignment_expression"
                if is_node(parent.child_by_field_name("right"))
                    && self.assignment_is_plain(parent) =>
            {
                ident(parent.child_by_field_name("left"))
            }
            "assignment_pattern" | "object_assignment_pattern"
                if is_node(parent.child_by_field_name("right")) =>
            {
                ident(parent.child_by_field_name("left"))
            }
            "required_parameter" | "optional_parameter"
                if is_node(parent.child_by_field_name("value")) =>
            {
                ident(parent.child_by_field_name("pattern"))
            }
            "array" => {
                let mut top = parent;
                while top.parent().is_some_and(|p| p.kind() == "array") {
                    top = top.parent()?;
                }
                let holder = top.parent()?;
                let pattern = match holder.kind() {
                    "variable_declarator"
                        if holder.child_by_field_name("value").is_some_and(|v| v.id() == top.id()) =>
                    {
                        holder.child_by_field_name("name")
                    }
                    "assignment_expression"
                        if holder.child_by_field_name("right").is_some_and(|v| v.id() == top.id())
                            && self.assignment_is_plain(holder) =>
                    {
                        holder.child_by_field_name("left")
                    }
                    "assignment_pattern" | "object_assignment_pattern"
                        if holder.child_by_field_name("right").is_some_and(|v| v.id() == top.id()) =>
                    {
                        holder.child_by_field_name("left")
                    }
                    _ => None,
                }?;
                self.pattern_bound_name(pattern, top, node)
            }
            _ => None,
        }
    }

    /// Binding name for `target` matched by `pattern` against `value` by index.
    /// @param pattern: destructuring pattern; @param value: matched value; @param target: class node.
    fn pattern_bound_name(&self, pattern: Node<'t>, value: Node<'t>, target: Node<'t>) -> Option<String> {
        if value.id() == target.id() {
            return (pattern.kind() == "identifier").then(|| self.text(pattern).to_string());
        }
        if pattern.kind() == "assignment_pattern" {
            let left = pattern.child_by_field_name("left")?;
            if value.id() == target.id() {
                return (left.kind() == "identifier").then(|| self.text(left).to_string());
            }
            return self.pattern_bound_name(left, value, target);
        }
        if pattern.kind() != "array_pattern" || value.kind() != "array" {
            return None;
        }
        // @param n: pattern or value node.
        let hole = |n: Node<'t>| {
            let compact: String = self.text(n).chars().filter(|c| !c.is_whitespace()).collect();
            compact.contains(",,") || compact.starts_with("[,")
        };
        if hole(pattern) || hole(value) {
            return None;
        }
        for i in 0..pattern.named_child_count().min(value.named_child_count()) {
            let (p, v) = (pattern.named_child(i)?, value.named_child(i)?);
            if matches!(p.kind(), "rest_pattern" | "spread_element") || v.kind() == "spread_element" {
                return None;
            }
            if let Some(name) = self.pattern_bound_name(p, v, target) {
                return Some(name);
            }
        }
        None
    }

    // --- extractMethod -------------------------------------------------------------

    /// Extracts a method and walks its body. @param node: the method.
    pub(super) fn extract_method(&mut self, node: Node<'t>) {
        if !self.inside_class_like() {
            // Object-literal methods are ephemeral: walk the body only.
            if let Some(parent) = node.parent() {
                if matches!(parent.kind(), "object" | "object_expression") {
                    let body = body_of(node);
                    self.visit_parameter_defaults(node, body);
                    if let Some(body) = body {
                        self.visit_function_body(body);
                    }
                    return;
                }
            }
            self.extract_function(node, None);
            return;
        }

        let name = self.extract_name(node);
        let extra = Extra {
            docstring: crate::docstring::preceding_docstring(node, self.src),
            signature: self.signature_of(node),
            visibility: self.visibility_of(node),
            is_async: self.async_flag(node),
            is_static: self.is_static(node),
            ..Extra::default() // methods carry no isExported (mirrors extractMethod)
        };
        let Some(row) = self.create_node("method", &name, node, extra) else {
            return;
        };

        self.extract_type_annotations(node, row);
        self.extract_decorators_for(node, row);

        self.stack.push(Scope { row, kind: "method", name });
        if let Some(wrapped) = node.child_by_field_name("value").filter(|v| self.variant.is_chain() && v.kind() == "call_expression") {
            self.visit_function_body(wrapped);
        } else {
            self.visit_owned_body(node);
        }
        self.stack.pop();
    }

    // --- extractStruct (ArkTS) ------------------------------------------------------

    /// extractAggregate (tree-sitter.ts) as it runs for an ArkTS `struct_declaration`: a struct
    /// node, its inheritance, then each member of its body through the dispatcher.
    pub(super) fn extract_struct(&mut self, node: Node<'t>) {
        let Some(body) = body_of(node) else { return };
        let name = self.extract_name(node);
        let extra = Extra {
            docstring: crate::docstring::preceding_docstring(node, self.src),
            visibility: self.visibility_of(node),
            is_exported: Some(self.is_exported(node)),
            ..Extra::default()
        };
        let Some(row) = self.create_node("struct", &name, node, extra) else {
            return;
        };
        self.extract_inheritance(node, row);
        self.stack.push(Scope { row, kind: "struct", name });
        for i in 0..body.named_child_count() {
            if let Some(c) = body.named_child(i) {
                self.visit_node(c);
            }
        }
        self.stack.pop();
    }

    // --- extractInterface / extractEnum / members -----------------------------------

    /// @param node: interface declaration node.
    pub(super) fn extract_interface(&mut self, node: Node<'t>) {
        let name = self.extract_name(node);
        let extra = Extra {
            docstring: crate::docstring::preceding_docstring(node, self.src),
            is_exported: self.exported_flag(node),
            ..Extra::default()
        };
        let Some(row) = self.create_node("interface", &name, node, extra) else {
            return;
        };
        self.extract_inheritance(node, row);
        self.extract_type_parameter_refs(node, row);
        self.stack.push(Scope { row, kind: "interface", name });
        for clause in (0..node.named_child_count()).filter_map(|i| node.named_child(i)).filter(|c| c.kind() == "extends_type_clause") {
            for member in object_types_in(clause).iter().flat_map(|o| (0..o.named_child_count()).filter_map(|i| o.named_child(i))) {
                self.visit_node(member);
            }
        }
        let body = body_of(node).unwrap_or(node);
        for i in 0..body.named_child_count() {
            if let Some(c) = body.named_child(i) {
                self.visit_node(c);
            }
        }
        self.stack.pop();
    }

    pub(super) fn extract_enum(&mut self, node: Node<'t>) {
        let Some(body) = body_of(node) else { return };
        let name = self.extract_name(node);
        let extra = Extra {
            docstring: crate::docstring::preceding_docstring(node, self.src),
            visibility: self.visibility_of(node),
            is_exported: Some(self.is_exported(node)),
            ..Extra::default()
        };
        let Some(row) = self.create_node("enum", &name, node, extra) else {
            return;
        };
        self.extract_inheritance(node, row);
        self.stack.push(Scope { row, kind: "enum", name });
        for i in 0..body.named_child_count() {
            let Some(child) = body.named_child(i) else { continue };
            if matches!(child.kind(), "property_identifier" | "enum_assignment") {
                self.extract_enum_members(child);
            } else {
                self.visit_node(child);
            }
        }
        self.stack.pop();
    }

    fn extract_enum_members(&mut self, node: Node<'t>) {
        if let Some(name_node) = node.child_by_field_name("name") {
            let name = self.text(name_node).to_string();
            self.create_node("enum_member", &name, node, Extra::default());
            return;
        }
        let mut found = false;
        for i in 0..node.named_child_count() {
            if let Some(child) = node.named_child(i) {
                if matches!(child.kind(), "simple_identifier" | "identifier" | "property_identifier") {
                    let name = self.text(child).to_string();
                    self.create_node("enum_member", &name, child, Extra::default());
                    found = true;
                }
            }
        }
        if !found && node.named_child_count() == 0 {
            let name = self.text(node).to_string();
            self.create_node("enum_member", &name, node, Extra::default());
        }
    }

    // --- extractProperty (#808 property-classified class fields) ---------------------

    pub(super) fn extract_property(&mut self, node: Node<'t>) -> Option<(u32, String)> {
        let docstring = crate::docstring::preceding_docstring(node, self.src);
        let visibility = self.visibility_of(node);
        let is_static = Some(self.is_static(node).unwrap_or(false)); // `?? false` — always present

        let name_node = node
            .child_by_field_name("name")
            .or_else(|| node.child_by_field_name("property"))
            .or_else(|| {
                (0..node.named_child_count())
                    .filter_map(|i| node.named_child(i))
                    .find(|c| c.kind() == "identifier")
            })?;
        let name = self.text(name_node).to_string();

        // TS/JS field definitions carry an explicit `type` field; the generic
        // scan is for other languages (#808). A `property_signature` (an
        // interface member, #1638) carries a `type` field and no value, so it
        // reads the type field too: the generic scan's exclusion list covers
        // `identifier` but not the `property_identifier` an interface member is
        // named with, so it would stop on the name and make the signature repeat
        // it (`counts counts`) instead of naming the type. Mirrors
        // extractProperty's isTsJsField.
        let is_ts_js_field = matches!(
            node.kind(),
            "public_field_definition" | "field_definition" | "property_signature"
        );
        let type_node = if is_ts_js_field {
            node.child_by_field_name("type")
        } else {
            (0..node.named_child_count()).filter_map(|i| node.named_child(i)).find(|c| {
                !matches!(
                    c.kind(),
                    "modifier"
                        | "modifiers"
                        | "identifier"
                        | "accessor_list"
                        | "accessors"
                        | "equals_value_clause"
                )
            })
        };
        let type_text = type_node.map(|t| {
            let raw = self.text(t);
            raw.strip_prefix(':').unwrap_or(raw).trim_start().to_string()
        });
        let signature = match &type_text {
            Some(t) => format!("{t} {name}"),
            None => name.clone(),
        };

        let row = self.create_node(
            "property",
            &name,
            node,
            Extra { docstring, signature: Some(signature), visibility, is_static, ..Extra::default() },
        )?;
        self.extract_decorators_for(node, row);
        self.extract_type_annotations(node, row);
        Some((row, name))
    }

    // --- extractVariable (TS/JS branch) ------------------------------------------------

    /// A top-level binding exported by a LATER statement rather than at its
    /// declaration: `export default NAME`, `export { NAME }`, `export { NAME as
    /// default }`. The declaration's own `is_exported` (an `export_statement`
    /// ancestor) cannot see these. One anchored regex over the file source.
    /// Mirrors TreeSitterExtractor.isExportedLater.
    pub(super) fn is_exported_later(&self, name: &str) -> bool {
        if name.is_empty()
            || !name.chars().next().map(|c| c.is_ascii_alphabetic() || c == '_' || c == '$').unwrap_or(false)
            || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '$')
        {
            return false;
        }
        self.later_exports.get_or_init(|| util::later_exported_names(self.src)).contains(name)
    }

    /// Returns the initializers walked under the symbol they declare (#693).
    /// @param node: variable declaration node.
    pub(super) fn extract_variable(&mut self, node: Node<'t>) -> Option<HashSet<usize>> {
        let mut walked: Option<HashSet<usize>> = None;
        let is_const = self.is_const_decl(node);
        let kind: &'static str = if is_const { "constant" } else { "variable" };
        let docstring = crate::docstring::preceding_docstring(node, self.src);
        let is_exported = self.is_exported(node); // `?? false` — always present

        for i in 0..node.named_child_count() {
            let Some(child) = node.named_child(i) else { continue };
            if child.kind() != "variable_declarator" {
                continue;
            }
            let Some(name_node) = child.child_by_field_name("name") else { continue };
            let value = child.child_by_field_name("value");

            // Destructured patterns mint no node — except RTK Query generated
            // hooks (`export const { useGetXQuery } = api`).
            if matches!(name_node.kind(), "object_pattern" | "array_pattern") {
                if name_node.kind() == "object_pattern"
                    && value.map(|v| v.kind() == "identifier").unwrap_or(false)
                {
                    self.extract_rtk_hook_bindings(name_node, is_exported);
                }
                if name_node.kind() == "array_pattern"
                    && value.is_some_and(|v| self.extract_array_pattern_owners(name_node, v, kind, true, is_exported, child))
                {
                    continue;
                }
                // The initializer (and any default in the pattern) still runs:
                // walk the declarator as a function body walks it, with the
                // enclosing scope on the stack (#2340). Mirrors
                // TreeSitterExtractor.extractVariable.
                self.visit_function_body(child);
                continue;
            }
            let name = self.text(name_node).to_string();

            // Arrow/function/generator values extract as functions, named by the declarator.
            if let Some(v) = value {
                if matches!(v.kind(), "arrow_function" | "function_expression" | "generator_function") {
                    self.extract_function(v, None);
                    continue;
                }
                if self.unwrap_paren_node(v).kind() == "class" && self.extract_name(self.unwrap_paren_node(v)) == "<anonymous>" {
                    self.extract_class(self.unwrap_paren_node(v));
                    continue;
                }
            }

            let init_signature = value.map(|v| util::init_signature(self.text(v)));

            // React HOC-wrapped components (#841), PascalCase-gated.
            if let Some(v) = value {
                if util::pascal_case().is_match(&name) {
                    if let Some(inner) = self.react_component_hoc(v) {
                        self.extract_react_component_node(
                            &name,
                            child,
                            inner,
                            Extra {
                                docstring: docstring.clone(),
                                signature: init_signature.clone(),
                                is_exported: Some(is_exported),
                                ..Extra::default()
                            },
                        );
                        if inner.is_none() {
                            walked.get_or_insert_with(HashSet::new).insert(v.id());
                        }
                        continue;
                    }
                }
            }

            let var_row = self.create_node(
                kind,
                &name,
                child,
                Extra {
                    docstring: docstring.clone(),
                    signature: init_signature.clone(),
                    is_exported: Some(is_exported),
                    ..Extra::default()
                },
            );
            if let Some(row) = var_row {
                self.extract_variable_type_annotation(child, row);
            }

            // A named object literal owns its function members, exported or
            // not (#2300): `const api = { load() {…} }` gives `api::load`. The
            // rest of the literal is walked under the owner (#693). Mirrors
            // the ownedObject branch of TreeSitterExtractor.extractVariable.
            if let (Some(row), Some(obj)) = (var_row, self.owned_object_value(value)) {
                self.extract_owned_object_members(obj, row, kind, &name, true, false, false);
                walked.get_or_insert_with(HashSet::new).insert(obj.id());
                continue;
            }

            // Exported const object-of-functions / store shapes.
            let object_of_fns: Option<Node> = match value {
                Some(v) if matches!(v.kind(), "object" | "object_expression") => Some(v),
                Some(v) if v.kind() == "call_expression" => self.find_initializer_returned_object(v, 0),
                _ => None,
            };
            let has_inline_fns = object_of_fns
                .map(|o| self.object_has_inline_functions(o))
                .unwrap_or(false);
            // "Exported" includes the two-statement form `const useStore =
            // create(…)` … `export default useStore` (is_exported_later), the
            // shape most React Native stores are written in. Mirrors
            // TreeSitterExtractor.isExportedLater.
            let extract_object_methods =
                (is_exported || self.is_exported_later(&name)) && object_of_fns.is_some() && has_inline_fns;

            let rtk_endpoints = match value {
                Some(v) if v.kind() == "call_expression" => self.find_rtk_endpoints_object(v),
                _ => None,
            };
            let pinia_setup = match value {
                Some(v) if v.kind() == "call_expression" => self.find_pinia_setup_fn(v),
                _ => None,
            };
            let mut store_collections: Vec<Node> = Vec::new();
            if let Some(v) = value {
                if matches!(v.kind(), "call_expression" | "new_expression") {
                    store_collections.extend(self.find_vue_store_collection_objects(v));
                }
            }
            if let Some(obj) = object_of_fns {
                if !extract_object_methods
                    && is_vue_collection_name(&name)
                    && self.looks_like_vue_store_file()
                {
                    store_collections.push(obj);
                }
            }

            for object in object_of_fns.iter().filter(|_| extract_object_methods).chain(&store_collections) {
                let members: Vec<usize> = self.literal_functions(*object).iter().map(|(function, _)| function.id()).collect();
                self.apart.extend(members);
            }
            self.apart.extend(rtk_endpoints.iter().chain(&pinia_setup).map(Node::id));
            if let Some(v) = value {
                match var_row {
                    Some(row) => {
                        self.stack.push(Scope { row, kind, name: name.clone() });
                        self.visit_function_body(v);
                        self.stack.pop();
                        walked.get_or_insert_with(HashSet::new).insert(v.id());
                    }
                    None => self.visit_function_body(v),
                }
            }
            self.apart.clear();

            if extract_object_methods {
                if let Some(obj) = object_of_fns {
                    self.extract_object_literal_functions(obj);
                }
            }
            if let Some(rtk) = rtk_endpoints {
                self.extract_rtk_endpoints(rtk);
            }
            if let Some(setup) = pinia_setup {
                self.extract_pinia_setup_body(setup);
            }
            for coll in store_collections {
                self.extract_object_literal_functions(coll);
            }
        }
        walked
    }

    /// extractRtkHookBindings — `export const { useGetXQuery } = api`.
    fn extract_rtk_hook_bindings(&mut self, pattern: Node<'t>, is_exported: bool) {
        for i in 0..pattern.named_child_count() {
            let Some(binding) = pattern.named_child(i) else { continue };
            if binding.kind() != "shorthand_property_identifier_pattern" {
                continue;
            }
            let name = self.text(binding).to_string();
            if !util::rtk_hook_name().is_match(&name) {
                continue;
            }
            self.create_node(
                "function",
                &name,
                binding,
                Extra {
                    is_exported: Some(is_exported),
                    signature: Some("= RTK Query generated hook".to_string()),
                    ..Extra::default()
                },
            );
        }
    }

    // --- owned object literals (#2300) ------------------------------------------------

    /// ownsObjectLiterals: a generated or minified bundle — named so or not —
    /// keeps the old shape. (Every tsjs variant is TS/JS, so only that check
    /// remains; it is computed once per file.)
    fn owns_object_literals(&self) -> bool {
        self.owns_objects
    }

    /// ownedMemberFunction: the function an owned literal's member becomes,
    /// named by its static key — `load() {…}`, `load: () => {…}`,
    /// `load: function () {…}`, `load: function* () {…}`. None for every other
    /// member (a computed key, a value, a shorthand, a spread).
    fn owned_member_function(&self, member: Node<'t>) -> Option<(Node<'t>, String)> {
        if member.kind() == "method_definition" {
            let key = member.child_by_field_name("name")?;
            if !is_static_object_key(key.kind()) {
                return None;
            }
            return Some((member, util::object_key_name(self.text(key))));
        }
        if member.kind() != "pair" {
            return None;
        }
        let key = member.child_by_field_name("key")?;
        let value = member.child_by_field_name("value")?;
        if !is_static_object_key(key.kind()) || !is_object_member_function(value.kind()) {
            return None;
        }
        Some((value, util::object_key_name(self.text(key))))
    }

    /// Node inside balanced parentheses.
    /// @param node: candidate node.
    fn unwrap_paren_node(&self, mut node: Node<'t>) -> Node<'t> {
        while node.kind() == "parenthesized_expression" {
            let Some(inner) = node.named_child(0) else { break };
            node = inner;
        }
        node
    }

    /// ownedObjectValue: `value` when it is an object literal owning a function member.
    /// @param value: candidate value node.
    pub(super) fn owned_object_value(&self, value: Option<Node<'t>>) -> Option<Node<'t>> {
        let mut value = value?;
        while value.kind() == "parenthesized_expression" {
            value = value.named_child(0)?;
        }
        if !matches!(value.kind(), "object" | "object_expression") || !self.owns_object_literals() {
            return None;
        }
        for i in 0..value.named_child_count() {
            if let Some(member) = value.named_child(i) {
                if self.owned_member_function(member).is_some() {
                    return Some(value);
                }
            }
        }
        None
    }

    /// Put an owner on the stack — on top of the file alone for one on the
    /// global object — returning what was set aside for leave_owner.
    fn enter_owner(&mut self, row: u32, kind: &'static str, name: &str, global: bool) -> Vec<Scope> {
        let rest = if global { self.stack.split_off(1) } else { Vec::new() };
        self.stack.push(Scope { row, kind, name: name.to_string() });
        rest
    }

    fn leave_owner(&mut self, rest: Vec<Scope>) {
        self.stack.pop();
        self.stack.extend(rest);
    }

    /// extractOwnedObjectMembers: each function member becomes its own node qualified under the owner; other members run where the literal is written.
    /// @param obj: object literal; @param row: owner row; @param kind: owner kind; @param name: owner name; @param values_under_owner: values run under the owner; @param global: global owner; @param exported: exported members; @param node: assignment or for-of node; @param module_level: at module level; @param declarator: declarator node.
    #[allow(clippy::too_many_arguments)]
    fn extract_owned_object_members(&mut self, obj: Node<'t>, row: u32, kind: &'static str, name: &str, values_under_owner: bool, global: bool, exported: bool) {
        let held = values_under_owner.then(|| self.enter_owner(row, kind, name, global));
        self.maybe_capture_fn_refs(obj);
        for i in 0..obj.named_child_count() {
            let Some(member) = obj.named_child(i) else { continue };
            if let Some((func, member_name)) = self.owned_member_function(member) {
                // The members of the module's export object are exported (#2966).
                self.exported_member_fn = exported.then(|| func.id());
                if values_under_owner {
                    self.extract_function(func, Some(member_name));
                } else {
                    let rest = self.enter_owner(row, kind, name, global);
                    self.extract_function(func, Some(member_name));
                    self.leave_owner(rest);
                }
                self.exported_member_fn = None;
            } else {
                self.visit_function_body(member);
            }
        }
        if let Some(rest) = held {
            self.leave_owner(rest);
        }
    }

    /// extractLocalObjectOwner: `const api = { load() {…} }` in a function body
    /// or an IIFE gets the node a module-scope declaration would, with its
    /// members under it. False when the declarator holds no owned literal.
    pub(super) fn extract_local_object_owner(&mut self, declarator: Node<'t>) -> bool {
        let Some(name_node) = declarator.child_by_field_name("name") else { return false };
        if name_node.kind() == "array_pattern" {
            let is_const = declarator.parent().map(|d| self.is_const_decl(d)).unwrap_or(false);
            let kind: &'static str = if is_const { "constant" } else { "variable" };
            return declarator
                .child_by_field_name("value")
                .is_some_and(|v| self.extract_array_pattern_owners(name_node, v, kind, false, false, declarator));
        }
        if name_node.kind() != "identifier" {
            return false;
        }
        if let Some(mut v) = declarator.child_by_field_name("value") {
            while v.kind() == "parenthesized_expression" {
                let Some(inner) = v.named_child(0) else { break };
                v = inner;
            }
            if self.unwrap_paren_node(v).kind() == "class" && self.extract_name(self.unwrap_paren_node(v)) == "<anonymous>" {
                self.extract_class(v);
                return true;
            }
        }
        let Some(obj) = self.owned_object_value(declarator.child_by_field_name("value")) else {
            return false;
        };
        let is_const = declarator.parent().map(|d| self.is_const_decl(d)).unwrap_or(false);
        let kind: &'static str = if is_const { "constant" } else { "variable" };
        let name = self.text(name_node).to_string();
        // A local: never the target of another scope's value read.
        let extra = Extra {
            docstring: crate::docstring::preceding_docstring(declarator, self.src),
            signature: Some(util::init_signature(self.text(obj))),
            is_exported: Some(false),
            not_value_target: true,
            ..Extra::default()
        };
        let Some(row) = self.create_node(kind, &name, declarator, extra) else { return false };
        self.extract_variable_type_annotation(declarator, row);
        self.extract_owned_object_members(obj, row, kind, &name, false, false, false);
        true
    }

    /// A `for`-of receiver over an array of object literals owns that object's members as a declaration holding it would; false for any other head, and the caller still walks the body.
    /// @param node: the `for_in_statement` node.
    pub(super) fn extract_for_of_object_owner(&mut self, node: Node<'t>) -> bool {
        let mut is_of = false;
        for i in 0..node.child_count() {
            if node.child(i).is_some_and(|c| c.kind() == "of") {
                is_of = true;
            }
        }
        if !is_of {
            return false;
        }
        let (Some(left), Some(right)) = (node.child_by_field_name("left"), node.child_by_field_name("right")) else {
            return false;
        };
        let (name_node, span, kind): (Node<'t>, Node<'t>, &'static str) = if left.kind() == "identifier" {
            (left, left, "variable")
        } else if matches!(left.kind(), "lexical_declaration" | "variable_declaration") {
            let Some(declarator) = left.named_child(0) else { return false };
            if declarator.kind() != "variable_declarator" {
                return false;
            }
            let Some(name_node) = declarator.child_by_field_name("name") else { return false };
            (name_node, declarator, if self.is_const_decl(left) { "constant" } else { "variable" })
        } else {
            return false;
        };
        if name_node.kind() != "identifier" {
            return false;
        }
        let mut iterable = right;
        while iterable.kind() == "parenthesized_expression" {
            let Some(inner) = iterable.named_child(0) else { return false };
            iterable = inner;
        }
        if iterable.kind() != "array" || iterable.named_child_count() == 0 {
            return false;
        }
        let mut objects = Vec::new();
        for i in 0..iterable.named_child_count() {
            let Some(obj) = self.owned_object_value(iterable.named_child(i)) else { return false };
            objects.push(obj);
        }
        let name = self.text(name_node).to_string();
        for obj in objects {
            let extra = Extra {
                docstring: crate::docstring::preceding_docstring(span, self.src),
                signature: Some(util::init_signature(self.text(obj))),
                is_exported: Some(false),
                not_value_target: true,
                ..Extra::default()
            };
            let Some(row) = self.create_node(kind, &name, obj, extra) else { return false };
            self.extract_owned_object_members(obj, row, kind, &name, false, false, false);
        }
        true
    }

    /// extractAssignedObjectOwner: `window.App = {…}` / `App.utils = {…}` / `dw_page = {…}` owns the object's members, qualified by the path as written; false for any other assignment.
    /// @param node: assignment node; @param module_level: at module level.
    pub(super) fn extract_assigned_object_owner(&mut self, node: Node<'t>, module_level: bool) -> bool {
        if !self.assignment_is_plain(node) {
            return false;
        }
        if let (Some(left), Some(right)) = (node.child_by_field_name("left"), node.child_by_field_name("right")) {
            if left.kind() == "array_pattern" && right.kind() == "array" {
                return self.extract_array_pattern_owners(left, right, "variable", module_level, false, node);
            }
        }
        if let (Some(left), Some(mut right)) = (node.child_by_field_name("left"), node.child_by_field_name("right")) {
            while right.kind() == "parenthesized_expression" {
                let Some(inner) = right.named_child(0) else { break };
                right = inner;
            }
            if left.kind() == "identifier" && right.kind() == "class" && self.extract_name(right) == "<anonymous>" {
                self.extract_class(right);
                return true;
            }
        }
        let Some(obj) = self.owned_object_value(node.child_by_field_name("right")) else { return false };
        if let Some((row, kind, owner)) = node.child_by_field_name("left").and_then(|left| self.prototype_owner(left)) {
            self.extract_prototype_members(obj, row, kind, &owner);
            return true;
        }
        let Some(path) = self.object_owner_path(node.child_by_field_name("left")) else { return false };
        let qualified_name = (path.len() > 1).then(|| path.join("."));
        let global = path.len() > 1 && is_host_global_root(&path[0]);
        let rest = if global { self.stack.split_off(1) } else { Vec::new() };
        let statement = node.parent().filter(|p| p.kind() == "expression_statement").unwrap_or(node);
        let name = path.last().cloned().unwrap_or_default();
        // `App.utils` is read as `App.utils`, never as a bare `utils`.
        let extra = Extra {
            docstring: crate::docstring::preceding_docstring(statement, self.src),
            signature: Some(util::init_signature(self.text(obj))),
            is_exported: Some(false),
            qualified_name: qualified_name.clone(),
            not_value_target: path.len() > 1 && !global || (path.len() == 1 && !module_level),
            ..Extra::default()
        };
        let row = self.create_node("variable", &name, node, extra);
        self.stack.extend(rest);
        let Some(row) = row else { return false };
        let exported = qualified_name.as_deref() == Some("module.exports");
        if let Some(qualified_name) = qualified_name {
            self.object_path_owners.insert(row, qualified_name);
        }
        self.extract_owned_object_members(obj, row, "variable", &name, false, global, exported);
        true
    }

    /// Owners from an array pattern matched by index; false when none.
    /// @param pattern: array pattern. @param value: array literal. @param kind: owner kind. @param module_level: module level. @param exported: exported. @param span: owner span.
    fn extract_array_pattern_owners(
        &mut self,
        pattern: Node<'t>,
        value: Node<'t>,
        kind: &'static str,
        module_level: bool,
        exported: bool,
        span: Node<'t>,
    ) -> bool {
        if value.kind() != "array" {
            return false;
        }
        // @param n: pattern or value node.
        let hole = |n: Node<'t>| {
            let compact: String = self.text(n).chars().filter(|c| !c.is_whitespace()).collect();
            compact.contains(",,") || compact.starts_with("[,")
        };
        if hole(pattern) || hole(value) {
            return false;
        }
        let mut owners: Vec<(String, Node<'t>)> = Vec::new();
        let mut classes: Vec<Node<'t>> = Vec::new();
        let mut walks: Vec<Node<'t>> = Vec::new();
        self.collect_array_owners(pattern, Some(value), &mut owners, &mut classes, &mut walks);
        if owners.is_empty() && classes.is_empty() {
            return false;
        }
        for (name, obj) in owners {
            let extra = Extra {
                signature: Some(util::init_signature(self.text(obj))),
                is_exported: Some(exported),
                not_value_target: !module_level,
                ..Extra::default()
            };
            if let Some(row) = self.create_node(kind, &name, span, extra) {
                self.extract_owned_object_members(obj, row, kind, &name, false, false, false);
            }
        }
        for class in classes {
            self.extract_class(class);
        }
        for node in walks {
            if module_level {
                self.visit_node(node);
            } else {
                self.visit_function_body(node);
            }
        }
        true
    }

    /// Collect index-matched owners and non-owner nodes to walk.
    /// @param pattern: array pattern. @param value: array literal. @param owners: owners. @param classes: classes. @param walks: walks.
    fn collect_array_owners(
        &self,
        pattern: Node<'t>,
        value: Option<Node<'t>>,
        owners: &mut Vec<(String, Node<'t>)>,
        classes: &mut Vec<Node<'t>>,
        walks: &mut Vec<Node<'t>>,
    ) {
        let Some(value) = value.filter(|v| v.kind() == "array") else { return };
        for i in 0..pattern.named_child_count() {
            let Some(p) = pattern.named_child(i) else { continue };
            let v = value.named_child(i);
            if matches!(p.kind(), "rest_pattern" | "spread_element") || v.is_some_and(|x| x.kind() == "spread_element") {
                for j in i..value.named_child_count() {
                    if let Some(rest) = value.named_child(j) {
                        walks.push(rest);
                    }
                }
                return;
            }
            match p.kind() {
                "identifier" => match self.owned_object_value(v) {
                    Some(obj) => owners.push((self.text(p).to_string(), obj)),
                    None if v.is_some_and(|x| x.kind() == "class" && self.extract_name(x) == "<anonymous>") => {
                        classes.push(v.unwrap());
                    }
                    None => walks.extend(v),
                },
                "assignment_pattern" => {
                    let (left, right) = (p.child_by_field_name("left"), p.child_by_field_name("right"));
                    let default_used = v.is_none() || v.is_some_and(|x| x.kind() == "undefined" || (x.kind() == "identifier" && self.text(x) == "undefined"));
                    if let (Some(l), Some(obj)) = (left, self.owned_object_value(right)) {
                        if l.kind() == "identifier" && default_used {
                            owners.push((self.text(l).to_string(), obj));
                            continue;
                        }
                    }
                    if let (Some(l), Some(obj)) = (left, self.owned_object_value(v)) {
                        if l.kind() == "identifier" {
                            owners.push((self.text(l).to_string(), obj));
                            walks.extend(right);
                            continue;
                        }
                    }
                    if left.is_some_and(|l| l.kind() == "identifier") {
                        if default_used && right.is_some_and(|x| x.kind() == "class" && self.extract_name(x) == "<anonymous>") {
                            classes.push(right.unwrap());
                            continue;
                        }
                        if v.is_some_and(|x| x.kind() == "class" && self.extract_name(x) == "<anonymous>") {
                            classes.push(v.unwrap());
                            walks.extend(right);
                            continue;
                        }
                    }
                    if let Some(l) = left.filter(|l| l.kind() == "array_pattern") {
                        let matched = if v.is_some_and(|x| x.kind() == "array") {
                            v
                        } else if default_used {
                            right.filter(|x| x.kind() == "array")
                        } else {
                            None
                        };
                        if matched.is_some() {
                            self.collect_array_owners(l, matched, owners, classes, walks);
                            if matched.map(|x| x.id()) != v.map(|x| x.id()) {
                                walks.extend(v);
                            } else {
                                walks.extend(right);
                            }
                            continue;
                        }
                    }
                    walks.extend(v);
                    walks.extend(left.filter(|l| l.kind() != "identifier"));
                    walks.extend(right);
                }
                "array_pattern" if v.is_some_and(|x| x.kind() == "array") => {
                    self.collect_array_owners(p, v, owners, classes, walks);
                }
                _ => {
                    walks.extend(v);
                    walks.push(p);
                }
            }
        }
        for j in pattern.named_child_count()..value.named_child_count() {
            if let Some(extra) = value.named_child(j) {
                walks.push(extra);
            }
        }
    }

    /// objectOwnerPath: an assignment target's links written as plain names (`dw_page` → `[dw_page]`, `App.utils.dom` → `[App, utils, dom]`), or None for anything else — `this.x`, `a[k]`, a call, CommonJS's `module.exports` / `exports.x`, or a prototype.
    /// @param left: the assignment's target.
    fn object_owner_path(&self, left: Option<Node<'t>>) -> Option<Vec<String>> {
        let mut path: Vec<String> = Vec::new();
        let mut cur = left?;
        while cur.kind() == "member_expression" {
            let property = cur.child_by_field_name("property")?;
            if property.kind() != "property_identifier" {
                return None;
            }
            path.push(self.text(property).to_string());
            cur = cur.child_by_field_name("object")?;
        }
        if cur.kind() != "identifier" {
            return None;
        }
        let root = self.text(cur);
        // `path` holds the links last to first here; `module.exports` is the module's export
        // object (#2966).
        let export_object = root == "module" && path.len() == 1 && path[0] == "exports";
        if !export_object && (root == "module" || root == "exports" || path.iter().any(|p| p == "prototype")) {
            return None;
        }
        path.push(root.to_string());
        path.reverse();
        Some(path)
    }

    // --- object-literal / store helpers -------------------------------------------------

    /// Extracts the functions that an object literal holds. @param obj: the object.
    pub(super) fn extract_object_literal_functions(&mut self, obj: Node<'t>) {
        for (function, name) in self.literal_functions(obj) {
            self.extract_function(function, Some(name));
        }
    }

    /// The functions among an object literal's members, with the names their keys give them. @param obj: the literal.
    fn literal_functions(&self, obj: Node<'t>) -> Vec<(Node<'t>, String)> {
        let mut functions = Vec::new();
        for i in 0..obj.named_child_count() {
            let Some(member) = obj.named_child(i) else { continue };
            if member.kind() == "pair" {
                let key = member.child_by_field_name("key");
                let value = member.child_by_field_name("value");
                if let (Some(k), Some(v)) = (key, value) {
                    if matches!(v.kind(), "arrow_function" | "function_expression") {
                        let name = util::object_key_name(self.text(k));
                        functions.push((v, name));
                    } else if v.kind() == "call_expression" {
                        // `key: Effect.fn("…")(function* () {…})` — see
                        // curried_wrapper_bound_name.
                        let fun = v
                            .child_by_field_name("arguments")
                            .and_then(|a| a.named_child(0));
                        if let Some(f) = fun {
                            if let Some(bound) = self.curried_wrapper_bound_name(f) {
                                functions.push((f, bound));
                            }
                        }
                    }
                }
            } else if member.kind() == "method_definition" {
                if let Some(k) = member.child_by_field_name("name") {
                    let name = util::object_key_name(self.text(k));
                    functions.push((member, name));
                }
            }
        }
        functions
    }

    fn find_initializer_returned_object(&self, call: Node<'t>, depth: u32) -> Option<Node<'t>> {
        stack_guard!();
        if depth > 4 {
            return None;
        }
        let args = call.child_by_field_name("arguments")?;
        for i in 0..args.named_child_count() {
            let Some(arg) = args.named_child(i) else { continue };
            if matches!(arg.kind(), "arrow_function" | "function_expression") {
                if let Some(obj) = self.function_returned_object(arg) {
                    return Some(obj);
                }
            } else if arg.kind() == "call_expression" {
                if let Some(obj) = self.find_initializer_returned_object(arg, depth + 1) {
                    return Some(obj);
                }
            }
        }
        None
    }

    fn function_returned_object(&self, fn_node: Node<'t>) -> Option<Node<'t>> {
        fn as_object<'t>(n: Node<'t>) -> Option<Node<'t>> {
            stack_guard!();
            match n.kind() {
                "object" | "object_expression" => Some(n),
                "parenthesized_expression" => {
                    for i in 0..n.named_child_count() {
                        if let Some(inner) = n.named_child(i).and_then(as_object) {
                            return Some(inner);
                        }
                    }
                    None
                }
                _ => None,
            }
        }
        let body = fn_node.child_by_field_name("body")?;
        if let Some(direct) = as_object(body) {
            return Some(direct);
        }
        if body.kind() == "statement_block" {
            for i in 0..body.named_child_count() {
                let Some(stmt) = body.named_child(i) else { continue };
                if stmt.kind() != "return_statement" {
                    continue;
                }
                for j in 0..stmt.named_child_count() {
                    if let Some(obj) = stmt.named_child(j).and_then(as_object) {
                        return Some(obj);
                    }
                }
            }
        }
        None
    }

    pub(super) fn object_has_inline_functions(&self, obj: Node) -> bool {
        for i in 0..obj.named_child_count() {
            let Some(member) = obj.named_child(i) else { continue };
            if member.kind() == "method_definition" {
                return true;
            }
            if member.kind() == "pair" {
                if let Some(v) = member.child_by_field_name("value") {
                    if matches!(v.kind(), "arrow_function" | "function_expression") {
                        return true;
                    }
                }
            }
        }
        false
    }

    fn find_rtk_endpoints_object(&self, call: Node<'t>) -> Option<Node<'t>> {
        let callee = call.child_by_field_name("function")?;
        let callee_name = match callee.kind() {
            "identifier" => self.text(callee),
            "member_expression" => {
                let prop = callee.child_by_field_name("property").unwrap_or(callee);
                self.text(prop)
            }
            _ => "",
        };
        if callee_name != "createApi" && callee_name != "injectEndpoints" {
            return None;
        }
        let args = call.child_by_field_name("arguments")?;
        for i in 0..args.named_child_count() {
            let Some(arg) = args.named_child(i) else { continue };
            if !matches!(arg.kind(), "object" | "object_expression") {
                continue;
            }
            for j in 0..arg.named_child_count() {
                let Some(member) = arg.named_child(j) else { continue };
                if member.kind() == "pair" {
                    let Some(key) = member.child_by_field_name("key") else { continue };
                    if self.text(key) != "endpoints" {
                        continue;
                    }
                    if let Some(value) = member.child_by_field_name("value") {
                        if matches!(value.kind(), "arrow_function" | "function_expression") {
                            return self.function_returned_object(value);
                        }
                    }
                } else if member.kind() == "method_definition" {
                    let Some(key) = member.child_by_field_name("name") else { continue };
                    if self.text(key) != "endpoints" {
                        continue;
                    }
                    return self.function_returned_object(member);
                }
            }
        }
        None
    }

    fn extract_rtk_endpoints(&mut self, obj: Node<'t>) {
        for i in 0..obj.named_child_count() {
            let Some(member) = obj.named_child(i) else { continue };
            if member.kind() != "pair" {
                continue;
            }
            let key = member.child_by_field_name("key");
            let value = member.child_by_field_name("value");
            let (Some(key), Some(value)) = (key, value) else { continue };
            if value.kind() != "call_expression" {
                continue;
            }
            let Some(callee) = value.child_by_field_name("function") else { continue };
            if callee.kind() != "member_expression" {
                continue;
            }
            let method = self.text(callee.child_by_field_name("property").unwrap_or(callee));
            if method != "query" && method != "mutation" && method != "infiniteQuery" {
                continue;
            }
            let key_name = util::object_key_name(self.text(key));
            if let Some(handler) = self.rtk_endpoint_handler(value) {
                self.extract_function(handler, Some(key_name));
            } else {
                // Config-only endpoint: bare node spanning the builder call.
                let (sig, _) = util::slice_utf16(self.text(value), 80);
                let row = self.create_node(
                    "function",
                    &key_name,
                    value,
                    Extra { signature: Some(sig), ..Extra::default() },
                );
                if let Some(row) = row {
                    self.stack.push(Scope { row, kind: "function", name: key_name });
                    self.visit_function_body(value);
                    self.stack.pop();
                }
            }
        }
    }

    fn rtk_endpoint_handler(&self, call: Node<'t>) -> Option<Node<'t>> {
        let args = call.child_by_field_name("arguments")?;
        for i in 0..args.named_child_count() {
            let Some(arg) = args.named_child(i) else { continue };
            if !matches!(arg.kind(), "object" | "object_expression") {
                continue;
            }
            let mut query_fn: Option<Node> = None;
            let mut query: Option<Node> = None;
            let mut first_fn: Option<Node> = None;
            for j in 0..arg.named_child_count() {
                let Some(member) = arg.named_child(j) else { continue };
                let mut fn_node: Option<Node> = None;
                let mut key_name = "";
                if member.kind() == "pair" {
                    if let Some(v) = member.child_by_field_name("value") {
                        if matches!(v.kind(), "arrow_function" | "function_expression") {
                            fn_node = Some(v);
                            if let Some(k) = member.child_by_field_name("key") {
                                key_name = self.text(k);
                            }
                        }
                    }
                } else if member.kind() == "method_definition" {
                    fn_node = Some(member);
                    if let Some(k) = member.child_by_field_name("name") {
                        key_name = self.text(k);
                    }
                }
                let Some(f) = fn_node else { continue };
                if key_name == "queryFn" {
                    query_fn = Some(f);
                } else if key_name == "query" {
                    query = Some(f);
                }
                if first_fn.is_none() {
                    first_fn = Some(f);
                }
            }
            if let Some(f) = query_fn.or(query).or(first_fn) {
                return Some(f);
            }
        }
        None
    }

    pub(super) fn looks_like_vue_store_file(&mut self) -> bool {
        if let Some(v) = self.vue_store_file {
            return v;
        }
        let mut seen: std::collections::HashSet<&str> = std::collections::HashSet::new();
        for m in util::vue_store_signal().find_iter(self.src) {
            seen.insert(m.as_str());
            if seen.len() >= 2 {
                break;
            }
        }
        let v = seen.len() >= 2;
        self.vue_store_file = Some(v);
        v
    }

    fn find_vue_store_collection_objects(&self, call: Node<'t>) -> Vec<Node<'t>> {
        let callee = call
            .child_by_field_name("function")
            .or_else(|| call.child_by_field_name("constructor"));
        let Some(callee) = callee else { return vec![] };
        let callee_name = match callee.kind() {
            "identifier" => self.text(callee),
            "member_expression" => self.text(callee.child_by_field_name("property").unwrap_or(callee)),
            _ => "",
        };
        if !matches!(callee_name, "defineStore" | "createStore" | "Store") {
            return vec![];
        }
        let Some(args) = call.child_by_field_name("arguments") else { return vec![] };
        let mut objects = Vec::new();
        for i in 0..args.named_child_count() {
            let Some(arg) = args.named_child(i) else { continue };
            if !matches!(arg.kind(), "object" | "object_expression") {
                continue;
            }
            for j in 0..arg.named_child_count() {
                let Some(member) = arg.named_child(j) else { continue };
                if member.kind() != "pair" {
                    continue;
                }
                let Some(key) = member.child_by_field_name("key") else { continue };
                if !is_vue_collection_name(self.text(key)) {
                    continue;
                }
                if let Some(value) = member.child_by_field_name("value") {
                    if matches!(value.kind(), "object" | "object_expression") {
                        objects.push(value);
                    }
                }
            }
        }
        objects
    }

    /// extractStoreCollectionMethods: whether the object has an actions/mutations/getters
    /// collection, whose methods are extracted.
    fn extract_store_collection_methods(&mut self, config: Node<'t>) -> bool {
        let mut found = false;
        for i in 0..config.named_child_count() {
            let Some(member) = config.named_child(i) else { continue };
            if member.kind() != "pair" {
                continue;
            }
            let Some(key) = member.child_by_field_name("key") else { continue };
            if !is_vue_collection_name(self.text(key)) {
                continue;
            }
            if let Some(value) = member.child_by_field_name("value") {
                if matches!(value.kind(), "object" | "object_expression") {
                    self.extract_object_literal_functions(value);
                    found = true;
                }
            }
        }
        found
    }

    /// extractDefaultExportObject (upstream b66de29e, their #3393): `export default { … }`, read
    /// one of two ways; true when the statement's subtree is handled here. A Vuex module in a
    /// store file has its collections' methods extracted, and a store file's default object with
    /// neither a collection nor a function member is skipped, as before. Any other object with
    /// function members owns them under a constant named for the export, `default` (members
    /// `default::fetchUser`), exported, its other members walked under it. A single-file
    /// component's script is not read so.
    pub(super) fn extract_default_export_object(&mut self, statement: Node<'t>) -> bool {
        let Some(value) = statement.child_by_field_name("value") else { return false };
        if !matches!(value.kind(), "object" | "object_expression") {
            return false;
        }
        if self.looks_like_vue_store_file() && self.extract_store_collection_methods(value) {
            return true;
        }
        let obj = if is_sfc_script_host(self.file_path) { None } else { self.owned_object_value(Some(value)) };
        let Some(obj) = obj else { return self.looks_like_vue_store_file() };
        let extra = Extra {
            docstring: crate::docstring::preceding_docstring(statement, self.src),
            signature: Some(util::init_signature(self.text(obj))),
            is_exported: Some(true),
            ..Extra::default()
        };
        let Some(row) = self.create_node("constant", "default", statement, extra) else {
            return self.looks_like_vue_store_file();
        };
        self.extract_owned_object_members(obj, row, "constant", "default", true, false, false);
        true
    }

    fn find_pinia_setup_fn(&self, call: Node<'t>) -> Option<Node<'t>> {
        let callee = call.child_by_field_name("function")?;
        if callee.kind() != "identifier" || self.text(callee) != "defineStore" {
            return None;
        }
        let args = call.child_by_field_name("arguments")?;
        for i in 0..args.named_child_count() {
            let Some(arg) = args.named_child(i) else { continue };
            if !matches!(arg.kind(), "arrow_function" | "function_expression") {
                continue;
            }
            if let Some(body) = arg.child_by_field_name("body") {
                if body.kind() == "statement_block" {
                    return Some(arg);
                }
            }
        }
        None
    }

    fn extract_pinia_setup_body(&mut self, setup: Node<'t>) {
        let Some(body) = setup.child_by_field_name("body") else { return };
        if body.kind() != "statement_block" {
            return;
        }
        for i in 0..body.named_child_count() {
            let Some(stmt) = body.named_child(i) else { continue };
            if stmt.kind() == "function_declaration" {
                self.extract_function(stmt, None);
            } else if is_variable_type(stmt.kind()) {
                for j in 0..stmt.named_child_count() {
                    let Some(decl) = stmt.named_child(j) else { continue };
                    if decl.kind() != "variable_declarator" {
                        continue;
                    }
                    if let Some(v) = decl.child_by_field_name("value") {
                        if matches!(v.kind(), "arrow_function" | "function_expression") {
                            self.extract_function(v, None);
                        }
                    }
                }
            }
        }
    }

    // --- extractTypeAlias + members (#359, #634) -------------------------------------

    /// Returns skipChildren, always false on the TS path. @param node: type alias declaration node.
    pub(super) fn extract_type_alias(&mut self, node: Node<'t>) -> bool {
        let name = self.extract_name(node);
        if name == "<anonymous>" {
            return false;
        }
        let extra = Extra {
            docstring: crate::docstring::preceding_docstring(node, self.src),
            is_exported: Some(self.is_exported(node)),
            ..Extra::default()
        };
        let Some(row) = self.create_node("type_alias", &name, node, extra) else {
            return false;
        };
        self.extract_type_parameter_refs(node, row);
        if let Some(value) = node.child_by_field_name("value") {
            self.extract_type_refs_from_subtree(value, row);
            self.extract_ts_type_alias_members(value, row, &name);
            self.extract_ts_tuple_contract_names(value, row, &name);
        }
        false
    }

    /// Extracts the members of the object types that an alias is made of. @param value: the type; @param alias_row: the row of the alias; @param alias_name: its name.
    fn extract_ts_type_alias_members(&mut self, value: Node<'t>, alias_row: u32, alias_name: &str) {
        let object_types = object_types_in(value);

        self.stack.push(Scope { row: alias_row, kind: "type_alias", name: alias_name.to_string() });
        for obj_type in object_types {
            for i in 0..obj_type.named_child_count() {
                let Some(child) = obj_type.named_child(i) else { continue };
                if !matches!(child.kind(), "property_signature" | "method_signature") {
                    continue;
                }
                let Some(name_node) = child.child_by_field_name("name") else { continue };
                let member_name = self.text(name_node).to_string();
                if member_name.is_empty() {
                    continue;
                }
                let member_kind: &'static str = if child.kind() == "method_signature"
                    || self.is_ts_function_typed_property(child)
                {
                    "method"
                } else {
                    "property"
                };
                let extra = Extra {
                    docstring: crate::docstring::preceding_docstring(child, self.src),
                    signature: Some(self.text(child).to_string()),
                    qualified_name: Some(format!("{alias_name}::{member_name}")),
                    ..Extra::default()
                };
                self.create_node(member_kind, &member_name, child, extra);
                self.extract_type_annotations(child, alias_row);
            }
        }
        self.stack.pop();
    }

    fn extract_ts_tuple_contract_names(&mut self, value: Node<'t>, alias_row: u32, alias_name: &str) {
        let mut tuples: Vec<Node> = Vec::new();
        fn collect<'t>(n: Node<'t>, depth: u32, out: &mut Vec<Node<'t>>) {
            stack_guard!();
            if depth > 6 {
                return;
            }
            if n.kind() == "tuple_type" {
                out.push(n);
            }
            for i in 0..n.named_child_count() {
                if let Some(c) = n.named_child(i) {
                    collect(c, depth + 1, out);
                }
            }
        }
        collect(value, 0, &mut tuples);
        if tuples.is_empty() {
            return;
        }

        self.stack.push(Scope { row: alias_row, kind: "type_alias", name: alias_name.to_string() });
        for tuple in tuples {
            for i in 0..tuple.named_child_count() {
                let Some(entry) = tuple.named_child(i) else { continue };
                if entry.kind() != "generic_type" {
                    continue;
                }
                let Some(type_args) = entry.child_by_field_name("type_arguments") else { continue };
                for j in 0..type_args.named_child_count() {
                    let Some(arg) = type_args.named_child(j) else { continue };
                    if arg.kind() != "literal_type" {
                        continue;
                    }
                    let Some(str_node) = arg.named_child(0) else { continue };
                    if str_node.kind() != "string" {
                        continue;
                    }
                    let name = util::object_key_name(self.text(str_node).trim());
                    if !util::ident_dollar().is_match(&name) {
                        continue;
                    }
                    let collapsed = collapse_ws(self.text(entry));
                    let (signature, _) = util::slice_utf16(collapsed.trim(), 120);
                    let extra = Extra {
                        signature: Some(signature),
                        qualified_name: Some(format!("{alias_name}::{name}")),
                        ..Extra::default()
                    };
                    self.create_node("method", &name, entry, extra);
                }
            }
        }
        self.stack.pop();
    }

    fn is_ts_function_typed_property(&self, property_signature: Node) -> bool {
        let Some(type_anno) = property_signature.child_by_field_name("type") else {
            return false;
        };
        for i in 0..type_anno.named_child_count() {
            if let Some(inner) = type_anno.named_child(i) {
                if inner.kind() == "function_type" {
                    return true;
                }
            }
        }
        false
    }

    // --- extractImport + binding refs ---------------------------------------------------

    pub(super) fn extract_import(&mut self, node: Node<'t>) {
        if self.variant.is_cf() {
            return self.extract_cf_import(node);
        }
        let import_text = self.text(node).trim().to_string();
        // typescriptExtractor.extractImport: the `source` field, quotes stripped
        // globally. A missing/empty module means the hook declined — no node.
        let Some(source_field) = node.child_by_field_name("source") else { return };
        let module_name: String = self
            .text(source_field)
            .chars()
            .filter(|c| *c != '\'' && *c != '"')
            .collect();
        if module_name.is_empty() {
            return;
        }
        self.create_node(
            "import",
            &module_name,
            node,
            Extra { signature: Some(import_text), ..Extra::default() },
        );
        let parent = self.top_row();
        self.push_ref(parent, &module_name.clone(), edge_kind_index("imports").unwrap(), node);
        self.emit_import_binding_refs(node, parent);
    }

    fn emit_import_binding_refs(&mut self, node: Node<'t>, from_row: u32) {
        let clause = (0..node.named_child_count())
            .filter_map(|i| node.named_child(i))
            .find(|c| c.kind() == "import_clause");
        let Some(clause) = clause else { return }; // side-effect import

        let imports_kind = edge_kind_index("imports").unwrap();
        let push = |w: &mut Self, name_node: Option<Node>| {
            let Some(n) = name_node else { return };
            let name = w.text(n).to_string();
            if name.is_empty() {
                return;
            }
            w.push_ref(from_row, &name, imports_kind, n);
        };

        for i in 0..clause.named_child_count() {
            let Some(child) = clause.named_child(i) else { continue };
            match child.kind() {
                "identifier" => push(self, Some(child)),
                "named_imports" => {
                    for j in 0..child.named_child_count() {
                        let Some(spec) = child.named_child(j) else { continue };
                        if spec.kind() != "import_specifier" {
                            continue;
                        }
                        let n = spec
                            .child_by_field_name("alias")
                            .or_else(|| spec.child_by_field_name("name"))
                            .or_else(|| spec.named_child(0));
                        push(self, n);
                    }
                }
                "namespace_import" => {
                    let n = (0..child.named_child_count())
                        .filter_map(|k| child.named_child(k))
                        .find(|c| c.kind() == "identifier")
                        .or_else(|| child.named_child(0));
                    push(self, n);
                }
                _ => {}
            }
        }
    }

    pub(super) fn emit_re_export_refs(&mut self, node: Node<'t>) {
        let from_row = self.top_row();
        let clause = (0..node.named_child_count())
            .filter_map(|i| node.named_child(i))
            .find(|c| c.kind() == "export_clause");
        let Some(clause) = clause else { return }; // `export * from './y'`
        let imports_kind = edge_kind_index("imports").unwrap();
        for i in 0..clause.named_child_count() {
            let Some(spec) = clause.named_child(i) else { continue };
            if spec.kind() != "export_specifier" {
                continue;
            }
            let name_node = spec.child_by_field_name("name").or_else(|| spec.named_child(0));
            let Some(n) = name_node else { continue };
            let name = self.text(n).to_string();
            if name.is_empty() || name == "default" {
                continue;
            }
            self.push_ref(from_row, &name, imports_kind, n);
        }
    }

    // --- extractCall (TS/JS generic tail) -------------------------------------------------

    /// Identifier-rooted member chains have no inferred property type (#1566),
    /// including host API chains (#1707). Keep the existing window namespace
    /// escape; call-result and `this` receivers are outside this guard.
    fn is_unresolved_member_chain(&self, receiver: Node<'t>) -> bool {
        let mut cur = receiver;
        if !matches!(cur.kind(), "member_expression" | "subscript_expression") {
            return false;
        }
        while matches!(cur.kind(), "member_expression" | "subscript_expression") {
            match cur.child_by_field_name("object") {
                Some(next) => cur = next,
                None => return false,
            }
        }
        cur.kind() == "identifier" && self.text(cur) != "window"
    }

    /// Records what a call names. @param node: the call.
    pub(super) fn extract_call(&mut self, node: Node<'t>) {
        if self.variant.is_cf() {
            return self.extract_cf_call(node);
        }
        if self.stack.is_empty() {
            return;
        }
        if self.variant == Variant::Arkts {
            if !self.extract_arkui_call(node) {
                self.extract_arkts_call(node);
            }
            return;
        }
        let raw = node.child_by_field_name("function").or_else(|| node.named_child(0));
        let func = raw.map(|f| self.peel_await_callee(f));
        // Where the reference sits: the call, or the callee an `await` was
        // peeled off (`await f<T>(x)` starts at `await`; the call to `f`
        // starts where `f` does, as in `await f(x)`). Mirrors refStart.
        let mut at = match (raw, func) {
            (Some(r), Some(f)) if r.id() != f.id() => f,
            _ => node,
        };
        let mut callee_name = String::new();

        if let Some(func) = func {
            if func.kind() == "member_expression" {
                let property = func
                    .child_by_field_name("property")
                    .or_else(|| func.child_by_field_name("field"))
                    .or_else(|| func.named_child(1));
                if let Some(property) = property {
                    let method_name = self.text(property);
                    let receiver = func
                        .child_by_field_name("object")
                        .or_else(|| func.child_by_field_name("operand"))
                        .or_else(|| func.child_by_field_name("argument"))
                        .or_else(|| func.named_child(0))
                        // Look through `(x)`, `x!`, `(x as T)`, `(await f())`
                        // (mirrors peelTsJsReceiver).
                        .map(peel_receiver);
                    // Literal receivers call builtins, never project symbols (#1230).
                    if let Some(r) = receiver {
                        if is_literal_receiver(r.kind()) {
                            return;
                        }
                    }
                    let recv_ident = receiver.filter(|r| {
                        matches!(r.kind(), "identifier" | "simple_identifier" | "field_identifier")
                    });
                    if let Some(r) = recv_ident {
                        let receiver_name = self.text(r);
                        if !matches!(receiver_name, "self" | "this" | "cls" | "super") {
                            callee_name = format!("{receiver_name}.{method_name}");
                        } else {
                            callee_name = method_name.to_string();
                        }
                    } else if receiver.is_some_and(|r| self.is_unresolved_member_chain(r)) {
                        // Retain the call site for effects without guessing a
                        // project method. Mirrors the TS extraction path.
                        let chain = self.text(func).replace("?.", ".");
                        let Some(chain) = Self::plain_member_name_with_subscripts(&chain) else { return self.push_typed_call(property) };
                        callee_name = chain;
                    } else if let Some(field) = receiver.and_then(|r| self.this_field_of(r)) {
                        // `this.<field>.<method>()` — keep the field so the
                        // resolver can read its declared type (#1496). Mirrors
                        // TreeSitterExtractor.extractCall.
                        callee_name = format!("this.{field}.{method_name}");
                    } else if let Some(element) = receiver.and_then(|r| self.this_subscript_of(r)) {
                        // `this.<field>[k].<method>()` — an element of the
                        // field, typed by the resolver from the field's
                        // declaration; `this['svc']` is the field itself.
                        // Mirrors TreeSitterExtractor.extractCall.
                        callee_name = format!("{element}.{method_name}");
                    } else if let Some(r) = receiver.filter(|r| r.kind() == "call_expression") {
                        // Call receiver — `make().run()` (#1683): keep the inner
                        // callee as `<inner>().<method>`, or emit nothing when it
                        // is not a plain name / member chain. Mirrors
                        // TreeSitterExtractor.extractCall.
                        let Some(inner) = self.plain_inner_callee(r) else { return self.push_typed_call(property) };
                        callee_name = format!("{inner}().{method_name}");
                    } else if let Some(r) = receiver.filter(|r| r.kind() == "new_expression") {
                        // Constructor receiver — `new Runner().run()`: keep the
                        // class as `new <Class>().<method>` so the resolver
                        // resolves the method on it or nowhere; emit nothing for
                        // a constructor that is not a plain name / member chain.
                        // Mirrors TreeSitterExtractor.extractCall.
                        let Some(ctor) = r
                            .child_by_field_name("constructor")
                            .and_then(|c| Self::plain_member_name(self.text(c)))
                        else {
                            return self.push_typed_call(property);
                        };
                        // `new this.constructor().copy(this)`, a static
                        // `new this().init()`: an instance of the enclosing
                        // class keeps the bare method name, as a call on
                        // `this` does.
                        callee_name = if ctor == "this" || ctor == "this.constructor" {
                            method_name.to_string()
                        } else {
                            format!("new {ctor}().{method_name}")
                        };
                    } else if receiver.is_some_and(|r| !keeps_bare_receiver(r, self.src)) {
                        return self.push_typed_call(property);
                    } else {
                        callee_name = method_name.to_string();
                    }
                }
            } else {
                // A callee that names nothing (a call, a function, a
                // subscript) is no reference. Mirrors tsJsCalleeName.
                match self.callee_name_of(func) {
                    Some((name, name_at)) => {
                        callee_name = name;
                        at = name_at;
                    }
                    None => return,
                }
            }
        }

        // Parenthesized-callee normalization (`(fn)()` → fn).
        if !callee_name.is_empty() {
            if let Some(c) = util::paren_conversion().captures(&callee_name) {
                callee_name = c[1].to_string();
            }
        }

        if !callee_name.is_empty() {
            self.push_call_ref(&callee_name.clone(), at);
        }
    }

    /// Refers to a method called on an expression that no name stands for, as `().method` where the method's name is: only the receiver's type can say what it reaches.
    /// @param property: the method's name.
    fn push_typed_call(&mut self, property: Node<'t>) {
        let extension = self.file_path.rsplit('.').next().unwrap_or_default();
        if ["ts", "mts", "cts", "tsx", "js", "mjs", "cjs", "jsx"].iter().any(|e| extension.eq_ignore_ascii_case(e)) {
            let name = format!("().{}", self.text(property));
            self.push_call_ref(&name, property);
        }
    }

    /// The arkts branch of extractCall (tree-sitter.ts): an ArkUI component (`Text(x).fontSize(16)`
    /// is ONE node), a chained attribute on a call result, and a detached chain segment. Each
    /// attribute is a `.attr` call; an `onXxx(this.handler)` binding also calls the handler.
    /// False when the node is an ordinary call.
    fn extract_arkui_call(&mut self, node: Node<'t>) -> bool {
        let is_on = |name: &str| name.len() > 2 && name.starts_with("on") && name.as_bytes()[2].is_ascii_uppercase();
        match node.kind() {
            "arkui_component_expression" => {
                if let Some(component) = node.child_by_field_name("function").filter(|f| f.kind() == "identifier") {
                    let name = self.text(component);
                    self.push_call_ref(name, node);
                }
                for i in 0..node.child_count() {
                    let Some(child) = node.child(i).filter(|c| c.kind() == "property_identifier") else { continue };
                    self.arkui_attr(child);
                    if is_on(self.text(child)) {
                        let mut args = None;
                        for k in i + 1..node.child_count() {
                            let Some(next) = node.child(k) else { continue };
                            if next.kind() == "property_identifier" {
                                break;
                            }
                            if next.kind() == "arguments" {
                                args = Some(next);
                                break;
                            }
                        }
                        self.arkui_this_handlers(args);
                    }
                }
                true
            }
            "call_expression" => {
                let func = node.child_by_field_name("function");
                if let Some(f) = func.filter(|f| matches!(f.kind(), "member_expression" | "arkui_dsl_decorator_member_expression")) {
                    let object = f.child_by_field_name("object");
                    if let Some(prop) = f.child_by_field_name("property") {
                        if f.kind() == "arkui_dsl_decorator_member_expression"
                            || object.is_some_and(|o| matches!(o.kind(), "call_expression" | "arkui_component_expression"))
                        {
                            self.arkui_attr(prop);
                            if is_on(self.text(prop)) {
                                self.arkui_this_handlers(node.child_by_field_name("arguments"));
                            }
                            return true;
                        }
                    }
                }
                if let Some(f) = func.filter(|f| f.kind() == "identifier") {
                    let mut p = node.parent();
                    while let Some(up) = p.filter(|u| matches!(u.kind(), "member_expression" | "call_expression")) {
                        p = up.parent();
                    }
                    if p.is_some_and(|p| p.kind() == "leading_dot_expression") {
                        self.arkui_attr(f);
                        if is_on(self.text(f)) {
                            self.arkui_this_handlers(node.child_by_field_name("arguments"));
                        }
                        return true;
                    }
                }
                false
            }
            "leading_dot_expression" => {
                let only = if node.named_child_count() == 1 { node.named_child(0) } else { None };
                if let Some(only) = only.filter(|o| o.kind() == "identifier") {
                    self.arkui_attr(only);
                    if is_on(self.text(only)) {
                        let paren = node
                            .parent()
                            .and_then(|stmt| stmt.next_named_sibling())
                            .and_then(|next| next.named_child(0))
                            .filter(|p| p.kind() == "parenthesized_expression");
                        if paren.is_some() {
                            self.arkui_this_handlers(paren);
                        }
                    }
                }
                true
            }
            _ => false,
        }
    }

    /// A chained ArkUI attribute: a call of `.<attr>`, which resolves only to an attribute helper.
    fn arkui_attr(&mut self, name_node: Node<'t>) {
        let name = self.text(name_node);
        if !name.is_empty() {
            self.push_call_ref(&format!(".{name}"), name_node);
        }
    }

    /// Each bare `this.handler` among an on-attribute's arguments is a call of `handler`.
    fn arkui_this_handlers(&mut self, args: Option<Node<'t>>) {
        let Some(args) = args else { return };
        for j in 0..args.named_child_count() {
            let Some(arg) = args.named_child(j).filter(|a| a.kind() == "member_expression") else { continue };
            let object = arg.child_by_field_name("object");
            if let (Some(_), Some(prop)) = (object.filter(|o| o.kind() == "this"), arg.child_by_field_name("property")) {
                let name = self.text(prop);
                self.push_call_ref(name, arg);
            }
        }
    }

    /// The generic extractCall path as it runs for ArkTS, which is outside TS_JS_CHAIN_LANGUAGES:
    /// the callee past `await` and prefix operators; a member call keeps an identifier receiver
    /// (`x.m`) and is otherwise the bare method name; any other callee is its text.
    fn extract_arkts_call(&mut self, node: Node<'t>) {
        let raw = node.child_by_field_name("function").or_else(|| node.named_child(0));
        let Some(raw) = raw else { return };
        let func = self.peel_await_callee(raw);
        let at = if func.id() != raw.id() { func } else { node };
        let mut callee_name;
        if func.kind() == "member_expression" {
            let property = func
                .child_by_field_name("property")
                .or_else(|| func.child_by_field_name("field"))
                .or_else(|| func.named_child(1));
            let Some(property) = property else { return };
            let method_name = self.text(property);
            let receiver = func
                .child_by_field_name("object")
                .or_else(|| func.child_by_field_name("operand"))
                .or_else(|| func.child_by_field_name("argument"))
                .or_else(|| func.named_child(0));
            if receiver.is_some_and(|r| is_literal_receiver(r.kind())) {
                return;
            }
            callee_name = match receiver.filter(|r| matches!(r.kind(), "identifier" | "simple_identifier" | "field_identifier")) {
                Some(r) if !matches!(self.text(r), "self" | "this" | "cls" | "super") => format!("{}.{method_name}", self.text(r)),
                _ => method_name.to_string(),
            };
        } else {
            callee_name = self.text(func).to_string();
        }
        if let Some(c) = util::paren_conversion().captures(&callee_name) {
            callee_name = c[1].to_string();
        }
        if !callee_name.is_empty() {
            self.push_call_ref(&callee_name, at);
        }
    }

    /// The name a non-member callee writes, past `(fn)`, `fn!`, `(fn as F)`,
    /// `await` and a tag's type arguments (`css<Props>`), or None for one that
    /// names nothing: a call, a function, a subscript, `(0, fn)`. A dotted
    /// chain keeps its text, `(a.b)()` → `a.b`. The node is where the name
    /// starts, which is where the reference sits. Mirrors tsJsCalleeName.
    fn callee_name_of(&self, func: Node<'t>) -> Option<(String, Node<'t>)> {
        let mut cur = peel_receiver(func);
        while cur.kind() == "instantiation_expression" {
            let inner = cur.child_by_field_name("function").or_else(|| cur.named_child(0))?;
            cur = peel_receiver(inner);
        }
        match cur.kind() {
            "identifier" | "super" | "import" => Some((self.text(cur).to_string(), cur)),
            "member_expression" => {
                let chain: String = self.text(cur).chars().filter(|c| !c.is_whitespace()).collect();
                util::dotted_chain().is_match(&chain).then_some((chain, cur))
            }
            _ => None,
        }
    }

    // --- extractInstantiation -----------------------------------------------------------

    /// `this.<field>` as a member_expression receiver → Some(field) (#1496, #1987).
    fn this_field_of(&self, receiver: Node<'t>) -> Option<String> {
        if receiver.kind() != "member_expression" {
            return None;
        }
        let object = receiver.child_by_field_name("object")?;
        let property = receiver.child_by_field_name("property")?;
        // An ES private field (`this.#items`) keeps its `#` (#1987).
        if object.kind() != "this"
            || !matches!(property.kind(), "property_identifier" | "private_property_identifier")
        {
            return None;
        }
        Some(self.text(property).to_string())
    }

    /// A receiver subscripting the enclosing class's object: `this.<field>[k]`
    /// → `this.<field>[]`, `this['svc']` → `this.svc`; None for any other
    /// subscript. Mirrors tsThisSubscriptReceiver.
    fn this_subscript_of(&self, receiver: Node<'t>) -> Option<String> {
        if receiver.kind() != "subscript_expression" {
            return None;
        }
        let object = peel_receiver(receiver.child_by_field_name("object")?);
        if object.kind() == "this" {
            let index = receiver.child_by_field_name("index")?;
            if index.kind() != "string" {
                return None;
            }
            let text = self.text(index);
            let quoted = text.len() >= 2
                && (text.starts_with('\'') || text.starts_with('"'))
                && text.ends_with(&text[..1]);
            let key = if quoted { &text[1..text.len() - 1] } else { return None };
            let mut chars = key.chars();
            let first = chars.next()?;
            if !(first.is_ascii_alphabetic() || first == '_' || first == '$')
                || !chars.all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '$')
            {
                return None;
            }
            return Some(format!("this.{key}"));
        }
        self.this_field_of(object).map(|field| format!("this.{field}[]"))
    }

    /// `await f<T>(x)` parses with `await f` as the callee (#2586), and a
    /// prefix operator over a generic call the same way
    /// (`!settings.get<boolean>('X')`, `void apiRequest<T>()`); the call is to
    /// `f`. Peels every `await` and prefix operator, skipping a comment written
    /// after an `await`. TS-family only. Mirrors peelTsPrefixedCallee.
    fn peel_await_callee(&self, node: Node<'t>) -> Node<'t> {
        if !self.variant.is_ts() {
            return node;
        }
        let mut cur = node;
        loop {
            let inner = match cur.kind() {
                "unary_expression" => cur.child_by_field_name("argument"),
                "await_expression" => {
                    let mut walker = cur.walk();
                    let found = cur.named_children(&mut walker).find(|c| c.kind() != "comment");
                    found
                }
                _ => break,
            };
            let Some(inner) = inner else { break };
            cur = inner;
        }
        cur
    }

    /// The callee of a call-expression receiver when it is a plain identifier
    /// or member chain (`make`, `d.setdefault`), whitespace stripped (#1683).
    fn plain_inner_callee(&self, call: Node<'t>) -> Option<String> {
        let inner = self.peel_await_callee(call.child_by_field_name("function")?);
        if let Some(chain) = Self::plain_member_name_with_subscripts(self.text(inner)) {
            return Some(chain);
        }
        // Multi-hop: `m.self().build().run()` — the inner callee is
        // itself a call result; keep the whole chain so the resolver
        // can propagate hop by hop.
        if inner.kind() == "member_expression" {
            let property = inner
                .child_by_field_name("property")
                .or_else(|| inner.named_child(1))?;
            let object = inner
                .child_by_field_name("object")
                .or_else(|| inner.named_child(0))
                .map(peel_receiver)?;
            if object.kind() == "call_expression" {
                let base = self.plain_inner_callee(object)?;
                return Some(format!("{base}().{}", self.text(property)));
            }
        }
        None
    }

    /// A member chain with subscripts encoded for the resolver: an
    /// element access becomes `[]` (`list[0].run` → `list[].run`,
    /// `h.items[k].make` → `h.items[].make`) and a string-key access
    /// becomes the property (`obj['svc'].run` → `obj.svc.run`), so the
    /// receiver's element/property type can be propagated. None when
    /// what remains is not a plain member chain.
    fn plain_member_name_with_subscripts(source: &str) -> Option<String> {
        let mut out = String::with_capacity(source.len());
        let chars: Vec<char> = source.chars().collect();
        let mut i = 0;
        while i < chars.len() {
            if chars[i] == '[' {
                // Find the matching close bracket.
                let mut depth = 0i32;
                let mut j = i;
                while j < chars.len() {
                    match chars[j] {
                        '[' => depth += 1,
                        ']' => {
                            depth -= 1;
                            if depth == 0 {
                                break;
                            }
                        }
                        _ => {}
                    }
                    j += 1;
                }
                if j >= chars.len() {
                    return None;
                }
                let index: String = chars[i + 1..j].iter().collect();
                let index = index.trim();
                let key = index
                    .strip_prefix('\'')
                    .and_then(|t| t.strip_suffix('\''))
                    .or_else(|| index.strip_prefix('"').and_then(|t| t.strip_suffix('"')));
                match key {
                    Some(k)
                        if !k.is_empty()
                            && k.chars().next().is_some_and(|c| {
                                c.is_ascii_alphabetic() || c == '_' || c == '$'
                            })
                            && k.chars()
                                .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '$') =>
                    {
                        out.push('.');
                        out.push_str(k);
                    }
                    _ => out.push_str("[]"),
                }
                i = j + 1;
            } else {
                out.push(chars[i]);
                i += 1;
            }
        }
        let text: String = out.chars().filter(|c| !c.is_whitespace()).collect();
        if text.is_empty() {
            return None;
        }
        let ok = text.split('.').all(|seg| {
            let seg = seg.strip_suffix("[]").unwrap_or(seg);
            let mut chars = seg.chars();
            matches!(chars.next(), Some(c) if c.is_ascii_alphabetic() || c == '_' || c == '$')
                && chars.all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '$')
        });
        if ok { Some(text) } else { None }
    }

    fn plain_member_name(source: &str) -> Option<String> {
        let text: String = source.chars().filter(|c| !c.is_whitespace()).collect();
        if text.is_empty() {
            return None;
        }
        let ok = text.split('.').all(|seg| {
            let mut chars = seg.chars();
            matches!(chars.next(), Some(c) if c.is_ascii_alphabetic() || c == '_' || c == '$')
                && chars.all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '$')
        });
        if ok { Some(text) } else { None }
    }

    pub(super) fn extract_instantiation(&mut self, node: Node<'t>) {
        if self.stack.is_empty() {
            return;
        }
        let ctor = node
            .child_by_field_name("constructor")
            .or_else(|| node.child_by_field_name("type"))
            .or_else(|| node.child_by_field_name("name"))
            .or_else(|| node.named_child(0));
        let Some(ctor) = ctor else { return };

        let mut class_name = self.text(ctor).to_string();
        // `new Map<K, V>()` → Map.
        if let Some(lt) = class_name.find('<') {
            if lt > 0 {
                class_name.truncate(lt);
            }
        }
        // `new ns.Foo()` → Foo.
        let last_dot = class_name
            .rfind('.')
            .map(|i| i as isize)
            .unwrap_or(-1)
            .max(class_name.rfind("::").map(|i| i as isize).unwrap_or(-1));
        if last_dot >= 0 {
            class_name = class_name[(last_dot as usize + 1)..].to_string();
            // TS: .replace(/^[:.]/, '') — one leading colon-or-dot.
            if class_name.starts_with(':') || class_name.starts_with('.') {
                class_name.remove(0);
            }
        }
        let class_name = class_name.trim().to_string();
        if !class_name.is_empty() {
            let from = self.top_row();
            self.push_ref(from, &class_name, edge_kind_index("instantiates").unwrap(), node);
        }
    }

    // --- extractDecoratorsFor --------------------------------------------------------------

    pub(super) fn extract_decorators_for(&mut self, decl: Node<'t>, decorated_row: u32) {
        // 1. Direct children (method/property style).
        for i in 0..decl.named_child_count() {
            let Some(child) = decl.named_child(i) else { continue };
            self.consider_decorator(child, decorated_row);
            if child.kind() == "modifiers" {
                for j in 0..child.named_child_count() {
                    if let Some(m) = child.named_child(j) {
                        self.consider_decorator(m, decorated_row);
                    }
                }
            }
        }
        // 2. Preceding siblings (TypeScript class style), stopping at the
        //    first non-decorator so an earlier declaration's decorators never
        //    leak in. Matching by startIndex, not object identity.
        let Some(parent) = decl.parent() else { return };
        let decl_start = decl.start_byte();
        let mut decl_idx: isize = -1;
        for i in 0..parent.named_child_count() {
            if let Some(sib) = parent.named_child(i) {
                if sib.start_byte() == decl_start {
                    decl_idx = i as isize;
                    break;
                }
            }
        }
        if decl_idx > 0 {
            let mut j = decl_idx - 1;
            while j >= 0 {
                let Some(sib) = parent.named_child(j as usize) else {
                    j -= 1;
                    continue;
                };
                if !matches!(sib.kind(), "decorator" | "annotation" | "marker_annotation") {
                    break;
                }
                self.consider_decorator(sib, decorated_row);
                j -= 1;
            }
        }
    }

    fn consider_decorator(&mut self, n: Node<'t>, decorated_row: u32) {
        if !matches!(n.kind(), "decorator" | "annotation" | "marker_annotation" | "attribute") {
            return;
        }
        let mut target: Option<Node> = None;
        for i in 0..n.named_child_count() {
            let Some(child) = n.named_child(i) else { continue };
            if child.kind() == "call_expression" {
                target = child.child_by_field_name("function").or_else(|| child.named_child(0));
                if target.is_some() {
                    break;
                }
            }
            if matches!(
                child.kind(),
                "identifier" | "member_expression" | "scoped_identifier" | "navigation_expression"
                    | "user_type" | "type_identifier"
            ) {
                target = Some(child);
                break;
            }
        }
        let Some(target) = target else { return };
        let mut name = self.text(target).to_string();
        if let Some(lt) = name.find('<') {
            if lt > 0 {
                name.truncate(lt);
            }
        }
        let last_dot = name
            .rfind('.')
            .map(|i| i as isize)
            .unwrap_or(-1)
            .max(name.rfind("::").map(|i| i as isize).unwrap_or(-1));
        if last_dot >= 0 {
            name = name[(last_dot as usize + 1)..].to_string();
            if name.starts_with(':') || name.starts_with('.') {
                name.remove(0);
            }
        }
        let name = name.trim().to_string();
        if name.is_empty() {
            return;
        }
        self.push_ref(decorated_row, &name, edge_kind_index("decorates").unwrap(), n);
    }

    // --- extractInheritance (TS/JS clauses) ---------------------------------------------------

    pub(super) fn extract_inheritance(&mut self, node: Node<'t>, class_row: u32) {
        stack_guard!();
        let extends_kind = edge_kind_index("extends").unwrap();
        let implements_kind = edge_kind_index("implements").unwrap();
        for i in 0..node.named_child_count() {
            let Some(child) = node.named_child(i) else { continue };
            match child.kind() {
                // TS `extends_clause` (the other spellings are other grammars').
                "extends_clause" | "superclass" | "base_clause" | "extends_interfaces" => {
                    if let Some(target) = child.named_child(0) {
                        let name = self.supertype_name(target);
                        self.push_ref(class_row, &name, extends_kind, target);
                    }
                }
                "implements_clause" | "class_interface_clause" | "super_interfaces" | "interfaces" => {
                    for j in 0..child.named_child_count() {
                        if let Some(iface) = child.named_child(j) {
                            let name = self.supertype_name(iface);
                            self.push_ref(class_row, &name, implements_kind, iface);
                        }
                    }
                }
                // TS `interface Repo<T> extends Base, ns.Shape, Store<T>` — each
                // supertype is a `type` of the clause; a `generic_type` is named
                // by its `name` field (`Store`, never `Store<T>`).
                "extends_type_clause" => {
                    let mut cursor = child.walk();
                    let targets: Vec<Node<'t>> = child.children_by_field_name("type", &mut cursor).collect();
                    for target in targets {
                        let named = if target.kind() == "generic_type" {
                            target.child_by_field_name("name").unwrap_or(target)
                        } else {
                            target
                        };
                        let name = self.text(named).to_string();
                        self.push_ref(class_row, &name, extends_kind, target);
                    }
                }
                // JS `class Foo extends Bar` — class_heritage holds a bare
                // identifier without an extends_clause wrapper.
                "identifier" | "type_identifier" if node.kind() == "class_heritage" => {
                    let name = self.text(child).to_string();
                    self.push_ref(class_row, &name, extends_kind, child);
                }
                // TS class_heritage wraps extends/implements — recurse.
                "field_declaration_list" | "class_heritage" => {
                    self.extract_inheritance(child, class_row);
                }
                // CFML `component extends="Base" implements="IFoo,IBar" { … }`.
                "component_attribute" if node.kind() == "component" => {
                    self.cf_component_attribute_inheritance(child, class_row);
                }
                _ => {}
            }
        }
    }

    /// supertypeName — a parameterized supertype (`generic_type`) by the name
    /// before its type arguments: `Store` for `implements Store<string>`.
    fn supertype_name(&self, node: Node<'t>) -> String {
        if node.kind() == "generic_type" {
            let named = (0..node.named_child_count())
                .filter_map(|j| node.named_child(j))
                .find(|c| c.kind() != "type_arguments");
            if let Some(named) = named {
                return self.text(named).to_string();
            }
        }
        self.text(node).to_string()
    }

    // --- type annotations (#381 — TS family only) ----------------------------------------------

    /// @param node: declaration whose annotations are read; @param from_row: owning node row.
    pub(super) fn extract_type_annotations(&mut self, node: Node<'t>, from_row: u32) {
        if !self.variant.is_ts() {
            return;
        }
        self.extract_type_parameter_refs(node, from_row);
        if let Some(params) = node.child_by_field_name("parameters") {
            self.extract_type_refs_from_subtree(params, from_row);
        }
        let ret = node.child_by_field_name("return_type");
        if let Some(ret) = ret {
            self.extract_type_refs_from_subtree(ret, from_row);
        }
        let type_annotation = (0..node.named_child_count())
            .filter_map(|i| node.named_child(i))
            .find(|c| c.kind() == "type_annotation" && Some(c.id()) != ret.map(|r| r.id()));
        if let Some(ta) = type_annotation {
            self.extract_type_refs_from_subtree(ta, from_row);
        }
    }

    /// @param node: declaration carrying type parameters; @param from_row: owning node row.
    pub(super) fn extract_type_parameter_refs(&mut self, node: Node<'t>, from_row: u32) {
        if !self.variant.is_ts() {
            return;
        }
        if let Some(params) = node.child_by_field_name("type_parameters") {
            self.extract_type_refs_from_subtree(params, from_row);
        }
    }

    pub(super) fn extract_variable_type_annotation(&mut self, node: Node<'t>, from_row: u32) {
        if !self.variant.is_ts() {
            return;
        }
        let type_annotation = (0..node.named_child_count())
            .filter_map(|i| node.named_child(i))
            .find(|c| c.kind() == "type_annotation");
        if let Some(ta) = type_annotation {
            self.extract_type_refs_from_subtree(ta, from_row);
        }
    }

    /// @param node: type subtree root; @param from_row: owning node row.
    fn extract_type_refs_from_subtree(&mut self, node: Node<'t>, from_row: u32) {
        let bound = self.type_names_bound_at(node);
        self.extract_type_refs_bound(node, from_row, &bound);
    }

    /// @param node: type subtree root; @param from_row: owning row; @param bound: local type names.
    fn extract_type_refs_bound(&mut self, node: Node<'t>, from_row: u32, bound: &HashSet<String>) {
        stack_guard!();
        match node.kind() {
            "type_identifier" => {
                let name = self.text(node).to_string();
                if !bound.contains(&name) {
                    self.push_type_ref(from_row, &name, node);
                }
            }
            "nested_type_identifier" => {
                if let Some(name_node) = node.child_by_field_name("name") {
                    let name = self.text(name_node).to_string();
                    self.push_type_ref(from_row, &name, name_node);
                }
            }
            "type_parameters" => {
                let mut inner = bound.clone();
                for i in 0..node.named_child_count() {
                    let Some(param) = node.named_child(i) else {
                        continue;
                    };
                    if param.kind() != "type_parameter" {
                        self.extract_type_refs_bound(param, from_row, &inner);
                        continue;
                    }
                    let declared = self.declared_type_name(param);
                    for j in 0..param.named_child_count() {
                        let Some(child) = param.named_child(j) else {
                            continue;
                        };
                        if child.kind() == "type_identifier"
                            && Some(child.id()) == param.child_by_field_name("name").map(|n| n.id())
                        {
                            continue;
                        }
                        self.extract_type_refs_bound(child, from_row, &inner);
                    }
                    if let Some(name) = declared {
                        inner.insert(name);
                    }
                }
            }
            "mapped_type_clause" => {
                if let Some(ty) = node.child_by_field_name("type") {
                    self.extract_type_refs_bound(ty, from_row, bound);
                }
                if let Some(alias) = node.child_by_field_name("alias") {
                    let mut inner = bound.clone();
                    if let Some(name) = self.declared_type_name(node) {
                        inner.insert(name);
                    }
                    self.extract_type_refs_bound(alias, from_row, &inner);
                }
            }
            "infer_type" => {
                for i in 0..node.named_child_count() {
                    let Some(child) = node.named_child(i) else {
                        continue;
                    };
                    if Some(child.id()) != self.declared_type_name_node(node).map(|n| n.id()) {
                        self.extract_type_refs_bound(child, from_row, bound);
                    }
                }
            }
            "index_signature" => {
                let clause = (0..node.named_child_count())
                    .filter_map(|i| node.named_child(i))
                    .find(|c| c.kind() == "mapped_type_clause");
                let mut inner = bound.clone();
                if let Some(name) = clause.and_then(|c| self.declared_type_name(c)) {
                    inner.insert(name);
                }
                for i in 0..node.named_child_count() {
                    let Some(child) = node.named_child(i) else {
                        continue;
                    };
                    if Some(child.id()) == clause.map(|c| c.id()) {
                        self.extract_type_refs_bound(child, from_row, bound);
                    } else {
                        self.extract_type_refs_bound(child, from_row, &inner);
                    }
                }
            }
            "conditional_type" => {
                let mut inferred = bound.clone();
                if let Some(right) = node.child_by_field_name("right") {
                    self.collect_infer_names(right, &mut inferred);
                }
                for i in 0..node.named_child_count() {
                    let Some(child) = node.named_child(i) else {
                        continue;
                    };
                    if Some(child.id()) == node.child_by_field_name("consequence").map(|n| n.id()) {
                        self.extract_type_refs_bound(child, from_row, &inferred);
                    } else {
                        self.extract_type_refs_bound(child, from_row, bound);
                    }
                }
            }
            _ => {
                if let Some(params) = node.child_by_field_name("type_parameters") {
                    self.extract_type_refs_bound(params, from_row, bound);
                    let mut inner = bound.clone();
                    inner.extend(self.type_parameter_names(params));
                    for i in 0..node.named_child_count() {
                        let Some(child) = node.named_child(i) else {
                            continue;
                        };
                        if child.id() != params.id() {
                            self.extract_type_refs_bound(child, from_row, &inner);
                        }
                    }
                } else {
                    for i in 0..node.named_child_count() {
                        if let Some(child) = node.named_child(i) {
                            self.extract_type_refs_bound(child, from_row, bound);
                        }
                    }
                }
            }
        }
    }

    /// @param from_row: owning row; @param name: referenced type; @param node: occurrence.
    fn push_type_ref(&mut self, from_row: u32, name: &str, node: Node<'t>) {
        if name.is_empty() || is_builtin_type(name) {
            return;
        }
        let key = (
            from_row,
            name.to_string(),
            self.line_of(node),
            self.col_of(node),
        );
        if self.type_refs_seen.insert(key) {
            self.push_ref(from_row, name, edge_kind_index("references").unwrap(), node);
        }
    }

    /// @param node: type_parameter, mapped_type_clause or infer_type declaring a name.
    fn declared_type_name(&self, node: Node<'t>) -> Option<String> {
        self.declared_type_name_node(node)
            .map(|n| self.text(n).to_string())
            .filter(|n| !n.is_empty())
    }

    /// @param node: declaration whose name node is read; infer has no name field.
    fn declared_type_name_node(&self, node: Node<'t>) -> Option<Node<'t>> {
        if node.kind() == "infer_type" {
            return (0..node.named_child_count())
                .filter_map(|i| node.named_child(i))
                .find(|c| c.kind() == "type_identifier");
        }
        node.child_by_field_name("name")
    }

    /// @param params: a type_parameters node whose declared names are collected.
    fn type_parameter_names(&self, params: Node<'t>) -> Vec<String> {
        (0..params.named_child_count())
            .filter_map(|i| params.named_child(i))
            .filter(|c| c.kind() == "type_parameter")
            .filter_map(|c| self.declared_type_name(c))
            .collect()
    }

    /// @param node: subtree searched for infer declarations; @param out: names found.
    fn collect_infer_names(&self, node: Node<'t>, out: &mut HashSet<String>) {
        stack_guard!();
        if node.kind() == "infer_type" {
            if let Some(name) = self.declared_type_name(node) {
                out.insert(name);
            }
        }
        for i in 0..node.named_child_count() {
            if let Some(child) = node.named_child(i) {
                self.collect_infer_names(child, out);
            }
        }
    }

    /// @param node: occurrence whose enclosing local type names are collected.
    fn type_names_bound_at(&self, node: Node<'t>) -> HashSet<String> {
        let mut bound = HashSet::new();
        let mut child = node;
        let mut current = node.parent();
        while let Some(ancestor) = current {
            if let Some(params) = ancestor.child_by_field_name("type_parameters") {
                if child.id() == params.id() {
                    let mut inner = node;
                    while inner.parent().map(|p| p.id()) != Some(params.id()) {
                        match inner.parent() {
                            Some(parent) => inner = parent,
                            None => break,
                        }
                    }
                    for i in 0..params.named_child_count() {
                        let Some(param) = params.named_child(i) else {
                            continue;
                        };
                        if param.id() == inner.id() {
                            break;
                        }
                        if let Some(name) = self.declared_type_name(param) {
                            bound.insert(name);
                        }
                    }
                } else {
                    bound.extend(self.type_parameter_names(params));
                }
            }
            if ancestor.kind() == "index_signature" {
                let clause = (0..ancestor.named_child_count())
                    .filter_map(|i| ancestor.named_child(i))
                    .find(|c| c.kind() == "mapped_type_clause");
                if let Some(clause) = clause.filter(|c| c.id() != child.id()) {
                    if let Some(name) = self.declared_type_name(clause) {
                        bound.insert(name);
                    }
                }
            }
            if ancestor.kind() == "conditional_type"
                && Some(child.id()) == ancestor.child_by_field_name("consequence").map(|n| n.id())
            {
                if let Some(right) = ancestor.child_by_field_name("right") {
                    self.collect_infer_names(right, &mut bound);
                }
            }
            child = ancestor;
            current = ancestor.parent();
        }
        bound
    }
}

/// A class expression's head, `class Widget extends Base`: its text up to the body, trailing spaces and line breaks dropped. Mirrors classExpressionHead (tree-sitter.ts).
/// @param src: the file's source; @param node: the class expression; @param body: its body.
fn class_expression_head(src: &str, node: Node<'_>, body: Node<'_>) -> String {
    src[node.start_byte()..body.start_byte()]
        .trim_end_matches([' ', '\t', '\r', '\n'])
        .to_string()
}

/// `.replace(/\s+/g, ' ')` for the tuple-contract signature.
fn collapse_ws(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut in_ws = false;
    for c in s.chars() {
        if c.is_whitespace() {
            if !in_ws {
                out.push(' ');
                in_ws = true;
            }
        } else {
            out.push(c);
            in_ws = false;
        }
    }
    out
}

/// TS/JS wrappers that keep a member call's receiver the same object
/// (mirrors TS_JS_TRANSPARENT_RECEIVER_TYPES in tree-sitter.ts).
fn is_transparent_receiver(kind: &str) -> bool {
    matches!(
        kind,
        "parenthesized_expression"
            | "non_null_expression"
            | "as_expression"
            | "satisfies_expression"
            | "type_assertion"
            | "await_expression"
    )
}

/// Strip transparent wrappers off a receiver (mirrors peelTsJsReceiver),
/// including the grammar's `(a && b)!` parse of `a && b!`.
fn peel_receiver(node: Node<'_>) -> Node<'_> {
    let mut cur = node;
    while is_transparent_receiver(cur.kind()) {
        let mut inner = if cur.kind() == "type_assertion" {
            cur.named_child(cur.named_child_count().saturating_sub(1))
        } else {
            cur.named_child(0)
        };
        if cur.kind() == "non_null_expression" {
            while let Some(b) = inner.filter(|n| n.kind() == "binary_expression") {
                inner = b.child_by_field_name("right");
            }
        }
        match inner {
            Some(i) => cur = i,
            None => break,
        }
    }
    cur
}

/// `this` / `super`, or a member chain rooted at either or at `window`, still
/// collapse to the bare method name; a subscript anywhere in the chain does
/// not (mirrors keepsBareTsJsReceiver).
fn keeps_bare_receiver(node: Node<'_>, src: &str) -> bool {
    let mut cur = node;
    while matches!(cur.kind(), "member_expression" | "subscript_expression") {
        if cur.kind() == "subscript_expression" {
            return false;
        }
        match cur.child_by_field_name("object") {
            Some(object) => cur = peel_receiver(object),
            None => return false,
        }
    }
    match cur.kind() {
        "this" | "super" => true,
        "identifier" => &src[cur.byte_range()] == "window",
        _ => false,
    }
}

/// Whether a statement is `export default` of a value. @param statement: the statement; @param value: the value.
fn is_default_export(statement: Node, value: Node) -> bool {
    statement.kind() == "export_statement" && ["value", "declaration"].iter().any(|field| statement.child_by_field_name(field).is_some_and(|v| v.id() == value.id())) && (0..statement.child_count()).any(|i| statement.child(i).is_some_and(|c| c.kind() == "default"))
}

/// The object types that make up a type, whose members are members of it: in `A & { a(): void }`, `{ kind: "a" } | { kind: "b" }`, `Readonly<{ a: 1 }>`. @param node: the type, or a clause of types.
fn object_types_in(node: Node) -> Vec<Node> {
    stack_guard!();
    match node.kind() {
        "object_type" => vec![node],
        "intersection_type" | "union_type" | "parenthesized_type" | "readonly_type" | "generic_type" | "type_arguments" | "extends_type_clause" => {
            (0..node.named_child_count()).filter_map(|i| node.named_child(i)).flat_map(object_types_in).collect()
        }
        _ => Vec::new(),
    }
}

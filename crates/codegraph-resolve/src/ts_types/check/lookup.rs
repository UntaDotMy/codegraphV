//! Names: what a name, an import or a member of a namespace or module stands for.

use super::{is_javascript, Checker, Look, Place, Scripts, GLOBAL_OBJECTS, LIB};
use crate::ts_types::names::{declaration_of, declares_in, is_string, name_text, At, Decl, Export, Exports, FileId, SourceFile, Space};
use crate::ts_types::LANGUAGES;
use crate::ts_types::ty::no_env;
use crate::workspace_packages::leaves_workspace_root;
use codegraph_extract::shape;
use codegraph_extract::tsast::{Field, Id, K, NIL};
use std::rc::Rc;
use std::sync::Arc;

impl Checker<'_> {
    /// The declarations a name leads to where it is written, through imports. @param at: the node that names it; @param name: the name; @param space: the side of the language.
    pub fn name(&self, at: At, name: &str, space: Space) -> Look {
        let Some(file) = self.file(at.file) else { return Look::Unknown };
        let bound = file.lookup(name, at.node, space);
        if !bound.is_empty() {
            return self.through(at.file, &file, bound, space, 0);
        }
        if at.file == LIB {
            return Look::Unknown;
        }
        if space == Space::Value && file.is_exports(at.node) {
            return Look::Found(vec![Place::Module(at.file)]);
        }
        if space != Space::Value && is_javascript(&file.path) {
            let held = file.lookup(name, at.node, Space::Value);
            if !held.is_empty() {
                return self.through(at.file, &file, held, space, 0);
            }
        }
        let Some(lib) = self.file(LIB) else { return Look::Unknown };
        let global = lib.lookup(name, 0, space);
        if !global.is_empty() {
            return Look::Found(global.into_iter().map(|node| Place::Name(At { file: LIB, node })).collect());
        }
        match self.global(at.file, name, space) {
            Look::Missing if self.ctx.get_nodes_by_name(name).is_empty() => Look::Outside,
            Look::Missing => Look::Unknown,
            found => found,
        }
    }

    /// The declarations of a global name read off the global object: `globalThis.Error`. @param object: the expression before the dot; @param name: the name.
    pub(super) fn on_global(&self, object: At, name: &str) -> Option<Vec<Place>> {
        let file = self.file(object.file)?;
        let text = file.ast.text(object.node);
        if !GLOBAL_OBJECTS.contains(&text) || !matches!(self.name(object, text, Space::Value), Look::Outside) {
            return None;
        }
        let of_lib: Vec<Place> = self.file(LIB)?.lookup(name, 0, Space::Value).into_iter().map(|node| Place::Name(At { file: LIB, node })).collect();
        if !of_lib.is_empty() {
            return Some(of_lib);
        }
        match self.global(object.file, name, Space::Value) {
            Look::Found(places) => Some(places),
            _ => None,
        }
    }

    /// The declarations that a name or `object.name` leads to. @param at: the expression.
    pub fn held_by(&self, at: At) -> Look {
        let Some(file) = self.file(at.file) else { return Look::Unknown };
        let ast = &file.ast;
        match ast.kind(at.node) {
            K::Identifier | K::ShorthandProperty => self.name(at, ast.text(at.node), Space::Value),
            K::Member | K::Subscript => {
                let Some(object) = ast.child(at.node, Field::Object) else { return Look::Unknown };
                let Some(name) = ast.child(at.node, Field::Property).or_else(|| ast.child(at.node, Field::Index).filter(|i| is_string(ast, *i))) else { return Look::Unknown };
                if let Some(places) = self.on_global(At { file: at.file, node: object }, name_text(ast, name)) {
                    return Look::Found(places);
                }
                let ty = self.force(&self.type_of(At { file: at.file, node: object }));
                self.member(&ty, name_text(ast, name))
            }
            K::Call => self.entity(at, Space::Value),
            _ => Look::Unknown,
        }
    }

    /// A name that a file sees without importing it: a script of the project or a `declare global` declares it.
    /// @param from: the file that reads it; @param name: the name; @param space: the side.
    fn global(&self, from: FileId, name: &str, space: Space) -> Look {
        let key = (Box::<str>::from(name), space);
        // @param id: a file.
        let is_script = |id: FileId| is_javascript(&self.path(id));
        let known = self.state.globals.borrow().get(&key).cloned();
        let files = known.unwrap_or_else(|| {
            let hash = shape::hash_of(name);
            // @param id: a file.
            let declare = |id: &FileId| self.file(*id).is_some_and(|file| shape::global_scopes(&file.ast).iter().any(|scope| !self.own(&file, name, *scope, space).is_empty()));
            let files: Rc<[FileId]> = self.scripts().iter().filter(|(_, names)| names.contains(&hash)).map(|(id, _)| *id).filter(declare).collect();
            self.state.globals.borrow_mut().insert(key, Rc::clone(&files));
            files
        });
        let workspaces = self.ctx.get_workspace_packages();
        // @param id: a file.
        let is_apart = |id: FileId| leaves_workspace_root(&self.path(from), &self.path(id), workspaces.as_deref());
        let files: Vec<FileId> = files.iter().copied().filter(|id| (is_script(from) || !is_script(*id)) && !is_apart(*id)).collect();
        match files[..] {
            [] => Look::Missing,
            [id] => {
                let Some(file) = self.file(id) else { return Look::Unknown };
                let bound = shape::global_scopes(&file.ast).iter().flat_map(|scope| self.own(&file, name, *scope, space)).collect();
                self.through(id, &file, bound, space, 0)
            }
            _ => Look::Unknown,
        }
    }

    /// The declarations a scope itself makes under a name. @param file: the file; @param name: the name; @param scope: the scope's node; @param space: the side.
    fn own(&self, file: &SourceFile, name: &str, scope: Id, space: Space) -> Vec<Id> {
        file.declared_in(name, scope).into_iter().filter(|id| declares_in(declaration_of(&file.ast, *id), space)).collect()
    }

    /// The files whose names are seen without an import, with the hashes of what each declares.
    fn scripts(&self) -> Rc<Scripts> {
        if let Some(known) = &*self.state.scripts.borrow() {
            return Rc::clone(known);
        }
        let shapes = self.ctx.store().get_file_shapes(&LANGUAGES).unwrap_or_default();
        let scripts = shapes.into_iter().filter(|(_, rows)| shape::is_global(rows)).map(|(path, rows)| (self.file_id(&path), shape::names_of(&rows)));
        let scripts: Rc<Scripts> = Rc::new(scripts.collect());
        *self.state.scripts.borrow_mut() = Some(Rc::clone(&scripts));
        scripts
    }

    /// Follow the imports among some declarations. @param file: their file; @param data: its tree; @param bound: their identifiers; @param space: the side; @param hops: how many modules were passed.
    pub(super) fn through(&self, file: FileId, data: &Arc<SourceFile>, bound: Vec<Id>, space: Space, hops: usize) -> Look {
        let mut out = Vec::new();
        for ident in bound {
            match declaration_of(&data.ast, ident) {
                Decl::Import(node) => match self.imported(file, data, node, space, hops) {
                    Look::Found(places) => out.extend(places),
                    other if out.is_empty() => return other,
                    _ => {}
                },
                _ => match self.required(file, data, ident, space, hops) {
                    Look::Found(places) => out.extend(places),
                    Look::Outside if out.is_empty() => return Look::Outside,
                    _ => out.push(Place::Name(At { file, node: ident })),
                },
            }
        }
        if out.is_empty() {
            Look::Missing
        } else {
            Look::Found(out)
        }
    }

    /// What a variable is when it is `require`d. @param file: the file; @param data: its tree; @param ident: the variable; @param space: the side; @param hops: how many modules were passed.
    fn required(&self, file: FileId, data: &SourceFile, ident: Id, space: Space, hops: usize) -> Look {
        let Some((source, names)) = data.required(ident) else { return Look::Missing };
        let module = match self.module(file, source) {
            Some(Some(module)) => module,
            Some(None) => return Look::Outside,
            None => return Look::Unknown,
        };
        let Some((first, rest)) = names.split_first() else { return self.whole(module, space, hops + 1) };
        rest.iter().fold(self.exported(module, first, space, hops + 1), |look, name| match look {
            Look::Found(places) => self.member(&self.force(&self.type_of_places(&places)), name),
            other => other,
        })
    }

    /// What an import brings in. @param file: the file; @param data: its tree; @param node: the specifier or clause; @param space: the side; @param hops: how many modules were passed.
    fn imported(&self, file: FileId, data: &Arc<SourceFile>, node: Id, space: Space, hops: usize) -> Look {
        let ast = &data.ast;
        if ast.kind(node) == K::ImportAlias {
            let Some(target) = ast.children(node).nth(1) else { return Look::Unknown };
            return self.entity(At { file, node: target }, space);
        }
        let statement = std::iter::once(node).chain(ast.ancestors(node)).find(|a| ast.kind(*a) == K::ImportStatement).unwrap_or(NIL);
        let source = ast.child(statement, Field::Source).or_else(|| ast.child(node, Field::Source)).or_else(|| ast.child_of(node, K::Str));
        let Some(source) = source else { return Look::Unknown };
        let module = match self.module(file, name_text(ast, source)) {
            Some(Some(module)) => module,
            Some(None) => return Look::Outside,
            None => return Look::Unknown,
        };
        match ast.kind(node) {
            K::ImportSpecifier => {
                let Some(name) = ast.child(node, Field::Name) else { return Look::Unknown };
                self.exported(module, name_text(ast, name), space, hops + 1)
            }
            K::ImportClause => self.exported(module, "default", space, hops + 1),
            _ => self.whole(module, space, hops + 1),
        }
    }

    /// What `require` or `import * as` gives: the value a module is, the names beside it, or both. @param module: the file; @param space: the side; @param hops: how many modules were passed.
    pub(super) fn whole(&self, module: FileId, space: Space, hops: usize) -> Look {
        match self.exported(module, "export=", space, hops) {
            Look::Found(places) if self.file(module).is_some_and(|f| f.is_value_with_names()) => {
                Look::Found(std::iter::once(Place::Module(module)).chain(places).collect())
            }
            Look::Found(places) => Look::Found(places),
            _ => Look::Found(vec![Place::Module(module)]),
        }
    }

    /// What a module gives out under a name. @param module: the file; @param name: the name; @param space: the side; @param hops: how many modules were passed.
    pub fn exported(&self, module: FileId, name: &str, space: Space, hops: usize) -> Look {
        if hops > 24 || !self.spend() {
            return Look::Unknown;
        }
        let Some(file) = self.file(module) else { return Look::Unknown };
        let look = self.given_out(module, &file, &file.exports, name, space, hops);
        if !matches!(look, Look::Missing) {
            return look;
        }
        if name != "export=" && name != "default" {
            let mut unsure = false;
            let mut given: Option<Vec<Place>> = None;
            for star in &file.exports.stars {
                match self.module(module, star) {
                    Some(Some(next)) => match self.exported(next, name, space, hops + 1) {
                        Look::Found(places) if given.as_ref().is_some_and(|g| *g != places) => return Look::Unknown,
                        Look::Found(places) => given = Some(places),
                        Look::Missing => {}
                        _ => unsure = true,
                    },
                    Some(None) => return Look::Outside,
                    None => unsure = true,
                }
            }
            if let Some(places) = given {
                return Look::Found(places);
            }
            if unsure {
                return Look::Unknown;
            }
        }
        if name != "export=" {
            if let Some(exports) = file.exports.named.get("export=") {
                if name == "default" {
                    return self.exported(module, "export=", space, hops + 1);
                }
                if let Some(Export::Expr(value)) = exports.first() {
                    return self.member(&self.type_of(At { file: module, node: *value }), name);
                }
            }
        }
        Look::Missing
    }

    /// One scope's own exports under a name. @param file: the file; @param data: its tree; @param exports: the scope's exports; @param name: the name; @param space: the side; @param hops: how many modules were passed.
    fn given_out(&self, file: FileId, data: &Arc<SourceFile>, exports: &Exports, name: &str, space: Space, hops: usize) -> Look {
        let Some(given) = exports.named.get(name) else { return Look::Missing };
        let mut out = Vec::new();
        for export in given {
            let look = match export {
                Export::Local(local) => {
                    let bound = data.lookup(local, 0, space);
                    if bound.is_empty() { Look::Missing } else { self.through(file, data, bound, space, hops + 1) }
                }
                Export::Decl(ident) => {
                    let same: Vec<Id> = data.merged_with(*ident).into_iter().filter(|id| declares_in(declaration_of(&data.ast, *id), space)).collect();
                    self.through(file, data, same, space, hops + 1)
                }
                Export::Expr(value) => Look::Found(self.expr_place(At { file, node: *value }, space)),
                Export::From(module, there) => match self.module(file, module) {
                    Some(Some(next)) => self.exported(next, there, space, hops + 1),
                    Some(None) => Look::Outside,
                    None => Look::Unknown,
                },
                Export::All(module) => match self.module(file, module) {
                    Some(Some(next)) => Look::Found(vec![Place::Module(next)]),
                    Some(None) => Look::Outside,
                    None => Look::Unknown,
                },
            };
            match look {
                Look::Found(places) => out.extend(places.into_iter().filter(|p| !out.contains(p)).collect::<Vec<_>>()),
                Look::Missing => {}
                other if out.is_empty() => return other,
                _ => {}
            }
        }
        if out.is_empty() {
            Look::Missing
        } else {
            Look::Found(out)
        }
    }

    /// The declaration behind an exported expression: `export default name` is what `name` is. @param at: the expression; @param space: the side.
    fn expr_place(&self, at: At, space: Space) -> Vec<Place> {
        if let Some(file) = self.file(at.file) {
            if file.ast.kind(at.node) == K::Identifier {
                if let Look::Found(places) = self.name(at, file.ast.text(at.node), space) {
                    return places;
                }
            }
        }
        vec![Place::Expr(at)]
    }

    /// What a dotted name leads to: `A`, `A.B`, `import('x').C`. @param at: the node; @param space: the side of the last name.
    pub(super) fn entity(&self, at: At, space: Space) -> Look {
        let Some(file) = self.file(at.file) else { return Look::Unknown };
        let ast = &file.ast;
        match ast.kind(at.node) {
            K::Identifier | K::TypeIdentifier => self.name(at, ast.text(at.node), space),
            K::NestedType | K::NestedIdentifier | K::Member => {
                let mut parts = ast.children(at.node);
                let (Some(left), Some(right)) = (parts.next(), parts.next()) else { return Look::Unknown };
                let name = ast.text(right);
                let before = if space == Space::Value { Space::Value } else { Space::Holder };
                match self.entity(At { file: at.file, node: left }, before) {
                    Look::Found(places) => self.inside(&places, name, space),
                    Look::Missing => Look::Unknown,
                    other => other,
                }
            }
            K::Call => {
                let source = ast.child(at.node, Field::Arguments).and_then(|a| ast.children(a).next()).filter(|s| is_string(ast, *s));
                match source.map(|s| self.module(at.file, name_text(ast, s))) {
                    Some(Some(Some(module))) => self.whole(module, space, 0),
                    Some(Some(None)) => Look::Outside,
                    _ => Look::Unknown,
                }
            }
            _ => Look::Unknown,
        }
    }

    /// A name inside a namespace, a module or an enum. @param places: what holds it; @param name: the name; @param space: the side.
    fn inside(&self, places: &[Place], name: &str, space: Space) -> Look {
        if places.is_empty() {
            return Look::Missing;
        }
        let mut look = Look::Missing;
        for place in places {
            look = match place {
                Place::Module(module) => self.exported(*module, name, space, 0),
                Place::Name(at) => {
                    let Some(file) = self.file(at.file) else { continue };
                    match declaration_of(&file.ast, at.node) {
                        Decl::Namespace(node) => self.in_namespace(At { file: at.file, node }, name, space),
                        Decl::Enum(node) => match self.enum_member(At { file: at.file, node }, name) {
                            Some(member) => Look::Found(vec![Place::Member(member, no_env())]),
                            None => Look::Missing,
                        },
                        _ => Look::Missing,
                    }
                }
                _ => Look::Unknown,
            };
            if !matches!(look, Look::Missing) {
                return look;
            }
        }
        let (Place::Name(At { file, .. }) | Place::Member(At { file, .. }, _) | Place::Expr(At { file, .. }) | Place::Module(file)) = &places[0];
        if matches!(look, Look::Missing) && (space == Space::Value || is_javascript(&self.path(*file))) {
            return self.member(&self.force(&self.type_of_places(places)), name);
        }
        look
    }

    /// A name a namespace gives out. @param space_at: the namespace; @param name: the name; @param space: the side.
    pub(super) fn in_namespace(&self, space_at: At, name: &str, space: Space) -> Look {
        let Some(file) = self.file(space_at.file) else { return Look::Unknown };
        let Some(body) = file.ast.child(space_at.node, Field::Body) else { return Look::Missing };
        let exports = SourceFile::exports_of(&file.ast, body);
        let bound = file.declared_in(name, body);
        if exports.named.contains_key(name) {
            let same: Vec<Id> = bound.into_iter().filter(|id| declares_in(declaration_of(&file.ast, *id), space)).collect();
            if !same.is_empty() {
                return self.through(space_at.file, &file, same, space, 0);
            }
            return self.given_out(space_at.file, &file, &exports, name, space, 0);
        }
        Look::Missing
    }

    /// A member of an enum. @param decl: the enum; @param name: the member.
    pub(super) fn enum_member(&self, decl: At, name: &str) -> Option<At> {
        let file = self.file(decl.file)?;
        let ast = &file.ast;
        let body = ast.child(decl.node, Field::Body).or_else(|| ast.child_of(decl.node, K::EnumBody))?;
        let member = ast.children(body).find(|m| {
            let named = if ast.kind(*m) == K::EnumAssignment { ast.child(*m, Field::Name).unwrap_or(*m) } else { *m };
            name_text(ast, named) == name
        })?;
        Some(At { file: decl.file, node: member })
    }
}

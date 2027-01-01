//! OXC AST-based ESM-to-CommonJS transformer and i18n extractor for WeChat
//! Mini Program TSX bundles produced by `nsh build --release --split`.
//!
//! Responsibilities:
//! - Convert ES module `import` / `export` syntax into static CommonJS
//!   `require(...)` calls without `eval`.
//! - Destructure immutable built-in NSH facade imports at the top of the module
//!   so minified single-character aliases (`element as s`, `signal as I`, `t as B`)
//!   incur zero body-size bloat and zero per-call proxy overhead; retain live
//!   `__nsh_mK.name` references and `Object.defineProperty` getters for relative
//!   chunks and local aliased modules (preserving circular live bindings).
//! - Use collision-safe internal helpers (`__nsh_m0`, `__nsh_d`, `__nsh_e`,
//!   `__nsh_default`) so minified Rolldown identifiers never collide.
//! - Resolve every reference using OXC `SemanticBuilder` (`SymbolId`), so
//!   shadowed local variables and object property keys are never corrupted and
//!   shorthand properties (`{ x }`) expand cleanly to `{ x: __nsh_m0.x }`.
//! - Locate the `i18n(...)` call emitted for `"nsh:rt"` by `SymbolId`, unescape
//!   its JSON payload into compact UTF-8, extract it to `pkg-i18n/data.js`, and
//!   replace the call with `(globalThis.__nsh_mp_i18n_ready&&...)`.
//! - Rewrite `__nsh_import(...)` (both `TemplateLiteral` and `StringLiteral`
//!   arguments) to `globalThis.__nsh_mp_import(...)`.
//! - Partition split chunks into main-package static chunks (`nsh/chunks/`) and
//!   subpackage dynamic chunks (`pkg-chunks/`) to satisfy WeChat's subpackage
//!   `require` rules.

use std::{
    collections::{BTreeMap, BTreeSet, HashMap, VecDeque},
    fs,
    path::{Path, PathBuf},
};

use anyhow::{Context as _, bail};
use oxc::{
    allocator::Allocator,
    ast::ast::{
        Argument, ArrayExpressionElement, BindingPattern, CallExpression, ChainElement,
        ChainExpression, Declaration, ExportDefaultDeclarationKind, Expression,
        IdentifierReference, ImportDeclarationSpecifier, ImportMeta, ModuleExportName,
        ObjectProperty, Statement, TaggedTemplateExpression,
    },
    ast_visit::{Visit, walk},
    parser::Parser,
    semantic::{Scoping, SemanticBuilder, SymbolId},
    span::{GetSpan, SourceType},
};

/// Built-in NSH module specifiers mapped to their static CommonJS facade paths
/// inside the generated Mini Program package.
///
/// Third-party / optional Rust nshms such as `acme-icons` are intentionally NOT
/// listed here; apps alias them via `nsh.json` `resolve.alias`.
pub(crate) const BUILTIN_FACADES: &[(&str, &str)] = &[
    ("nsh:rt", "nsh/facades/nsh-rt.js"),
    ("nsh", "nsh/facades/nsh.js"),
    ("nsh/base", "nsh/facades/nsh-base.js"),
    ("nsh/base/plot", "nsh/facades/nsh-base-plot.js"),
    ("nsh/i18n", "nsh/facades/nsh-i18n.js"),
    ("nsh/device", "nsh/facades/nsh-device.js"),
    ("nsh/accessibility", "nsh/facades/nsh-accessibility.js"),
    ("nsh/host", "nsh/facades/nsh-host.js"),
    ("nsh/native", "nsh/facades/nsh-native.js"),
    ("nsh/keymap", "nsh/facades/nsh-keymap.js"),
    ("nsh/animated", "nsh/facades/nsh-animated.js"),
    ("nsh/gesture", "nsh/facades/nsh-gesture.js"),
    ("nsh/mobile", "nsh/facades/nsh-mobile.js"),
    ("nsh/desktop", "nsh/facades/nsh-desktop.js"),
    ("nsh/updater", "nsh/facades/nsh-updater.js"),
];

/// Transformed output of one ES module.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TransformedModule {
    /// CommonJS source text.
    pub(crate) code: String,
    /// Unescaped UTF-8 JSON object string extracted from `nsh:rt`'s `i18n(...)`,
    /// when present in this module.
    pub(crate) extracted_i18n: Option<String>,
    /// Dynamic chunk ids referenced by `__nsh_import(...)` in this module.
    pub(crate) dynamic_chunks: Vec<String>,
}

/// Complete transformed TSX bundle partitioned for Mini Program packaging.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TransformedBundle {
    /// Main entry written to `pkg-app/bundle.js` (subpackage).
    pub(crate) entry: String,
    /// Static chunks reachable from `bundle.js` via static `import`/`export from`,
    /// written to `nsh/chunks/<id>` (main package, shared with `pkg-chunks/`).
    pub(crate) main_chunks: BTreeMap<String, String>,
    /// Dynamic-only chunks loaded via `__nsh_mp_import`, written to
    /// `pkg-chunks/<id>` (subpackage).
    pub(crate) subpkg_chunks: BTreeMap<String, String>,
    /// Locally compiled `resolve.alias` fallback modules written to
    /// `nsh/aliases/<file>.js` (main package).
    pub(crate) alias_modules: BTreeMap<String, String>,
    /// Unescaped UTF-8 JSON payload written to `pkg-i18n/data.js`, if found.
    pub(crate) i18n_json: Option<String>,
}

#[derive(Debug, Clone)]
enum ImportBinding {
    Named { var: String, imported: String },
    Default { var: String },
    Namespace { var: String },
}

impl ImportBinding {
    fn expr(&self) -> String {
        match self {
            ImportBinding::Named { var, imported } => member_access(var, imported),
            ImportBinding::Default { var } => format!("__nsh_d({var})"),
            ImportBinding::Namespace { var } => var.clone(),
        }
    }

    fn call_callee(&self) -> String {
        match self {
            ImportBinding::Named { var, imported } => {
                format!("(0,{})", member_access(var, imported))
            }
            ImportBinding::Default { var } => format!("__nsh_d({var})"),
            ImportBinding::Namespace { var } => var.clone(),
        }
    }
}

/// Computes a POSIX relative CommonJS `require` path from `from_file` to `to_file`
/// (both package-root-relative, e.g. `"nsh/app-bundle.js"` -> `"nsh/facades/nsh.js"`).
pub(crate) fn relative_require(from_file: &str, to_file: &str) -> String {
    let from_dir: Vec<&str> = match from_file.rsplit_once('/') {
        Some((dir, _)) => dir.split('/').filter(|s| !s.is_empty()).collect(),
        None => Vec::new(),
    };
    let to_parts: Vec<&str> = to_file.split('/').filter(|s| !s.is_empty()).collect();
    let mut common = 0;
    while common < from_dir.len()
        && common < to_parts.len().saturating_sub(1)
        && from_dir[common] == to_parts[common]
    {
        common += 1;
    }
    let ups = from_dir.len() - common;
    let mut out = String::new();
    if ups == 0 {
        out.push_str("./");
    } else {
        for _ in 0..ups {
            out.push_str("../");
        }
    }
    out.push_str(&to_parts[common..].join("/"));
    out
}

/// Sanitizes an aliased bare specifier (e.g. `"acme-icons"` or `"@scope/pkg"`)
/// into a safe filename inside `nsh/aliases/`.
pub(crate) fn sanitize_alias_filename(spec: &str) -> String {
    let mut out = String::with_capacity(spec.len() + 3);
    for ch in spec.chars() {
        if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' {
            out.push(ch);
        } else {
            out.push('_');
        }
    }
    if out.is_empty() {
        out.push_str("alias");
    }
    out.push_str(".js");
    out
}

fn is_valid_js_ident(s: &str) -> bool {
    let mut chars = s.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    if !(first == '_' || first == '$' || first.is_ascii_alphabetic()) {
        return false;
    }
    chars.all(|c| c == '_' || c == '$' || c.is_ascii_alphanumeric())
}

fn js_string(s: &str) -> String {
    serde_json::to_string(s).unwrap_or_else(|_| "\"\"".to_owned())
}

fn member_access(obj: &str, prop: &str) -> String {
    if is_valid_js_ident(prop) {
        format!("{obj}.{prop}")
    } else {
        format!("{obj}[{}]", js_string(prop))
    }
}

fn destructure_entry(imported: &str, local: &str) -> String {
    if imported == local && is_valid_js_ident(imported) {
        local.to_owned()
    } else if is_valid_js_ident(imported) {
        format!("{imported}:{local}")
    } else {
        format!("{}:{local}", js_string(imported))
    }
}

fn module_export_name(name: &ModuleExportName<'_>) -> String {
    match name {
        ModuleExportName::IdentifierName(n) => n.name.to_string(),
        ModuleExportName::IdentifierReference(n) => n.name.to_string(),
        ModuleExportName::StringLiteral(s) => s.value.to_string(),
    }
}

fn collect_binding_names(pattern: &BindingPattern<'_>, out: &mut Vec<String>) {
    match pattern {
        BindingPattern::BindingIdentifier(id) => out.push(id.name.to_string()),
        BindingPattern::ObjectPattern(obj) => {
            for prop in &obj.properties {
                collect_binding_names(&prop.value, out);
            }
            if let Some(rest) = &obj.rest {
                collect_binding_names(&rest.argument, out);
            }
        }
        BindingPattern::ArrayPattern(arr) => {
            for elem in arr.elements.iter().flatten() {
                collect_binding_names(elem, out);
            }
            if let Some(rest) = &arr.rest {
                collect_binding_names(&rest.argument, out);
            }
        }
        BindingPattern::AssignmentPattern(assign) => {
            collect_binding_names(&assign.left, out);
        }
    }
}

fn static_string_expr(expr: &Expression<'_>) -> Option<String> {
    match expr.get_inner_expression() {
        Expression::StringLiteral(s) => Some(s.value.to_string()),
        Expression::TemplateLiteral(t) => t.single_quasi().map(|q| q.to_string()),
        _ => None,
    }
}

fn static_string_arg(arg: &Argument<'_>) -> Option<String> {
    static_string_expr(arg.as_expression()?)
}

pub(crate) fn builtin_facade_path(spec: &str) -> Option<&'static str> {
    BUILTIN_FACADES
        .iter()
        .find(|(name, _)| *name == spec)
        .map(|(_, path)| *path)
}

/// Lists all static module specifiers imported or re-exported by `code`.
pub(crate) fn static_imports(name: &str, code: &str) -> anyhow::Result<Vec<String>> {
    let allocator = Allocator::default();
    let parsed = Parser::new(&allocator, code, SourceType::mjs()).parse();
    if let Some(err) = parsed.diagnostics.first() {
        bail!("{name}: failed to parse ES module: {err}");
    }
    let mut specs = Vec::new();
    for stmt in &parsed.program.body {
        let source = match stmt {
            Statement::ImportDeclaration(d) => Some(&d.source),
            Statement::ExportFromDeclaration(d) => Some(&d.source),
            Statement::ExportAllDeclaration(d) => Some(&d.source),
            _ => None,
        };
        if let Some(s) = source {
            specs.push(s.value.to_string());
        }
    }
    Ok(specs)
}

/// Transforms a single ES module `code` into CommonJS using `resolve` to map
/// each module specifier to its CommonJS `require(...)` target path.
#[cfg(test)]
pub(crate) fn transform_module(
    name: &str,
    code: &str,
    resolve: impl FnMut(&str) -> anyhow::Result<String>,
) -> anyhow::Result<TransformedModule> {
    transform_module_with(name, code, resolve, false, false)
}

/// Transforms a locally compiled `resolve.alias` library module, stripping the
/// synthetic `nsh:rt` `setup(...)` / `target(...)` bootstrap calls emitted by
/// standalone `nsh build` so alias modules never overwrite the host app's metadata.
pub(crate) fn transform_alias_module(
    name: &str,
    code: &str,
    resolve: impl FnMut(&str) -> anyhow::Result<String>,
) -> anyhow::Result<TransformedModule> {
    transform_module_with(name, code, resolve, true, false)
}

fn transform_module_with(
    name: &str,
    code: &str,
    mut resolve: impl FnMut(&str) -> anyhow::Result<String>,
    strip_bootstrap: bool,
    publish_entry: bool,
) -> anyhow::Result<TransformedModule> {
    let allocator = Allocator::default();
    let parsed = Parser::new(&allocator, code, SourceType::mjs()).parse();
    if let Some(err) = parsed.diagnostics.first() {
        bail!("{name}: failed to parse ES module: {err}");
    }
    let program = &parsed.program;
    let scoping = SemanticBuilder::new()
        .build(program)
        .semantic
        .into_scoping();

    let mut edits: Vec<(usize, usize, String)> = Vec::new();
    let mut requires: Vec<String> = Vec::new();
    let mut local_getters: Vec<(String, String)> = Vec::new();
    let mut reexport_stmts: Vec<String> = Vec::new();
    let mut imported_symbols: HashMap<SymbolId, ImportBinding> = HashMap::new();
    let mut imported_by_name: HashMap<String, ImportBinding> = HashMap::new();
    let mut i18n_named_symbols: BTreeSet<SymbolId> = BTreeSet::new();
    let mut bootstrap_named_symbols: BTreeSet<SymbolId> = BTreeSet::new();
    let mut nsh_rt_namespace_symbols: HashMap<SymbolId, String> = HashMap::new();
    let mut nsh_rt_var: Option<String> = None;
    let mut need_default_helper = false;
    let mut need_export_star_helper = false;
    let mut need_default_var = false;
    let mut has_exports = false;
    let mut mod_counter = 0usize;

    let mut mod_vars: HashMap<String, String> = HashMap::new();
    let mut ensure_require = |spec: &str,
                              resolved: &str,
                              requires: &mut Vec<String>,
                              mod_vars: &mut HashMap<String, String>|
     -> String {
        if let Some(existing) = mod_vars.get(spec) {
            return existing.clone();
        }
        let var = format!("__nsh_m{mod_counter}");
        mod_counter += 1;
        requires.push(format!(
            "const {var}=__nsh_r(require({}));",
            js_string(resolved)
        ));
        mod_vars.insert(spec.to_owned(), var.clone());
        var
    };

    // Pass 1: process top-level import & export declarations.
    for stmt in &program.body {
        match stmt {
            Statement::ImportDeclaration(decl) => {
                let spec = decl.source.value.as_str();
                let resolved = resolve(spec)?;
                let has_bindings = decl
                    .specifiers
                    .as_ref()
                    .is_some_and(|specs| !specs.is_empty());
                if !has_bindings {
                    if !mod_vars.contains_key(spec) {
                        requires.push(format!("__nsh_r(require({}));", js_string(&resolved)));
                    }
                } else {
                    let var = ensure_require(spec, &resolved, &mut requires, &mut mod_vars);
                    if spec == "nsh:rt" && nsh_rt_var.is_none() {
                        nsh_rt_var = Some(var.clone());
                    }
                    // Built-in NSH facades are initialized once before app code
                    // executes and never participate in circular chunk cycles:
                    // destructuring them at top level keeps minified single-char
                    // identifiers intact (zero size bloat, zero proxy overhead).
                    let destructure_static = builtin_facade_path(spec).is_some();
                    let mut named_entries: Vec<String> = Vec::new();
                    if let Some(specifiers) = &decl.specifiers {
                        for item in specifiers {
                            match item {
                                ImportDeclarationSpecifier::ImportSpecifier(s) => {
                                    let imported = module_export_name(&s.imported);
                                    let local = s.local.name.as_str();
                                    let sym = s.local.symbol_id();
                                    if spec == "nsh:rt" {
                                        if imported == "i18n" {
                                            i18n_named_symbols.insert(sym);
                                        } else if matches!(imported.as_str(), "setup" | "target") {
                                            bootstrap_named_symbols.insert(sym);
                                        }
                                    }
                                    if destructure_static {
                                        named_entries.push(destructure_entry(&imported, local));
                                    } else {
                                        let binding = ImportBinding::Named {
                                            var: var.clone(),
                                            imported,
                                        };
                                        imported_symbols.insert(sym, binding.clone());
                                        imported_by_name.insert(local.to_owned(), binding);
                                    }
                                }
                                ImportDeclarationSpecifier::ImportDefaultSpecifier(s) => {
                                    need_default_helper = true;
                                    let local = s.local.name.as_str();
                                    let sym = s.local.symbol_id();
                                    if destructure_static {
                                        requires.push(format!("const {local}=__nsh_d({var});"));
                                    } else {
                                        let binding = ImportBinding::Default { var: var.clone() };
                                        imported_symbols.insert(sym, binding.clone());
                                        imported_by_name.insert(local.to_owned(), binding);
                                    }
                                }
                                ImportDeclarationSpecifier::ImportNamespaceSpecifier(s) => {
                                    let local = s.local.name.as_str();
                                    let sym = s.local.symbol_id();
                                    if spec == "nsh:rt" {
                                        nsh_rt_namespace_symbols.insert(sym, var.clone());
                                    }
                                    if destructure_static {
                                        requires.push(format!("const {local}={var};"));
                                    } else {
                                        let binding = ImportBinding::Namespace { var: var.clone() };
                                        imported_symbols.insert(sym, binding.clone());
                                        imported_by_name.insert(local.to_owned(), binding);
                                    }
                                }
                            }
                        }
                    }
                    if !named_entries.is_empty() {
                        requires.push(format!("const{{{}}}={var};", named_entries.join(",")));
                    }
                }
                edits.push((
                    decl.span.start as usize,
                    decl.span.end as usize,
                    String::new(),
                ));
            }
            Statement::ExportDeclaration(decl) => {
                has_exports = true;
                let mut names = Vec::new();
                match &decl.declaration {
                    Declaration::VariableDeclaration(v) => {
                        for d in &v.declarations {
                            collect_binding_names(&d.id, &mut names);
                        }
                    }
                    Declaration::FunctionDeclaration(f) => {
                        if let Some(id) = &f.id {
                            names.push(id.name.to_string());
                        }
                    }
                    Declaration::ClassDeclaration(c) => {
                        if let Some(id) = &c.id {
                            names.push(id.name.to_string());
                        }
                    }
                    _ => {}
                }
                for n in names {
                    local_getters.push((n.clone(), n));
                }
                edits.push((
                    decl.span.start as usize,
                    decl.declaration.span().start as usize,
                    String::new(),
                ));
            }
            Statement::ExportNamedDeclaration(decl) => {
                has_exports = true;
                for spec in &decl.specifiers {
                    let exported = module_export_name(&spec.exported);
                    let (target_expr, is_reexport) = match &spec.local {
                        ModuleExportName::IdentifierReference(id) => {
                            if let Some(sym) = id
                                .reference_id
                                .get()
                                .and_then(|r| scoping.get_reference(r).symbol_id())
                                && let Some(binding) = imported_symbols.get(&sym)
                            {
                                (binding.expr(), true)
                            } else if let Some(binding) = imported_by_name.get(id.name.as_str()) {
                                (binding.expr(), true)
                            } else {
                                (id.name.to_string(), false)
                            }
                        }
                        other => {
                            let local = module_export_name(other);
                            if let Some(binding) = imported_by_name.get(&local) {
                                (binding.expr(), true)
                            } else {
                                (local, false)
                            }
                        }
                    };
                    if is_reexport {
                        reexport_stmts.push(format!(
                            "Object.defineProperty(exports,{},{{enumerable:true,get:()=>{target_expr}}});",
                            js_string(&exported)
                        ));
                    } else {
                        local_getters.push((exported, target_expr));
                    }
                }
                edits.push((
                    decl.span.start as usize,
                    decl.span.end as usize,
                    String::new(),
                ));
            }
            Statement::ExportFromDeclaration(decl) => {
                has_exports = true;
                let spec = decl.source.value.as_str();
                let resolved = resolve(spec)?;
                let var = ensure_require(spec, &resolved, &mut requires, &mut mod_vars);
                for item in &decl.specifiers {
                    let local = module_export_name(&item.local);
                    let exported = module_export_name(&item.exported);
                    let expr = if local == "default" {
                        need_default_helper = true;
                        format!("__nsh_d({var})")
                    } else {
                        member_access(&var, &local)
                    };
                    reexport_stmts.push(format!(
                        "Object.defineProperty(exports,{},{{enumerable:true,get:()=>{expr}}});",
                        js_string(&exported)
                    ));
                }
                edits.push((
                    decl.span.start as usize,
                    decl.span.end as usize,
                    String::new(),
                ));
            }
            Statement::ExportAllDeclaration(decl) => {
                has_exports = true;
                let spec = decl.source.value.as_str();
                let resolved = resolve(spec)?;
                let var = ensure_require(spec, &resolved, &mut requires, &mut mod_vars);
                if let Some(exported) = &decl.exported {
                    let name = module_export_name(exported);
                    reexport_stmts.push(format!(
                        "Object.defineProperty(exports,{},{{enumerable:true,get:()=>{var}}});",
                        js_string(&name)
                    ));
                } else {
                    need_export_star_helper = true;
                    reexport_stmts.push(format!("__nsh_e(exports,{var});"));
                }
                edits.push((
                    decl.span.start as usize,
                    decl.span.end as usize,
                    String::new(),
                ));
            }
            Statement::ExportDefaultDeclaration(decl) => {
                has_exports = true;
                match &decl.declaration {
                    ExportDefaultDeclarationKind::FunctionDeclaration(f) if f.id.is_some() => {
                        let id = f.id.as_ref().unwrap();
                        local_getters.push(("default".to_owned(), id.name.to_string()));
                        edits.push((
                            decl.span.start as usize,
                            f.span.start as usize,
                            String::new(),
                        ));
                    }
                    ExportDefaultDeclarationKind::ClassDeclaration(c) if c.id.is_some() => {
                        let id = c.id.as_ref().unwrap();
                        local_getters.push(("default".to_owned(), id.name.to_string()));
                        edits.push((
                            decl.span.start as usize,
                            c.span.start as usize,
                            String::new(),
                        ));
                    }
                    other => {
                        need_default_var = true;
                        local_getters.push(("default".to_owned(), "__nsh_default".to_owned()));
                        edits.push((
                            decl.span.start as usize,
                            other.span().start as usize,
                            "__nsh_default=".to_owned(),
                        ));
                        let end = decl.span.end as usize;
                        if !code[..end].ends_with(';') {
                            edits.push((end, end, ";".to_owned()));
                        }
                    }
                }
            }
            _ => {}
        }
    }

    // Pass 2: walk non-removed statements to rewrite live chunk references,
    // `i18n(...)`, `__nsh_import(...)`, and `import.meta`.
    let mut visitor = BodyRewriter {
        code,
        scoping: &scoping,
        imported_symbols: &imported_symbols,
        i18n_named_symbols: &i18n_named_symbols,
        bootstrap_named_symbols: &bootstrap_named_symbols,
        nsh_rt_namespace_symbols: &nsh_rt_namespace_symbols,
        nsh_rt_var: nsh_rt_var.as_deref(),
        strip_bootstrap,
        edits: &mut edits,
        extracted_i18n: None,
        dynamic_chunks: Vec::new(),
    };
    for stmt in &program.body {
        match stmt {
            Statement::ImportDeclaration(_)
            | Statement::ExportNamedDeclaration(_)
            | Statement::ExportFromDeclaration(_)
            | Statement::ExportAllDeclaration(_) => {}
            Statement::ExportDeclaration(decl) => {
                visitor.visit_declaration(&decl.declaration);
            }
            Statement::ExportDefaultDeclaration(decl) => {
                visitor.visit_export_default_declaration(decl);
            }
            other => visitor.visit_statement(other),
        }
    }
    let extracted_i18n = visitor.extracted_i18n;
    let dynamic_chunks = visitor.dynamic_chunks;

    edits.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.cmp(&b.1)));
    let mut body = String::with_capacity(code.len() + 256);
    let mut cursor = 0usize;
    for (start, end, replacement) in edits {
        if start < cursor {
            bail!("{name}: overlapping AST rewrite spans ({start}..{end} after cursor {cursor})");
        }
        body.push_str(&code[cursor..start]);
        body.push_str(&replacement);
        cursor = end;
    }
    body.push_str(&code[cursor..]);

    let mut out = String::with_capacity(body.len() + 640);
    out.push_str("\"use strict\";\n");
    out.push_str(&format!(
        "module.exports={{__nsh_mp_id:{},__nsh_mp_init:function(exports,__nsh_r){{\n",
        js_string(name)
    ));
    if has_exports {
        out.push_str("Object.defineProperty(exports,\"__esModule\",{value:true});\n");
    }
    if need_default_helper {
        out.push_str("function __nsh_d(m){return m&&m.__esModule?m.default:m;}\n");
    }
    if need_export_star_helper {
        out.push_str(
            "function __nsh_e(e,m){if(!m)return;for(const k of Object.keys(m)){if(k!==\"default\"&&k!==\"__esModule\"&&!Object.prototype.hasOwnProperty.call(e,k))Object.defineProperty(e,k,{enumerable:true,get:()=>m[k]});}}\n",
        );
    }
    if need_default_var {
        out.push_str("var __nsh_default;\n");
    }
    for (exported, local) in &local_getters {
        out.push_str(&format!(
            "Object.defineProperty(exports,{},{{enumerable:true,get:()=>{local}}});\n",
            js_string(exported)
        ));
    }
    if publish_entry {
        out.push_str("globalThis.__nsh_mp_entry=exports;\n");
    }
    for req in &requires {
        out.push_str(req);
        out.push('\n');
    }
    for reexport in &reexport_stmts {
        out.push_str(reexport);
        out.push('\n');
    }
    out.push_str(body.trim_start());
    out.push_str("\n}};\n");

    Ok(TransformedModule {
        code: out,
        extracted_i18n,
        dynamic_chunks,
    })
}

struct BodyRewriter<'a, 'b> {
    code: &'a str,
    scoping: &'b Scoping,
    imported_symbols: &'b HashMap<SymbolId, ImportBinding>,
    i18n_named_symbols: &'b BTreeSet<SymbolId>,
    bootstrap_named_symbols: &'b BTreeSet<SymbolId>,
    nsh_rt_namespace_symbols: &'b HashMap<SymbolId, String>,
    nsh_rt_var: Option<&'b str>,
    strip_bootstrap: bool,
    edits: &'b mut Vec<(usize, usize, String)>,
    extracted_i18n: Option<String>,
    dynamic_chunks: Vec<String>,
}

impl<'a> BodyRewriter<'a, '_> {
    fn symbol_of(&self, id: &IdentifierReference<'_>) -> Option<SymbolId> {
        id.reference_id
            .get()
            .and_then(|r| self.scoping.get_reference(r).symbol_id())
    }

    fn is_unbound(&self, id: &IdentifierReference<'_>) -> bool {
        self.symbol_of(id).is_none()
    }

    fn match_nsh_i18n_callee(&self, callee: &Expression<'a>) -> Option<String> {
        let inner = match callee.get_inner_expression() {
            Expression::SequenceExpression(seq) => seq.expressions.last()?.get_inner_expression(),
            other => other,
        };
        match inner {
            Expression::Identifier(id) => {
                let sym = self.symbol_of(id)?;
                if self.i18n_named_symbols.contains(&sym) {
                    return self.nsh_rt_var.map(str::to_owned);
                }
                None
            }
            Expression::StaticMemberExpression(member) if member.property.name == "i18n" => {
                if let Expression::Identifier(obj) = member.object.get_inner_expression() {
                    let sym = self.symbol_of(obj)?;
                    return self.nsh_rt_namespace_symbols.get(&sym).cloned();
                }
                None
            }
            _ => None,
        }
    }

    fn extract_i18n_arg(&self, call: &CallExpression<'a>) -> Option<String> {
        let arg = call
            .arguments
            .first()?
            .as_expression()?
            .get_inner_expression();
        match arg {
            Expression::StringLiteral(s) => {
                let value: serde_json::Value = serde_json::from_str(s.value.as_str()).ok()?;
                serde_json::to_string(&value).ok()
            }
            Expression::TemplateLiteral(t) => {
                let raw = t.single_quasi()?;
                let value: serde_json::Value = serde_json::from_str(raw.as_str()).ok()?;
                serde_json::to_string(&value).ok()
            }
            Expression::ObjectExpression(obj) => {
                let raw = &self.code[obj.span.start as usize..obj.span.end as usize];
                let value: serde_json::Value = serde_json::from_str(raw).ok()?;
                serde_json::to_string(&value).ok()
            }
            _ => None,
        }
    }

    fn is_nsh_bootstrap_callee(&self, callee: &Expression<'a>) -> bool {
        let inner = match callee.get_inner_expression() {
            Expression::SequenceExpression(seq) => match seq.expressions.last() {
                Some(last) => last.get_inner_expression(),
                None => return false,
            },
            other => other,
        };
        match inner {
            Expression::Identifier(id) => self
                .symbol_of(id)
                .is_some_and(|sym| self.bootstrap_named_symbols.contains(&sym)),
            Expression::StaticMemberExpression(member)
                if matches!(member.property.name.as_str(), "setup" | "target") =>
            {
                if let Expression::Identifier(obj) = member.object.get_inner_expression() {
                    return self
                        .symbol_of(obj)
                        .is_some_and(|sym| self.nsh_rt_namespace_symbols.contains_key(&sym));
                }
                false
            }
            _ => false,
        }
    }

    fn is_nsh_import_callee(&self, callee: &Expression<'a>) -> bool {
        match callee.get_inner_expression() {
            Expression::Identifier(id) => id.name == "__nsh_import" && self.is_unbound(id),
            Expression::StaticMemberExpression(m) if m.property.name == "__nsh_import" => {
                matches!(
                    m.object.get_inner_expression(),
                    Expression::Identifier(obj)
                        if matches!(obj.name.as_str(), "globalThis" | "window" | "self")
                            && self.is_unbound(obj)
                )
            }
            _ => false,
        }
    }
}

impl<'a> Visit<'a> for BodyRewriter<'a, '_> {
    fn visit_chain_expression(&mut self, chain: &ChainExpression<'a>) {
        if self.strip_bootstrap
            && let ChainElement::CallExpression(call) = &chain.expression
            && self.is_nsh_bootstrap_callee(&call.callee)
        {
            self.edits.push((
                chain.span.start as usize,
                chain.span.end as usize,
                "void 0".to_owned(),
            ));
            return;
        }
        walk::walk_chain_expression(self, chain);
    }

    fn visit_call_expression(&mut self, call: &CallExpression<'a>) {
        if self.strip_bootstrap && self.is_nsh_bootstrap_callee(&call.callee) {
            self.edits.push((
                call.span.start as usize,
                call.span.end as usize,
                "void 0".to_owned(),
            ));
            return;
        }

        // 1. Extract `i18n(...)` imported from `"nsh:rt"`.
        if let Some(rt_var) = self.match_nsh_i18n_callee(&call.callee)
            && let Some(json) = self.extract_i18n_arg(call)
        {
            self.extracted_i18n = Some(json);
            self.edits.push((
                call.span.start as usize,
                call.span.end as usize,
                format!(
                    "(globalThis.__nsh_mp_i18n_ready&&globalThis.__nsh_mp_i18n_ready({rt_var}.i18n))"
                ),
            ));
            return;
        }

        // 2. Rewrite `__nsh_import(...)` (both TemplateLiteral and StringLiteral).
        if self.is_nsh_import_callee(&call.callee) {
            let chunk = call.arguments.first().and_then(static_string_arg);
            let deps = call.arguments.get(1).and_then(|arg| {
                let Expression::ArrayExpression(arr) = arg.as_expression()?.get_inner_expression()
                else {
                    return None;
                };
                let mut items = Vec::with_capacity(arr.elements.len());
                for elem in &arr.elements {
                    let (ArrayExpressionElement::StringLiteral(_)
                    | ArrayExpressionElement::TemplateLiteral(_)) = elem
                    else {
                        return None;
                    };
                    items.push(static_string_expr(elem.as_expression()?)?);
                }
                Some(items)
            });

            if let Some(chunk_id) = chunk {
                self.dynamic_chunks.push(chunk_id.clone());
                if let Some(dep_list) = deps {
                    for dep in &dep_list {
                        self.dynamic_chunks.push(dep.clone());
                    }
                    let deps_js: Vec<String> = dep_list.iter().map(|d| js_string(d)).collect();
                    self.edits.push((
                        call.span.start as usize,
                        call.span.end as usize,
                        format!(
                            "globalThis.__nsh_mp_import({},[{}])",
                            js_string(&chunk_id),
                            deps_js.join(",")
                        ),
                    ));
                    return;
                }
                if call.arguments.len() == 1 {
                    self.edits.push((
                        call.span.start as usize,
                        call.span.end as usize,
                        format!("globalThis.__nsh_mp_import({},[])", js_string(&chunk_id)),
                    ));
                    return;
                }
            }

            self.edits.push((
                call.callee.span().start as usize,
                call.callee.span().end as usize,
                "globalThis.__nsh_mp_import".to_owned(),
            ));
            for arg in &call.arguments {
                self.visit_argument(arg);
            }
            return;
        }

        // 3. Direct call of a live-bound chunk import: `(0,__nsh_mK.name)` keeps `this === undefined`.
        if let Expression::Identifier(id) = call.callee.get_inner_expression()
            && let Some(sym) = self.symbol_of(id)
            && let Some(binding) = self.imported_symbols.get(&sym)
        {
            self.edits.push((
                id.span.start as usize,
                id.span.end as usize,
                binding.call_callee(),
            ));
            for arg in &call.arguments {
                self.visit_argument(arg);
            }
            return;
        }

        walk::walk_call_expression(self, call);
    }

    fn visit_tagged_template_expression(&mut self, tagged: &TaggedTemplateExpression<'a>) {
        if let Expression::Identifier(id) = tagged.tag.get_inner_expression()
            && let Some(sym) = self.symbol_of(id)
            && let Some(binding) = self.imported_symbols.get(&sym)
        {
            self.edits.push((
                id.span.start as usize,
                id.span.end as usize,
                binding.call_callee(),
            ));
            self.visit_template_literal(&tagged.quasi);
            return;
        }
        walk::walk_tagged_template_expression(self, tagged);
    }

    fn visit_object_property(&mut self, prop: &ObjectProperty<'a>) {
        if prop.shorthand
            && let Expression::Identifier(id) = &prop.value
            && let Some(sym) = self.symbol_of(id)
            && let Some(binding) = self.imported_symbols.get(&sym)
        {
            self.edits.push((
                prop.span.start as usize,
                prop.span.end as usize,
                format!("{}:{}", id.name, binding.expr()),
            ));
            return;
        }
        walk::walk_object_property(self, prop);
    }

    fn visit_identifier_reference(&mut self, id: &IdentifierReference<'a>) {
        if let Some(sym) = self.symbol_of(id)
            && let Some(binding) = self.imported_symbols.get(&sym)
        {
            self.edits
                .push((id.span.start as usize, id.span.end as usize, binding.expr()));
        }
    }

    fn visit_import_meta(&mut self, meta: &ImportMeta) {
        self.edits.push((
            meta.span.start as usize,
            meta.span.end as usize,
            "({url:\"https://miniprogram.invalid/\"})".to_owned(),
        ));
    }
}

fn normalize_relative_chunk(spec: &str) -> Option<String> {
    let stripped = spec.strip_prefix("./")?;
    if stripped.is_empty() || stripped.starts_with('/') || stripped.contains("..") {
        return None;
    }
    Some(stripped.to_owned())
}

/// Collects every `.js` file under `build_dir` (excluding `assets/`), sorted by
/// POSIX relative path.
pub(crate) fn collect_js_files(build_dir: &Path) -> anyhow::Result<Vec<(String, PathBuf)>> {
    let mut files = Vec::new();
    let mut stack = vec![build_dir.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for entry in fs::read_dir(&dir)? {
            let path = entry?.path();
            if path.is_dir() {
                if path.file_name().and_then(|n| n.to_str()) == Some("assets") {
                    continue;
                }
                stack.push(path);
                continue;
            }
            if path.extension().and_then(|e| e.to_str()) != Some("js") {
                continue;
            }
            let rel = path
                .strip_prefix(build_dir)?
                .to_string_lossy()
                .replace('\\', "/");
            files.push((rel, path));
        }
    }
    files.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(files)
}

/// Returns `true` if the TS/JS source file at `path` declares a default export
/// (`export default ...` or `export { ... as default }`).
pub(crate) fn has_default_export(path: &Path) -> anyhow::Result<bool> {
    let src = fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
    let source_type = SourceType::from_path(path).unwrap_or_else(|_| SourceType::tsx());
    let allocator = Allocator::default();
    let parsed = Parser::new(&allocator, &src, source_type).parse();
    for stmt in &parsed.program.body {
        match stmt {
            Statement::ExportDefaultDeclaration(_) => return Ok(true),
            Statement::ExportNamedDeclaration(decl)
                if decl
                    .specifiers
                    .iter()
                    .any(|s| module_export_name(&s.exported) == "default") =>
            {
                return Ok(true);
            }
            Statement::ExportFromDeclaration(decl)
                if decl
                    .specifiers
                    .iter()
                    .any(|s| module_export_name(&s.exported) == "default") =>
            {
                return Ok(true);
            }
            _ => {}
        }
    }
    Ok(false)
}

/// Scans `build_dir` (`bundle.js` and sibling chunk `.js` files) and returns all
/// bare (non-relative) external module specifiers not in `BUILTIN_FACADES`.
pub(crate) fn unknown_external_specifiers(build_dir: &Path) -> anyhow::Result<BTreeSet<String>> {
    let mut found = BTreeSet::new();
    for (rel, path) in collect_js_files(build_dir)? {
        let src = fs::read_to_string(&path)?;
        for spec in static_imports(&rel, &src)? {
            if !spec.starts_with("./")
                && !spec.starts_with("../")
                && builtin_facade_path(&spec).is_none()
            {
                found.insert(spec);
            }
        }
    }
    Ok(found)
}

/// Transforms an entire `nsh build --release --split` directory (`bundle.js` +
/// chunk `.js` files) into a WeChat Mini Program CJS layout.
///
/// `extra_aliases` maps bare specifiers (e.g. `"acme-icons"` resolved from
/// `nsh.json` `resolve.alias`) to `(filename_in_nsh_aliases, cjs_code)`.
pub(crate) fn transform_bundle_dir(
    build_dir: &Path,
    extra_aliases: &BTreeMap<String, (String, String)>,
) -> anyhow::Result<TransformedBundle> {
    let entry_path = build_dir.join("bundle.js");
    let entry_src = fs::read_to_string(&entry_path)
        .with_context(|| format!("reading {}", entry_path.display()))?;

    let mut raw_chunks: BTreeMap<String, String> = BTreeMap::new();
    for (rel, path) in collect_js_files(build_dir)? {
        if rel == "bundle.js" {
            continue;
        }
        let src =
            fs::read_to_string(&path).with_context(|| format!("reading {}", path.display()))?;
        raw_chunks.insert(rel, src);
    }

    // BFS from `bundle.js` over static imports to identify chunks that must stay
    // in the main package (`nsh/chunks/`) because WeChat forbids synchronous
    // main-package -> subpackage `require()`.
    let mut main_chunk_ids: BTreeSet<String> = BTreeSet::new();
    let mut queue: VecDeque<String> = VecDeque::new();
    for spec in static_imports("bundle.js", &entry_src)? {
        if let Some(chunk_id) = normalize_relative_chunk(&spec)
            && raw_chunks.contains_key(&chunk_id)
            && main_chunk_ids.insert(chunk_id.clone())
        {
            queue.push_back(chunk_id);
        }
    }
    while let Some(id) = queue.pop_front() {
        if let Some(src) = raw_chunks.get(&id) {
            for spec in static_imports(&id, src)? {
                if let Some(dep) = normalize_relative_chunk(&spec)
                    && raw_chunks.contains_key(&dep)
                    && main_chunk_ids.insert(dep.clone())
                {
                    queue.push_back(dep);
                }
            }
        }
    }

    let resolve_for = |from_pkg_path: &str, spec: &str| -> anyhow::Result<String> {
        if let Some(facade) = builtin_facade_path(spec) {
            return Ok(relative_require(from_pkg_path, facade));
        }
        if let Some((alias_file, _)) = extra_aliases.get(spec) {
            return Ok(relative_require(
                from_pkg_path,
                &format!("nsh/aliases/{alias_file}"),
            ));
        }
        if let Some(chunk) = normalize_relative_chunk(spec) {
            if chunk == "bundle.js" {
                // `pkg-app/bundle.js` lives in a subpackage; main-package and
                // `pkg-chunks` modules reach its exports via `nsh/entry-bridge.js`
                // in the main package so there is never a cross-subpackage `require`.
                return Ok(relative_require(from_pkg_path, "nsh/entry-bridge.js"));
            }
            if main_chunk_ids.contains(&chunk) {
                return Ok(relative_require(
                    from_pkg_path,
                    &format!("nsh/chunks/{chunk}"),
                ));
            }
            if raw_chunks.contains_key(&chunk) {
                if from_pkg_path.starts_with("pkg-chunks/") {
                    return Ok(relative_require(
                        from_pkg_path,
                        &format!("pkg-chunks/{chunk}"),
                    ));
                }
                bail!(
                    "{from_pkg_path} statically imports subpackage chunk `{spec}` which is not \
                     in main_chunks"
                );
            }
        }
        bail!(
            "{from_pkg_path} imports unsupported module `{spec}`: nsh-platform-miniprogram does \
             not ship a built-in facade for `{spec}` (map third-party nshms via `resolve.alias` \
             in nsh.json)"
        )
    };

    let mut i18n_json: Option<String> = None;
    let entry_tx = transform_module_with(
        "pkg-app/bundle.js",
        &entry_src,
        |spec| resolve_for("pkg-app/bundle.js", spec),
        false,
        true,
    )?;
    if entry_tx.extracted_i18n.is_some() {
        i18n_json = entry_tx.extracted_i18n;
    }

    let mut main_chunks = BTreeMap::new();
    let mut subpkg_chunks = BTreeMap::new();
    for (id, src) in &raw_chunks {
        let pkg_path = if main_chunk_ids.contains(id) {
            format!("nsh/chunks/{id}")
        } else {
            format!("pkg-chunks/{id}")
        };
        let tx = transform_module_with(
            &pkg_path,
            src,
            |spec| resolve_for(&pkg_path, spec),
            false,
            false,
        )?;
        if i18n_json.is_none() && tx.extracted_i18n.is_some() {
            i18n_json = tx.extracted_i18n;
        }
        if main_chunk_ids.contains(id) {
            main_chunks.insert(id.clone(), tx.code);
        } else {
            subpkg_chunks.insert(id.clone(), tx.code);
        }
    }

    let alias_modules = extra_aliases
        .values()
        .map(|(file, code)| (file.clone(), code.clone()))
        .collect();

    Ok(TransformedBundle {
        entry: entry_tx.code,
        main_chunks,
        subpkg_chunks,
        alias_modules,
        i18n_json,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_resolve(from: &str) -> impl FnMut(&str) -> anyhow::Result<String> + '_ {
        move |spec| {
            if let Some(f) = builtin_facade_path(spec) {
                return Ok(relative_require(from, f));
            }
            if let Some(rel) = normalize_relative_chunk(spec) {
                return Ok(format!("./{rel}"));
            }
            bail!("unexpected specifier {spec}")
        }
    }

    #[test]
    fn destructures_builtin_facades_and_keeps_live_chunk_bindings_collision_free() {
        let src = r#"
import { signal as s, effect } from "nsh";
import * as rt from "nsh:rt";
import def, { helper as h, liveVal } from "./shared.js";
const _m0 = 99;
const _e = 77;
export const count = s(0);
export function make(h) {
  const obj = { count, liveVal, h, _m0, _e };
  return [def, rt.element("view"), obj, effect(() => h)];
}
export { count as total, liveVal as forwarded };
export default function App() { return [h(), make(1)]; }
"#;
        let out = transform_module("bundle.js", src, test_resolve("nsh/app-bundle.js")).unwrap();
        assert!(out.code.contains(
            "module.exports={__nsh_mp_id:\"bundle.js\",__nsh_mp_init:function(exports,__nsh_r){"
        ));
        // Built-in facades destructured inside the session factory without body bloat.
        assert!(
            out.code
                .contains("const __nsh_m0=__nsh_r(require(\"./facades/nsh.js\"));")
        );
        assert!(out.code.contains("const{signal:s,effect}=__nsh_m0;"));
        assert!(
            out.code
                .contains("const __nsh_m1=__nsh_r(require(\"./facades/nsh-rt.js\"));")
        );
        assert!(out.code.contains("const rt=__nsh_m1;"));
        assert!(out.code.contains("const count = s(0);"));
        // Relative chunk keeps live bindings with collision-safe `__nsh_*` identifiers.
        assert!(
            out.code
                .contains("const __nsh_m2=__nsh_r(require(\"./shared.js\"));")
        );
        assert!(out.code.contains("liveVal:__nsh_m2.liveVal, h, _m0, _e"));
        assert!(
            out.code
                .contains("[__nsh_d(__nsh_m2), rt.element(\"view\")")
        );
        assert!(out.code.contains("[(0,__nsh_m2.helper)(), make(1)]"));
        // Live getters for both local exports and re-exported live chunk bindings.
        assert!(
            out.code.contains(
                "Object.defineProperty(exports,\"total\",{enumerable:true,get:()=>count});"
            )
        );
        assert!(out.code.contains(
            "Object.defineProperty(exports,\"forwarded\",{enumerable:true,get:()=>__nsh_m2.liveVal});"
        ));
        assert!(
            out.code.contains(
                "Object.defineProperty(exports,\"default\",{enumerable:true,get:()=>App});"
            )
        );
        assert!(!out.code.contains("import "));
        assert!(!out.code.contains("export "));
    }

    #[test]
    fn extracts_minified_i18n_as_unescaped_utf8() {
        let src = r#"import{i18n as c,setup as u}from"nsh:rt";c(`{"translations":{"zh-CN":{"hello":"\u4f60\u597d"}}}`);u();"#;
        let out = transform_module("bundle.js", src, test_resolve("nsh/app-bundle.js")).unwrap();
        let i18n = out.extracted_i18n.expect("i18n extracted");
        assert!(
            i18n.contains("你好"),
            "expected unescaped UTF-8 CJK: {i18n}"
        );
        assert!(
            !i18n.contains("\\u4f60"),
            "should not keep ASCII escapes: {i18n}"
        );
        assert!(
            out.code
                .contains("globalThis.__nsh_mp_i18n_ready(__nsh_m0.i18n)"),
            "{}",
            out.code
        );
        assert!(
            !out.code.contains("你好"),
            "payload must be removed from main bundle"
        );
    }

    #[test]
    fn extracts_namespace_i18n_call() {
        let src = r#"import * as rt from "nsh:rt";(0,rt.i18n)("{\"translations\":{\"en\":{\"ok\":\"OK\"}}}");"#;
        let out = transform_module("bundle.js", src, test_resolve("nsh/app-bundle.js")).unwrap();
        assert_eq!(
            out.extracted_i18n.as_deref(),
            Some(r#"{"translations":{"en":{"ok":"OK"}}}"#)
        );
        assert!(
            out.code
                .contains("globalThis.__nsh_mp_i18n_ready(__nsh_m0.i18n)")
        );
    }

    #[test]
    fn rewrites_nsh_import_template_and_string_literals() {
        let src = r#"
const a = __nsh_import(`Screen.js`, [`shared.js`]);
const b = __nsh_import("Modal.js", ["a.js", `b.js`]);
"#;
        let out = transform_module("bundle.js", src, test_resolve("nsh/app-bundle.js")).unwrap();
        assert!(
            out.code
                .contains(r#"globalThis.__nsh_mp_import("Screen.js",["shared.js"])"#),
            "{}",
            out.code
        );
        assert!(
            out.code
                .contains(r#"globalThis.__nsh_mp_import("Modal.js",["a.js","b.js"])"#),
            "{}",
            out.code
        );
        assert_eq!(
            out.dynamic_chunks,
            ["Screen.js", "shared.js", "Modal.js", "a.js", "b.js"]
        );
    }

    #[test]
    fn partitions_static_and_dynamic_chunks_and_resolves_extra_aliases() {
        let dir = std::env::temp_dir().join(format!("nsh-mp-cjs-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join("bundle.js"),
            r#"import { helper } from "./shared.js";
import { signal } from "nsh";
import { Icon } from "acme-icons";
export const state = signal(helper());
export const openScreen = () => [Icon, __nsh_import(`Screen.js`, [`lazy-dep.js`])];
"#,
        )
        .unwrap();
        fs::write(
            dir.join("shared.js"),
            r#"export function helper() { return 42; }"#,
        )
        .unwrap();
        fs::write(
            dir.join("Screen.js"),
            r#"import { state } from "./bundle.js";
import { helper } from "./shared.js";
import { tag } from "./lazy-dep.js";
export default function Screen() { return [state(), helper(), tag]; }
"#,
        )
        .unwrap();
        fs::write(dir.join("lazy-dep.js"), r#"export const tag = "lazy";"#).unwrap();

        let unknown = unknown_external_specifiers(&dir).unwrap();
        assert_eq!(unknown.into_iter().collect::<Vec<_>>(), ["acme-icons"]);

        let mut aliases = BTreeMap::new();
        aliases.insert(
            "acme-icons".to_owned(),
            (
                "acme-icons.js".to_owned(),
                "exports.Icon = () => null;\n".to_owned(),
            ),
        );
        let bundle = transform_bundle_dir(&dir, &aliases).unwrap();
        assert!(bundle.main_chunks.contains_key("shared.js"));
        assert!(!bundle.subpkg_chunks.contains_key("shared.js"));
        assert!(bundle.subpkg_chunks.contains_key("Screen.js"));
        assert!(bundle.subpkg_chunks.contains_key("lazy-dep.js"));
        assert!(bundle.alias_modules.contains_key("acme-icons.js"));
        assert!(bundle.entry.contains(r#"__nsh_mp_id:"pkg-app/bundle.js""#));
        assert!(bundle.entry.contains("globalThis.__nsh_mp_entry=exports;"));
        assert!(
            bundle
                .entry
                .contains(r#"__nsh_r(require("../nsh/chunks/shared.js"))"#)
        );
        assert!(
            bundle
                .entry
                .contains(r#"__nsh_r(require("../nsh/aliases/acme-icons.js"))"#)
        );
        assert!(bundle.main_chunks["shared.js"].contains(r#"__nsh_mp_id:"nsh/chunks/shared.js""#));
        assert!(
            bundle.subpkg_chunks["Screen.js"].contains(r#"__nsh_mp_id:"pkg-chunks/Screen.js""#)
        );
        assert!(
            bundle.subpkg_chunks["Screen.js"]
                .contains(r#"__nsh_r(require("../nsh/entry-bridge.js"))"#)
        );
        assert!(
            bundle.subpkg_chunks["Screen.js"]
                .contains(r#"__nsh_r(require("../nsh/chunks/shared.js"))"#)
        );
        assert!(bundle.subpkg_chunks["Screen.js"].contains(r#"__nsh_r(require("./lazy-dep.js"))"#));
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn alias_transform_strips_synthetic_bootstrap_calls() {
        let src = r#"import*as e from"nsh:rt";import{setup as r,element as n}from"nsh:rt";(0,e.target)?.(`0.12.0`),r(null,null,null,null,`{"id":"alias"}`);export function Icon(){return n("view");}"#;
        let out = transform_alias_module(
            "acme-icons.js",
            src,
            test_resolve("nsh/aliases/acme-icons.js"),
        )
        .unwrap();
        assert!(!out.code.contains("0.12.0"), "{}", out.code);
        assert!(!out.code.contains(r#""id":"alias""#), "{}", out.code);
        assert!(out.code.contains("void 0,void 0;"), "{}", out.code);
        assert!(out.code.contains("function Icon()"), "{}", out.code);
    }

    #[test]
    fn detects_default_exports_in_ts_alias_targets() {
        let dir = std::env::temp_dir().join(format!("nsh-mp-def-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let named = dir.join("named.ts");
        let with_default = dir.join("def.tsx");
        let reexport_default = dir.join("reexp.ts");
        fs::write(&named, "export const x = 1;\n").unwrap();
        fs::write(
            &with_default,
            "export default function Icon() { return null; }\n",
        )
        .unwrap();
        fs::write(&reexport_default, "const y = 2; export { y as default };\n").unwrap();
        assert!(!has_default_export(&named).unwrap());
        assert!(has_default_export(&with_default).unwrap());
        assert!(has_default_export(&reexport_default).unwrap());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn rejects_unaliased_third_party_nshm() {
        let dir = std::env::temp_dir().join(format!("nsh-mp-cjs-err-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join("bundle.js"),
            r#"import { Icon } from "acme-icons"; export { Icon };"#,
        )
        .unwrap();
        let err = transform_bundle_dir(&dir, &BTreeMap::new())
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("acme-icons") && err.contains("resolve.alias"),
            "{err}"
        );
        fs::remove_dir_all(&dir).unwrap();
    }
}

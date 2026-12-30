//! Build-time `nsh/base` part and Cargo feature pruning for TSX Mini Program
//! runners (`--target miniprogram`).
//!
//! Statically inspects the ES modules produced by `nsh build --release --split`
//! (plus any compiled `resolve.alias` shim modules) using OXC, and generates a
//! runner that registers only the `nsh_base::parts::*` parts and enables only
//! the optional `nsh-base` Cargo features (`editor`, `rich-editor`, `plot`,
//! `term`, `emoji-picker`) the app actually imports.
//!
//! - Minimal TSX apps that import no `nsh/base` widgets (or only
//!   `NavStack`/`NavPage`/`Dialog`/`createNavStack`/`Input`, which live in
//!   `nsh_base::registry_of([])`) link `parts = []` for the smallest `.wasm.br`.
//! - Dynamic `import(expr)` or escaping `import * as base from "nsh/base"`
//!   conservatively falls back to the full `nsh_base::registry()`.
//! - Optional heavy enhancements (`highlight` syntect, `math` RaTeX + KaTeX
//!   fonts) remain off by default on Mini Program to protect WeChat's 2 MiB
//!   subpackage cap, and can be opted into via `nsh.json` `"features"` or
//!   `"miniprogram": { "features": [...] }`.

use std::{
    collections::{BTreeSet, HashSet},
    fs,
    path::Path,
};

use anyhow::{Context as _, bail};
use oxc::{
    allocator::Allocator,
    ast::ast::{
        BindingPattern, ComputedMemberExpression, Expression, IdentifierReference,
        ImportDeclarationSpecifier, ImportExpression, ModuleExportName, PropertyKey, Statement,
        StaticMemberExpression, VariableDeclarator,
    },
    ast_visit::{Visit, walk},
    parser::Parser,
    semantic::{Scoping, SemanticBuilder, SymbolId},
    span::SourceType,
};

use crate::cjs;

/// Canonical `nsh_base::parts::*` order matching `nsh_base::parts::ALL`.
pub(crate) const ALL_PARTS: &[&str] = &[
    "core",
    "menu",
    "overlays",
    "select",
    "command",
    "combobox",
    "toast",
    "pickers",
    "color_picker",
    "emoji_picker",
    "carousel",
    "tree",
    "fields",
    "text_view",
    "editor",
    "diff",
    "rich_editor",
    "data_table",
    "table",
    "dock",
    "resizable",
    "plot",
    "term",
];

/// Canonical feature order emitted in `runner/Cargo.toml`.
const FEATURE_ORDER: &[&str] = &[
    "browser",
    "editor",
    "rich-editor",
    "plot",
    "term",
    "highlight",
    "math",
    "emoji-picker",
];

/// Exports always provided by `nsh_base::registry_of([])` with zero parts linked.
const NATIVE_VALUE_EXPORTS: &[&str] = &["NavStack", "NavPage", "Dialog", "createNavStack", "Input"];

/// Maps every component, class, and module export of `nsh/base` to its
/// `nsh_base::parts::*` part name. Verified against `nsh_base::parts::ALL` by
/// the unit test `export_table_matches_nsh_base_parts_all`.
const EXPORT_TO_PART: &[(&str, &str)] = &[
    // core
    ("Accordion", "core"),
    ("AccordionHeader", "core"),
    ("AccordionItem", "core"),
    ("AccordionPanel", "core"),
    ("AccordionTrigger", "core"),
    ("AlertDialog", "core"),
    ("Avatar", "core"),
    ("AvatarGroup", "core"),
    ("Button", "core"),
    ("Checkbox", "core"),
    ("Collapsible", "core"),
    ("Link", "core"),
    ("Pagination", "core"),
    ("Progress", "core"),
    ("Radio", "core"),
    ("RadioGroup", "core"),
    ("Scrollbar", "core"),
    ("Slider", "core"),
    ("Switch", "core"),
    ("Tab", "core"),
    ("Tabs", "core"),
    ("TitleBar", "core"),
    ("Toggle", "core"),
    ("ToggleGroup", "core"),
    ("Toolbar", "core"),
    ("ToolbarGroup", "core"),
    ("ToolbarSeparator", "core"),
    // menu
    ("ContextMenu", "menu"),
    ("Menu", "menu"),
    ("MenuBar", "menu"),
    ("MenuButton", "menu"),
    ("MenuItem", "menu"),
    ("MenuSeparator", "menu"),
    ("Submenu", "menu"),
    // overlays
    ("HoverCard", "overlays"),
    ("Popover", "overlays"),
    ("Sheet", "overlays"),
    ("Tooltip", "overlays"),
    // select / command / combobox
    ("Select", "select"),
    ("Command", "command"),
    ("Combobox", "combobox"),
    // toast
    ("Toast", "toast"),
    ("ToastManager", "toast"),
    ("ToastStack", "toast"),
    // pickers
    ("Calendar", "pickers"),
    ("DatePicker", "pickers"),
    ("TimeField", "pickers"),
    // color_picker
    ("ColorArea", "color_picker"),
    ("ColorEyeDropper", "color_picker"),
    ("ColorField", "color_picker"),
    ("ColorPicker", "color_picker"),
    ("ColorSlider", "color_picker"),
    ("ColorSwatch", "color_picker"),
    // emoji_picker (feature = "emoji-picker")
    ("EmojiPicker", "emoji_picker"),
    // carousel
    ("Carousel", "carousel"),
    ("CarouselContent", "carousel"),
    ("CarouselItem", "carousel"),
    ("CarouselNext", "carousel"),
    ("CarouselPagination", "carousel"),
    ("CarouselPaginationItem", "carousel"),
    ("CarouselPrevious", "carousel"),
    // tree
    ("Tree", "tree"),
    // fields
    ("NumberInput", "fields"),
    ("OtpInput", "fields"),
    ("ShortcutInput", "fields"),
    // text_view
    ("TextView", "text_view"),
    // editor / diff (feature = "editor")
    ("Editor", "editor"),
    ("DiffView", "diff"),
    // rich_editor (feature = "rich-editor")
    ("Blockquote", "rich_editor"),
    ("Bold", "rich_editor"),
    ("BulletList", "rich_editor"),
    ("Code", "rich_editor"),
    ("CodeBlock", "rich_editor"),
    ("CodeBlockHighlight", "rich_editor"),
    ("Details", "rich_editor"),
    ("Document", "rich_editor"),
    ("HardBreak", "rich_editor"),
    ("Heading", "rich_editor"),
    ("Highlight", "rich_editor"),
    ("History", "rich_editor"),
    ("HorizontalRule", "rich_editor"),
    ("Italic", "rich_editor"),
    ("ListItem", "rich_editor"),
    ("ListKeymap", "rich_editor"),
    ("OrderedList", "rich_editor"),
    ("Paragraph", "rich_editor"),
    ("RichDecorationViewProps", "rich_editor"),
    ("RichEditor", "rich_editor"),
    ("RichEditorApi", "rich_editor"),
    ("RichEditorPlugin", "rich_editor"),
    ("RichEditorSession", "rich_editor"),
    ("RichExtension", "rich_editor"),
    ("RichExtensionApi", "rich_editor"),
    ("RichImage", "rich_editor"),
    ("RichLink", "rich_editor"),
    ("RichNodeViewProps", "rich_editor"),
    ("RichSchema", "rich_editor"),
    ("RichTable", "rich_editor"),
    ("RichTableApi", "rich_editor"),
    ("RichTableCell", "rich_editor"),
    ("RichTableHeader", "rich_editor"),
    ("RichTableRow", "rich_editor"),
    ("RichTextStyle", "rich_editor"),
    ("StarterKit", "rich_editor"),
    ("Strike", "rich_editor"),
    ("Subscript", "rich_editor"),
    ("Superscript", "rich_editor"),
    ("TableKit", "rich_editor"),
    ("TaskItem", "rich_editor"),
    ("TaskList", "rich_editor"),
    ("TextAlign", "rich_editor"),
    ("TrailingNode", "rich_editor"),
    ("Typography", "rich_editor"),
    ("Underline", "rich_editor"),
    // data_table
    ("DataTable", "data_table"),
    // table
    ("Table", "table"),
    ("TableBody", "table"),
    ("TableCaption", "table"),
    ("TableCell", "table"),
    ("TableFooter", "table"),
    ("TableHead", "table"),
    ("TableHeader", "table"),
    ("TableRow", "table"),
    // dock
    ("DockArea", "dock"),
    ("SplitView", "dock"),
    // resizable
    ("ResizablePanel", "resizable"),
    ("ResizablePanelGroup", "resizable"),
    // term (feature = "term")
    ("Terminal", "term"),
];

/// Selected runner Cargo features and `nsh/base` part registration for a TSX
/// Mini Program build.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Plan {
    /// Ordered `nsh-platform-miniprogram` Cargo features (always starts with `"browser"`).
    pub(crate) features: Vec<&'static str>,
    /// Pruned `nsh_base::parts::*` names (`Some(parts)` -> `tsx_app!(parts = [...])`),
    /// or `None` for the full `nsh_base::registry()` (`tsx_app!()`).
    pub(crate) parts: Option<Vec<&'static str>>,
}

impl Plan {
    /// Analyzes every ES module under `build_dir` plus any `extra_sources`
    /// (compiled `resolve.alias` ESM bundles) and returns the pruned runner plan.
    pub(crate) fn for_tsx_build(
        build_dir: &Path,
        extra_sources: &[(String, String)],
        keep: &[String],
    ) -> anyhow::Result<Self> {
        let mut owned: Vec<(String, String)> = Vec::new();
        for (rel, path) in cjs::collect_js_files(build_dir)? {
            let code =
                fs::read_to_string(&path).with_context(|| format!("reading {}", path.display()))?;
            owned.push((rel, code));
        }
        owned.extend(extra_sources.iter().cloned());
        let refs: Vec<(&str, &str)> = owned
            .iter()
            .map(|(n, c)| (n.as_str(), c.as_str()))
            .collect();
        Self::analyze_modules(&refs, keep)
    }

    /// Computes a pruning plan from in-memory ES module sources and explicit
    /// `keep` feature/part names from `nsh.json`.
    pub(crate) fn analyze_modules(
        modules: &[(&str, &str)],
        keep: &[String],
    ) -> anyhow::Result<Self> {
        let mut usage = BaseUsage::default();
        for (name, code) in modules {
            usage.scan_module(name, code)?;
        }
        Ok(Self::from_usage(&usage, keep))
    }

    fn from_usage(usage: &BaseUsage, keep: &[String]) -> Self {
        let mut features: BTreeSet<&'static str> = BTreeSet::from(["browser"]);
        let mut wanted_parts: BTreeSet<&'static str> = BTreeSet::new();
        let mut full_base = usage.computed_import || usage.whole_base;

        for item in keep {
            match item.as_str() {
                "base-full" | "full" => full_base = true,
                "highlight" => {
                    features.insert("highlight");
                }
                "math" => {
                    features.insert("math");
                }
                "editor" => {
                    features.insert("editor");
                    wanted_parts.insert("editor");
                }
                "diff" => {
                    features.insert("editor");
                    wanted_parts.insert("diff");
                }
                "rich-editor" | "rich_editor" => {
                    features.insert("rich-editor");
                    wanted_parts.insert("rich_editor");
                }
                "plot" => {
                    features.insert("plot");
                    wanted_parts.insert("plot");
                }
                "term" => {
                    features.insert("term");
                    wanted_parts.insert("term");
                }
                "emoji-picker" | "emoji_picker" => {
                    features.insert("emoji-picker");
                    wanted_parts.insert("emoji_picker");
                }
                other => {
                    let normalized = other.replace('-', "_");
                    if let Some(&part) = ALL_PARTS.iter().find(|&&p| p == normalized) {
                        wanted_parts.insert(part);
                    }
                }
            }
        }

        if usage.uses_plot {
            wanted_parts.insert("plot");
        }
        if !full_base {
            for export in &usage.exports {
                if NATIVE_VALUE_EXPORTS.contains(&export.as_str()) {
                    continue;
                }
                if let Some(part) = part_of_export(export) {
                    wanted_parts.insert(part);
                } else {
                    // Unrecognized `nsh/base` export: fall back conservatively so
                    // newer or dynamically added exports are never dropped.
                    full_base = true;
                    break;
                }
            }
        }

        if full_base {
            for f in ["editor", "rich-editor", "plot", "term", "emoji-picker"] {
                features.insert(f);
            }
            return Self {
                features: ordered_features(&features),
                parts: None,
            };
        }

        if usage.scrollbar_theme || !wanted_parts.is_empty() {
            wanted_parts.insert("core");
        }

        if wanted_parts.contains("editor") || wanted_parts.contains("diff") {
            features.insert("editor");
        }
        if wanted_parts.contains("rich_editor") {
            features.insert("rich-editor");
        }
        if wanted_parts.contains("plot") {
            features.insert("plot");
        }
        if wanted_parts.contains("term") {
            features.insert("term");
        }
        if wanted_parts.contains("emoji_picker") {
            features.insert("emoji-picker");
        }

        let ordered_parts: Vec<&'static str> = ALL_PARTS
            .iter()
            .copied()
            .filter(|part| wanted_parts.contains(part))
            .collect();

        Self {
            features: ordered_features(&features),
            parts: Some(ordered_parts),
        }
    }
}

fn ordered_features(features: &BTreeSet<&'static str>) -> Vec<&'static str> {
    FEATURE_ORDER
        .iter()
        .copied()
        .filter(|f| features.contains(f))
        .collect()
}

fn part_of_export(name: &str) -> Option<&'static str> {
    EXPORT_TO_PART
        .iter()
        .find(|(export, _)| *export == name)
        .map(|(_, part)| *part)
}

#[derive(Default)]
struct BaseUsage {
    exports: BTreeSet<String>,
    uses_plot: bool,
    whole_base: bool,
    computed_import: bool,
    scrollbar_theme: bool,
}

impl BaseUsage {
    fn scan_module(&mut self, name: &str, code: &str) -> anyhow::Result<()> {
        if code.contains("scrollbarTheme") {
            self.scrollbar_theme = true;
        }
        let allocator = Allocator::default();
        let parsed = Parser::new(&allocator, code, SourceType::mjs()).parse();
        if let Some(err) = parsed.diagnostics.first() {
            bail!("{name}: failed to parse ES module during pruning: {err}");
        }
        let program = &parsed.program;
        let scoping = SemanticBuilder::new()
            .build(program)
            .semantic
            .into_scoping();

        let mut base_namespaces: HashSet<SymbolId> = HashSet::new();
        for stmt in &program.body {
            match stmt {
                Statement::ImportDeclaration(decl) => match decl.source.value.as_str() {
                    "nsh/base/plot" => self.uses_plot = true,
                    "nsh/base" => {
                        if let Some(specifiers) = &decl.specifiers {
                            for item in specifiers {
                                match item {
                                    ImportDeclarationSpecifier::ImportSpecifier(s) => {
                                        self.exports.insert(export_name(&s.imported));
                                    }
                                    ImportDeclarationSpecifier::ImportDefaultSpecifier(_) => {
                                        self.whole_base = true;
                                    }
                                    ImportDeclarationSpecifier::ImportNamespaceSpecifier(s) => {
                                        base_namespaces.insert(s.local.symbol_id());
                                    }
                                }
                            }
                        }
                    }
                    _ => {}
                },
                Statement::ExportFromDeclaration(decl) => match decl.source.value.as_str() {
                    "nsh/base/plot" => self.uses_plot = true,
                    "nsh/base" => {
                        for item in &decl.specifiers {
                            self.exports.insert(export_name(&item.local));
                        }
                    }
                    _ => {}
                },
                Statement::ExportAllDeclaration(decl) => match decl.source.value.as_str() {
                    "nsh/base/plot" => self.uses_plot = true,
                    "nsh/base" => self.whole_base = true,
                    _ => {}
                },
                _ => {}
            }
        }

        let mut visitor = UsageVisitor {
            scoping: &scoping,
            base_namespaces: &base_namespaces,
            usage: self,
        };
        visitor.visit_program(program);
        Ok(())
    }
}

fn export_name(name: &ModuleExportName<'_>) -> String {
    match name {
        ModuleExportName::IdentifierName(n) => n.name.to_string(),
        ModuleExportName::IdentifierReference(n) => n.name.to_string(),
        ModuleExportName::StringLiteral(s) => s.value.to_string(),
    }
}

fn static_string(expr: &Expression<'_>) -> Option<String> {
    match expr.get_inner_expression() {
        Expression::StringLiteral(s) => Some(s.value.to_string()),
        Expression::TemplateLiteral(t) => t.single_quasi().map(|q| q.to_string()),
        _ => None,
    }
}

struct UsageVisitor<'a> {
    scoping: &'a Scoping,
    base_namespaces: &'a HashSet<SymbolId>,
    usage: &'a mut BaseUsage,
}

impl UsageVisitor<'_> {
    fn is_base_namespace(&self, id: &IdentifierReference<'_>) -> bool {
        id.reference_id
            .get()
            .and_then(|r| self.scoping.get_reference(r).symbol_id())
            .is_some_and(|sym| self.base_namespaces.contains(&sym))
    }
}

impl<'a> Visit<'a> for UsageVisitor<'_> {
    fn visit_import_expression(&mut self, expr: &ImportExpression<'a>) {
        match static_string(&expr.source) {
            Some(spec) if spec == "nsh/base" => self.usage.whole_base = true,
            Some(spec) if spec == "nsh/base/plot" => self.usage.uses_plot = true,
            Some(_) => {}
            None => self.usage.computed_import = true,
        }
        walk::walk_import_expression(self, expr);
    }

    fn visit_static_member_expression(&mut self, member: &StaticMemberExpression<'a>) {
        if let Expression::Identifier(obj) = member.object.get_inner_expression()
            && self.is_base_namespace(obj)
        {
            self.usage.exports.insert(member.property.name.to_string());
            return;
        }
        walk::walk_static_member_expression(self, member);
    }

    fn visit_computed_member_expression(&mut self, member: &ComputedMemberExpression<'a>) {
        if let Expression::Identifier(obj) = member.object.get_inner_expression()
            && self.is_base_namespace(obj)
        {
            if let Some(key) = static_string(&member.expression) {
                self.usage.exports.insert(key);
            } else {
                self.usage.whole_base = true;
            }
            return;
        }
        walk::walk_computed_member_expression(self, member);
    }

    fn visit_variable_declarator(&mut self, decl: &VariableDeclarator<'a>) {
        if let Some(init) = &decl.init
            && let Expression::Identifier(obj) = init.get_inner_expression()
            && self.is_base_namespace(obj)
            && let BindingPattern::ObjectPattern(pat) = &decl.id
            && pat.rest.is_none()
        {
            let mut names = Vec::new();
            let mut all_static = true;
            for prop in &pat.properties {
                match &prop.key {
                    PropertyKey::StaticIdentifier(id) => names.push(id.name.to_string()),
                    PropertyKey::StringLiteral(s) => names.push(s.value.to_string()),
                    _ => {
                        all_static = false;
                        break;
                    }
                }
            }
            if all_static {
                for name in names {
                    self.usage.exports.insert(name);
                }
                self.visit_binding_pattern(&decl.id);
                return;
            }
        }
        walk::walk_variable_declarator(self, decl);
    }

    fn visit_identifier_reference(&mut self, id: &IdentifierReference<'a>) {
        if self.is_base_namespace(id) {
            self.usage.whole_base = true;
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;

    fn analyze(code: &str, keep: &[&str]) -> Plan {
        let keep: Vec<String> = keep.iter().map(|s| (*s).to_owned()).collect();
        Plan::analyze_modules(&[("bundle.js", code)], &keep).unwrap()
    }

    #[test]
    fn minimal_tsx_app_links_zero_base_parts() {
        let plan = analyze(
            r#"import { element, mount } from "nsh:rt";
               import { signal } from "nsh";
               import { NavStack, Input } from "nsh/base";
               const n = signal(0);
               mount(() => [NavStack, Input, element("view"), n()]);"#,
            &[],
        );
        assert_eq!(plan.features, vec!["browser"]);
        assert_eq!(plan.parts, Some(vec![]));
    }

    #[test]
    fn selective_imports_keep_exact_parts_and_required_features_only() {
        let plan = analyze(
            r#"import { Button, Sheet, Select, TextView, DatePicker } from "nsh/base";
               import { Plot } from "nsh/base/plot";
               export { Button, Sheet, Select, TextView, DatePicker, Plot };"#,
            &[],
        );
        // `highlight` and `math` stay off by default for `TextView` on Mini Program.
        assert_eq!(plan.features, vec!["browser", "plot"]);
        assert_eq!(
            plan.parts,
            Some(vec![
                "core",
                "overlays",
                "select",
                "pickers",
                "text_view",
                "plot",
            ])
        );
    }

    #[test]
    fn heavy_parts_enable_their_cargo_features_and_keep_opts_in_highlight_math() {
        let plan = analyze(
            r#"import { Editor, EmojiPicker, Terminal, RichEditor } from "nsh/base";
               export { Editor, EmojiPicker, Terminal, RichEditor };"#,
            &["highlight", "math"],
        );
        assert_eq!(
            plan.features,
            vec![
                "browser",
                "editor",
                "rich-editor",
                "term",
                "highlight",
                "math",
                "emoji-picker",
            ]
        );
        assert_eq!(
            plan.parts,
            Some(vec![
                "core",
                "emoji_picker",
                "editor",
                "rich_editor",
                "term",
            ])
        );
    }

    #[test]
    fn namespace_static_reads_are_pruned_and_escaping_namespace_falls_back() {
        let static_ns = analyze(
            r#"import * as base from "nsh/base";
               const { Toast } = base;
               export const ui = [base.Button, base["Popover"], Toast];"#,
            &[],
        );
        assert_eq!(static_ns.features, vec!["browser"]);
        assert_eq!(static_ns.parts, Some(vec!["core", "overlays", "toast"]));

        let escaping = analyze(
            r#"import * as base from "nsh/base";
               export const all = Object.keys(base);"#,
            &[],
        );
        assert_eq!(escaping.parts, None);
        assert!(escaping.features.contains(&"editor"));
        assert!(escaping.features.contains(&"plot"));

        let dynamic_imp = analyze(r#"export const load = (m) => import(m);"#, &[]);
        assert_eq!(dynamic_imp.parts, None);
    }

    #[test]
    fn export_table_matches_nsh_base_parts_all() {
        let all_names: Vec<&str> = nsh_base::parts::ALL.iter().map(|(name, _)| *name).collect();
        assert_eq!(ALL_PARTS, all_names.as_slice());

        let exports_of = |reg: &nsh_core::element::Registry| -> BTreeSet<String> {
            let mut out: BTreeSet<String> =
                reg.specs().iter().map(|s| s.export.to_string()).collect();
            out.extend(reg.class_specs().iter().map(|c| c.name.to_owned()));
            out.extend(reg.module_specs().iter().map(|m| m.name.to_owned()));
            out
        };

        let mut expected: BTreeSet<(String, &'static str)> = BTreeSet::new();
        for &(part_name, part_fn) in nsh_base::parts::ALL {
            if part_name == "plot" {
                continue;
            }
            for export in exports_of(&nsh_base::registry_of([part_fn])) {
                expected.insert((export, part_name));
            }
        }

        let listed: BTreeSet<(String, &'static str)> = EXPORT_TO_PART
            .iter()
            .map(|&(export, part)| (export.to_owned(), part))
            .collect();
        assert_eq!(listed, expected);
    }
}

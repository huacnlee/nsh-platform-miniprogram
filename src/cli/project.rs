//! WeChat Mini Program project writer, subpackage layout generator, and hard
//! package-size budget enforcer.
//!
//! - Rust-root apps ship as a single package (`nsh/app.wasm.br`).
//! - TSX apps ship with WeChat subpackages (`pkg-nsh-wasm/`, `pkg-app/`,
//!   optional `pkg-i18n/`, optional `pkg-chunks/`), a budget-checked
//!   `preloadRule` (<= 2 MiB cumulative per page), and
//!   `lazyCodeLoading: "requiredComponents"` so each package stays within
//!   WeChat's 2 MiB limit (20 MiB total).

use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
};

use anyhow::{Context as _, bail};
use oxc::{
    allocator::Allocator,
    codegen::{Codegen, CodegenOptions},
    parser::Parser,
    span::SourceType,
};
use serde_json::json;

use crate::cjs::TransformedBundle;

/// Core runtime files included in every Mini Program project (Rust-root and TSX).
const RUNTIME_CORE: &[(&str, &str)] = &[
    ("app.js", include_str!("../../runtime/app.js")),
    ("app.wxss", include_str!("../../runtime/app.wxss")),
    (
        "nsh/polyfills.js",
        include_str!("../../runtime/nsh/polyfills.js"),
    ),
    ("nsh/nsh-mp.js", include_str!("../../runtime/nsh/nsh-mp.js")),
    ("nsh/tree.js", include_str!("../../runtime/nsh/tree.js")),
    ("nsh/canvas.js", include_str!("../../runtime/nsh/canvas.js")),
    (
        "pages/index/index.js",
        include_str!("../../runtime/pages/index/index.js"),
    ),
    (
        "pages/index/index.json",
        include_str!("../../runtime/pages/index/index.json"),
    ),
    (
        "pages/index/index.wxml",
        include_str!("../../runtime/pages/index/index.wxml"),
    ),
    (
        "pages/index/index.wxss",
        include_str!("../../runtime/pages/index/index.wxss"),
    ),
    (
        "components/nsh-node/index.js",
        include_str!("../../runtime/components/nsh-node/index.js"),
    ),
    (
        "components/nsh-node/index.json",
        include_str!("../../runtime/components/nsh-node/index.json"),
    ),
    (
        "components/nsh-node/index.wxml",
        include_str!("../../runtime/components/nsh-node/index.wxml"),
    ),
    (
        "components/nsh-node/index.wxss",
        include_str!("../../runtime/components/nsh-node/index.wxss"),
    ),
];

/// Host-JS bridge and static CJS module facades included only in TSX projects.
const RUNTIME_TSX: &[(&str, &str)] = &[
    (
        "nsh/browser-host.js",
        include_str!("../../runtime/nsh/browser-host.js"),
    ),
    (
        "nsh/browser/values.js",
        include_str!("../../runtime/nsh/browser/values.js"),
    ),
    (
        "nsh/browser/reactive.js",
        include_str!("../../runtime/nsh/browser/reactive.js"),
    ),
    (
        "nsh/browser/dom.js",
        include_str!("../../runtime/nsh/browser/dom.js"),
    ),
    (
        "nsh/browser/modules.js",
        include_str!("../../runtime/nsh/browser/modules.js"),
    ),
    (
        "nsh/browser/components.js",
        include_str!("../../runtime/nsh/browser/components.js"),
    ),
    (
        "nsh/browser/list.js",
        include_str!("../../runtime/nsh/browser/list.js"),
    ),
    (
        "nsh/browser/animation.js",
        include_str!("../../runtime/nsh/browser/animation.js"),
    ),
    (
        "nsh/browser/environment.js",
        include_str!("../../runtime/nsh/browser/environment.js"),
    ),
    (
        "nsh/browser/i18n.js",
        include_str!("../../runtime/nsh/browser/i18n.js"),
    ),
    (
        "nsh/browser/gesture.js",
        include_str!("../../runtime/nsh/browser/gesture.js"),
    ),
    (
        "nsh/browser/navigation.js",
        include_str!("../../runtime/nsh/browser/navigation.js"),
    ),
    (
        "nsh/browser/resource.js",
        include_str!("../../runtime/nsh/browser/resource.js"),
    ),
    (
        "nsh/browser/canvas.js",
        include_str!("../../runtime/nsh/browser/canvas.js"),
    ),
    (
        "nsh/browser/keymap.js",
        include_str!("../../runtime/nsh/browser/keymap.js"),
    ),
    (
        "nsh/browser/host.js",
        include_str!("../../runtime/nsh/browser/host.js"),
    ),
    (
        "nsh/browser/scope.js",
        include_str!("../../runtime/nsh/browser/scope.js"),
    ),
    (
        "nsh/browser/back.js",
        include_str!("../../runtime/nsh/browser/back.js"),
    ),
    (
        "nsh/facades/nsh-rt.js",
        include_str!("../../runtime/nsh/facades/nsh-rt.js"),
    ),
    (
        "nsh/facades/nsh.js",
        include_str!("../../runtime/nsh/facades/nsh.js"),
    ),
    (
        "nsh/facades/nsh-base.js",
        include_str!("../../runtime/nsh/facades/nsh-base.js"),
    ),
    (
        "nsh/facades/nsh-base-plot.js",
        include_str!("../../runtime/nsh/facades/nsh-base-plot.js"),
    ),
    (
        "nsh/facades/nsh-i18n.js",
        include_str!("../../runtime/nsh/facades/nsh-i18n.js"),
    ),
    (
        "nsh/facades/nsh-device.js",
        include_str!("../../runtime/nsh/facades/nsh-device.js"),
    ),
    (
        "nsh/facades/nsh-accessibility.js",
        include_str!("../../runtime/nsh/facades/nsh-accessibility.js"),
    ),
    (
        "nsh/facades/nsh-host.js",
        include_str!("../../runtime/nsh/facades/nsh-host.js"),
    ),
    (
        "nsh/facades/nsh-native.js",
        include_str!("../../runtime/nsh/facades/nsh-native.js"),
    ),
    (
        "nsh/facades/nsh-keymap.js",
        include_str!("../../runtime/nsh/facades/nsh-keymap.js"),
    ),
    (
        "nsh/facades/nsh-animated.js",
        include_str!("../../runtime/nsh/facades/nsh-animated.js"),
    ),
    (
        "nsh/facades/nsh-gesture.js",
        include_str!("../../runtime/nsh/facades/nsh-gesture.js"),
    ),
    (
        "nsh/facades/nsh-mobile.js",
        include_str!("../../runtime/nsh/facades/nsh-mobile.js"),
    ),
    (
        "nsh/facades/nsh-desktop.js",
        include_str!("../../runtime/nsh/facades/nsh-desktop.js"),
    ),
    (
        "nsh/facades/nsh-updater.js",
        include_str!("../../runtime/nsh/facades/nsh-updater.js"),
    ),
];

/// Tourist AppID used by WeChat DevTools when no AppID is supplied.
const TOURIST_APPID: &str = "touristappid";

/// Default WeChat Mini Program base library supporting `WXWebAssembly` `.wasm.br`
/// and `require.async` subpackage loading.
const DEFAULT_BASE_LIB: &str = "3.7.0";

/// WeChat Mini Program hard size limits.
pub(crate) const SINGLE_PACKAGE_LIMIT: u64 = 2 * 1024 * 1024;
pub(crate) const TOTAL_PACKAGE_LIMIT: u64 = 20 * 1024 * 1024;

/// Configuration extracted from the app's `nsh.json`.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct AppConfig {
    /// Display name (`"name"`): navigation bar title and project name.
    pub(crate) name: String,
    /// App identifier (`"id"`).
    pub(crate) id: String,
    /// Whether `nsh.json` declares a Rust root (`"root"`).
    pub(crate) is_rust_root: bool,
    /// Optional AppID configured under `miniprogram.appId`.
    pub(crate) app_id: Option<String>,
    /// Minimum WeChat base library (`miniprogram.minBaseLib`).
    pub(crate) min_base_lib: String,
    /// Optional app-agnostic runtime configuration forwarded into `nsh/mode.js`
    /// (`miniprogram.runtimeConfig`) and exposed as `globalThis.__NSH_MP_CONFIG__`.
    pub(crate) runtime_config: Option<serde_json::Value>,
    /// `resolve.alias` entries declared in `nsh.json`.
    pub(crate) resolve_aliases: BTreeMap<String, String>,
    /// Explicit feature/part names retained via `nsh.json` `"features"` and/or
    /// `"miniprogram.features"` (e.g. `"highlight"`, `"math"`, `"base-full"`).
    pub(crate) features: Vec<String>,
    /// Serialized capabilities JSON if declared in `nsh.json`.
    pub(crate) capabilities_json: Option<String>,
}

impl AppConfig {
    pub(crate) fn read(app: &Path) -> anyhow::Result<AppConfig> {
        let path = app.join("nsh.json");
        let text =
            fs::read_to_string(&path).with_context(|| format!("reading {}", path.display()))?;
        let json: serde_json::Value = serde_json::from_str(&text)
            .with_context(|| format!("{} is not JSON", path.display()))?;
        let dir_name = app
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let mp = &json["miniprogram"];
        let capabilities_json = json
            .get("capabilities")
            .filter(|v| !v.is_null())
            .map(|v| v.to_string());
        let resolve_aliases = json["resolve"]["alias"]
            .as_object()
            .map(|obj| {
                obj.iter()
                    .filter_map(|(k, v)| v.as_str().map(|s| (k.clone(), s.to_owned())))
                    .collect()
            })
            .unwrap_or_default();
        let mut features = Vec::new();
        for list in [json.get("features"), mp.get("features")] {
            if let Some(arr) = list.and_then(|v| v.as_array()) {
                for item in arr.iter().filter_map(|v| v.as_str()) {
                    if !features.iter().any(|existing| existing == item) {
                        features.push(item.to_owned());
                    }
                }
            }
        }
        Ok(AppConfig {
            name: json["name"]
                .as_str()
                .map_or(dir_name.clone(), str::to_owned),
            id: json["id"].as_str().map_or(dir_name, str::to_owned),
            is_rust_root: json.get("root").and_then(|v| v.as_str()).is_some(),
            app_id: mp["appId"]
                .as_str()
                .or_else(|| mp["appid"].as_str())
                .map(str::to_owned),
            min_base_lib: mp["minBaseLib"]
                .as_str()
                .unwrap_or(DEFAULT_BASE_LIB)
                .to_owned(),
            runtime_config: mp.get("runtimeConfig").filter(|v| !v.is_null()).cloned(),
            resolve_aliases,
            features,
            capabilities_json,
        })
    }
}

/// Measured package sizes across the main package and subpackages.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PackageSizes {
    pub(crate) main_bytes: u64,
    pub(crate) subpackages: Vec<(String, u64)>,
    pub(crate) total_bytes: u64,
}

fn minify_js(source: &str) -> String {
    let allocator = Allocator::default();
    let parsed = Parser::new(&allocator, source, SourceType::cjs()).parse();
    if !parsed.diagnostics.is_empty() {
        return source.to_owned();
    }
    Codegen::new()
        .with_options(CodegenOptions::minify())
        .build(&parsed.program)
        .code
}

fn write_files(out: &Path, files: &[(&str, &str)]) -> anyhow::Result<()> {
    for (rel, text) in files {
        let file = out.join(rel);
        if let Some(dir) = file.parent() {
            fs::create_dir_all(dir)?;
        }
        if rel.ends_with(".js") {
            fs::write(&file, minify_js(text))?;
        } else {
            fs::write(&file, text)?;
        }
    }
    Ok(())
}

fn compress_wasm(module: &Path, dest: &Path) -> anyhow::Result<(u64, u64)> {
    let wasm = fs::read(module).with_context(|| format!("reading {}", module.display()))?;
    let mut compressed = Vec::new();
    let params = brotli::enc::BrotliEncoderParams {
        quality: 11,
        lgwin: 24,
        ..Default::default()
    };
    brotli::BrotliCompress(&mut wasm.as_slice(), &mut compressed, &params)?;
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(dest, &compressed)?;
    Ok((compressed.len() as u64, wasm.len() as u64))
}

fn keep_existing_appid(out: &Path) -> Option<String> {
    fs::read_to_string(out.join("project.config.json"))
        .ok()
        .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
        .and_then(|p| p["appid"].as_str().map(str::to_owned))
        .filter(|id| id != TOURIST_APPID)
}

fn write_project_metadata(
    out: &Path,
    config: &AppConfig,
    appid: Option<&str>,
    app_json: &serde_json::Value,
) -> anyhow::Result<()> {
    let resolved_appid = appid
        .map(str::to_owned)
        .or_else(|| config.app_id.clone())
        .or_else(|| keep_existing_appid(out));
    fs::write(out.join("app.json"), pretty(app_json))?;
    fs::write(
        out.join("sitemap.json"),
        pretty(&json!({ "rules": [{ "action": "allow", "page": "*" }] })),
    )?;
    let project = json!({
        "description": format!("{} ({}), a Native Shell app", config.name, config.id),
        "appid": resolved_appid.as_deref().unwrap_or(TOURIST_APPID),
        "projectname": config.name,
        "compileType": "miniprogram",
        "libVersion": config.min_base_lib,
        "setting": {
            "es6": false,
            "enhance": false,
            "minified": true,
            "urlCheck": false,
            "compileHotReLoad": false,
        },
        "packOptions": { "ignore": [], "include": [] },
    });
    fs::write(out.join("project.config.json"), pretty(&project))?;
    Ok(())
}

/// Writes the minimal placeholder page required by WeChat for every subpackage.
fn write_subpackage_page(root: &Path) -> anyhow::Result<()> {
    fs::create_dir_all(root)?;
    fs::write(root.join("index.js"), "Page({});\n")?;
    fs::write(root.join("index.json"), "{}\n")?;
    fs::write(root.join("index.wxml"), "<view />\n")?;
    fs::write(root.join("index.wxss"), "")?;
    Ok(())
}

/// Writes a Rust-root Mini Program project (single package).
pub(crate) fn write_rust(
    out: &Path,
    config: &AppConfig,
    module: &Path,
    assets: Option<&Path>,
    appid: Option<&str>,
    allow_oversize: bool,
) -> anyhow::Result<PackageSizes> {
    fs::create_dir_all(out)?;
    // Remove stale TSX subpackages and bridge modules if switching modes in the same output dir.
    for stale in [
        "pkg-nsh-wasm",
        "pkg-app",
        "pkg-i18n",
        "pkg-chunks",
        "nsh/browser",
        "nsh/facades",
        "nsh/chunks",
        "nsh/aliases",
    ] {
        let _ = fs::remove_dir_all(out.join(stale));
    }
    for stale in [
        "nsh/app.wasm",
        "nsh/app-bundle.js",
        "nsh/entry-bridge.js",
        "nsh/browser-host.js",
    ] {
        let _ = fs::remove_file(out.join(stale));
    }
    write_files(out, RUNTIME_CORE)?;
    fs::write(
        out.join("nsh/mode.js"),
        "'use strict'\nmodule.exports = { mode: 'rust', wasmPath: '/nsh/app.wasm.br' }\n",
    )?;
    let app_json = json!({
        "pages": ["pages/index/index"],
        "window": {
            "navigationBarTitleText": config.name,
            "navigationBarBackgroundColor": "#ffffff",
            "navigationBarTextStyle": "black",
        },
        "sitemapLocation": "sitemap.json",
        "lazyCodeLoading": "requiredComponents",
        "style": "v2",
    });
    write_project_metadata(out, config, appid, &app_json)?;
    if let Some(assets) = assets {
        copy_assets(assets, &out.join("assets"))?;
    }
    let (compressed, raw) = compress_wasm(module, &out.join("nsh/app.wasm.br"))?;
    println!(
        "• the app's module is {:.2} MB ({:.2} MB uncompressed)",
        compressed as f64 / 1024.0 / 1024.0,
        raw as f64 / 1024.0 / 1024.0
    );
    check_sizes(out, &[], allow_oversize)
}

/// Writes a TSX Mini Program project with subpackages (`pkg-nsh-wasm`,
/// `pkg-app`, optional `pkg-i18n`, optional `pkg-chunks`).
#[allow(clippy::too_many_arguments)]
pub(crate) fn write_tsx(
    out: &Path,
    config: &AppConfig,
    module: &Path,
    bundle: &TransformedBundle,
    capabilities_json: Option<&str>,
    assets: Option<&Path>,
    appid: Option<&str>,
    allow_oversize: bool,
) -> anyhow::Result<PackageSizes> {
    fs::create_dir_all(out)?;
    for stale in [
        "pkg-nsh-wasm",
        "pkg-app",
        "pkg-i18n",
        "pkg-chunks",
        "nsh/chunks",
        "nsh/aliases",
    ] {
        let _ = fs::remove_dir_all(out.join(stale));
    }
    let _ = fs::remove_file(out.join("nsh/app.wasm"));
    let _ = fs::remove_file(out.join("nsh/app.wasm.br"));
    let _ = fs::remove_file(out.join("nsh/app-bundle.js"));
    let _ = fs::remove_file(out.join("nsh/entry-bridge.js"));

    write_files(out, RUNTIME_CORE)?;
    write_files(out, RUNTIME_TSX)?;

    // Main-package shared chunks, entry bridge (when chunks exist), and aliases.
    for (id, code) in &bundle.main_chunks {
        let dest = out.join("nsh/chunks").join(id);
        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(&dest, code)?;
    }
    for (file, code) in &bundle.alias_modules {
        let dest = out.join("nsh/aliases").join(file);
        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(&dest, code)?;
    }
    if !bundle.main_chunks.is_empty() || !bundle.subpkg_chunks.is_empty() {
        fs::write(
            out.join("nsh/entry-bridge.js"),
            minify_js(
                "'use strict';\n\
                 module.exports = new Proxy(Object.create(null), {\n\
                   get(_, k) { const e = globalThis.__nsh_mp_entry; return e ? e[k] : undefined; },\n\
                   has(_, k) { const e = globalThis.__nsh_mp_entry; return e ? k in e : false; },\n\
                   ownKeys() { const e = globalThis.__nsh_mp_entry; return e ? Reflect.ownKeys(e) : []; },\n\
                   getOwnPropertyDescriptor(_, k) {\n\
                     const e = globalThis.__nsh_mp_entry;\n\
                     if (!e) return undefined;\n\
                     const d = Object.getOwnPropertyDescriptor(e, k);\n\
                     return d ? { ...d, configurable: true } : undefined;\n\
                   },\n\
                 });\n",
            ),
        )?;
    }

    // Subpackage 1: `pkg-nsh-wasm` (WASM runtime module).
    let wasm_pkg = out.join("pkg-nsh-wasm");
    write_subpackage_page(&wasm_pkg)?;
    fs::write(
        wasm_pkg.join("loader.js"),
        "'use strict'\nmodule.exports = { wasmPath: '/pkg-nsh-wasm/nsh/app.wasm.br' }\n",
    )?;
    let (compressed, raw) = compress_wasm(module, &wasm_pkg.join("nsh/app.wasm.br"))?;
    println!(
        "• the TSX engine module is {:.2} MB ({:.2} MB uncompressed)",
        compressed as f64 / 1024.0 / 1024.0,
        raw as f64 / 1024.0 / 1024.0
    );

    // Subpackage 2: `pkg-app` (compiled TSX app bundle, keeping `main` lean).
    let app_pkg = out.join("pkg-app");
    write_subpackage_page(&app_pkg)?;
    fs::write(
        app_pkg.join("preload.js"),
        "'use strict';module.exports=true;\n",
    )?;
    fs::write(app_pkg.join("bundle.js"), &bundle.entry)?;

    let mut subpackages = vec![
        json!({
            "root": "pkg-nsh-wasm",
            "name": "nshWasm",
            "pages": ["index"],
        }),
        json!({
            "root": "pkg-app",
            "name": "nshApp",
            "pages": ["index"],
        }),
    ];
    let mut subpackage_roots = vec!["pkg-nsh-wasm".to_owned(), "pkg-app".to_owned()];
    let mut boot_candidates = vec!["pkg-nsh-wasm".to_owned(), "pkg-app".to_owned()];

    // Subpackage 3: `pkg-i18n` (extracted UTF-8 i18n payload, when present).
    let has_i18n = bundle.i18n_json.is_some();
    if let Some(i18n_json) = &bundle.i18n_json {
        let i18n_pkg = out.join("pkg-i18n");
        write_subpackage_page(&i18n_pkg)?;
        // Emit as a compact UTF-8 JS string literal so `browser-host.js` passes
        // it directly to `i18n.setup(json)` without a redundant parse/stringify.
        let escaped = serde_json::to_string(i18n_json)?;
        fs::write(
            i18n_pkg.join("data.js"),
            format!("'use strict'\nmodule.exports = {escaped}\n"),
        )?;
        subpackages.push(json!({
            "root": "pkg-i18n",
            "name": "nshI18n",
            "pages": ["index"],
        }));
        subpackage_roots.push("pkg-i18n".to_owned());
        boot_candidates.push("pkg-i18n".to_owned());
    }

    // Subpackage 4: `pkg-chunks` (dynamic split chunks, when present).
    let has_chunks = !bundle.subpkg_chunks.is_empty();
    if has_chunks {
        let chunks_pkg = out.join("pkg-chunks");
        write_subpackage_page(&chunks_pkg)?;
        let mut cases = String::new();
        for (id, code) in &bundle.subpkg_chunks {
            let dest = chunks_pkg.join(id);
            if let Some(parent) = dest.parent() {
                fs::create_dir_all(parent)?;
            }
            fs::write(&dest, code)?;
            let key = serde_json::to_string(id)?;
            let req = serde_json::to_string(&format!("./{id}"))?;
            cases.push_str(&format!("    case {key}: return require({req});\n"));
        }
        fs::write(
            chunks_pkg.join("loader.js"),
            format!(
                "'use strict'\nmodule.exports = function loadChunk(id) {{\n  switch (id) {{\n{cases}    default: throw new Error('unknown Mini Program chunk: ' + id);\n  }}\n}}\n"
            ),
        )?;
        subpackages.push(json!({
            "root": "pkg-chunks",
            "name": "nshChunks",
            "pages": ["index"],
        }));
        subpackage_roots.push("pkg-chunks".to_owned());
    }

    // WeChat statically enforces a 2 MiB cumulative `preloadRule` quota across
    // all pages in the same package. Include only the largest prefix of boot
    // subpackages that fits within `SINGLE_PACKAGE_LIMIT`; remaining subpackages
    // still load concurrently via `require.async` during `start()`.
    let mut preload_packages = Vec::new();
    let mut preload_bytes = 0u64;
    for root in &boot_candidates {
        let size = dir_size(&out.join(root))?;
        if size <= SINGLE_PACKAGE_LIMIT && preload_bytes + size <= SINGLE_PACKAGE_LIMIT {
            preload_bytes += size;
            preload_packages.push(root.clone());
        }
    }

    // Generate static `nsh/mode.js` referencing only subpackages present in this build.
    let caps = capabilities_json
        .or(config.capabilities_json.as_deref())
        .unwrap_or("");
    let i18n_loader = if has_i18n {
        "() => (typeof require.async === 'function' ? require.async('../pkg-i18n/data.js') : Promise.resolve(require('../pkg-i18n/data.js')))"
    } else {
        "null"
    };
    let chunk_loader = if has_chunks {
        "() => (typeof require.async === 'function' ? require.async('../pkg-chunks/loader.js') : Promise.resolve(require('../pkg-chunks/loader.js')))"
    } else {
        "null"
    };
    let runtime_config_js = match &config.runtime_config {
        Some(val) => serde_json::to_string(val)?,
        None => "null".to_owned(),
    };
    fs::write(
        out.join("nsh/mode.js"),
        format!(
            "'use strict'\n\
             module.exports = {{\n\
             \x20 mode: 'tsx',\n\
             \x20 appId: {},\n\
             \x20 capabilities: {},\n\
             \x20 runtimeConfig: {runtime_config_js},\n\
             \x20 wasmPath: '/pkg-nsh-wasm/nsh/app.wasm.br',\n\
             \x20 loadWasmPkg: () => (typeof require.async === 'function' ? require.async('../pkg-nsh-wasm/loader.js') : Promise.resolve(require('../pkg-nsh-wasm/loader.js'))),\n\
             \x20 preloadApp: () => (typeof require.async === 'function' ? require.async('../pkg-app/preload.js') : Promise.resolve(require('../pkg-app/preload.js'))),\n\
             \x20 loadI18n: {i18n_loader},\n\
             \x20 loadChunkLoader: {chunk_loader},\n\
             \x20 createBrowserHost: () => require('./browser-host.js'),\n\
             \x20 loadEntry: () => (typeof require.async === 'function' ? require.async('../pkg-app/bundle.js') : Promise.resolve(require('../pkg-app/bundle.js'))),\n\
             }}\n",
            serde_json::to_string(&config.id)?,
            serde_json::to_string(caps)?,
        ),
    )?;

    let mut app_json = json!({
        "pages": ["pages/index/index"],
        "subpackages": subpackages,
        "window": {
            "navigationBarTitleText": config.name,
            "navigationBarBackgroundColor": "#ffffff",
            "navigationBarTextStyle": "black",
        },
        "sitemapLocation": "sitemap.json",
        "lazyCodeLoading": "requiredComponents",
        "style": "v2",
    });
    if !preload_packages.is_empty() {
        app_json["preloadRule"] = json!({
            "pages/index/index": {
                "network": "all",
                "packages": preload_packages,
            }
        });
    }
    write_project_metadata(out, config, appid, &app_json)?;
    if let Some(assets) = assets {
        copy_assets(assets, &out.join("assets"))?;
    }

    let root_refs: Vec<&str> = subpackage_roots.iter().map(String::as_str).collect();
    check_sizes(out, &root_refs, allow_oversize)
}

/// Computes main package, per-subpackage, and total sizes and enforces WeChat's
/// 2 MiB / 2 MiB / 20 MiB limits unless `allow_oversize` is set.
pub(crate) fn check_sizes(
    out: &Path,
    subpackage_roots: &[&str],
    allow_oversize: bool,
) -> anyhow::Result<PackageSizes> {
    let sub_set: BTreeSet<&str> = subpackage_roots.iter().copied().collect();
    let mut main_bytes = 0u64;
    let mut sub_totals: Vec<(String, u64)> = subpackage_roots
        .iter()
        .map(|root| ((*root).to_owned(), 0u64))
        .collect();

    let mut stack: Vec<PathBuf> = vec![out.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for entry in fs::read_dir(&dir)? {
            let path = entry?.path();
            if path.is_dir() {
                stack.push(path);
                continue;
            }
            let rel = path.strip_prefix(out)?;
            let first = rel
                .components()
                .next()
                .and_then(|c| c.as_os_str().to_str())
                .unwrap_or("");
            // `project.config.json` is DevTools metadata, not uploaded in the package.
            if rel == Path::new("project.config.json") {
                continue;
            }
            let size = entry_size(&path)?;
            if sub_set.contains(first) {
                if let Some((_, total)) = sub_totals.iter_mut().find(|(r, _)| r == first) {
                    *total += size;
                }
            } else {
                main_bytes += size;
            }
        }
    }

    let total_bytes = main_bytes + sub_totals.iter().map(|(_, s)| *s).sum::<u64>();
    println!(
        "• package sizes: main {:.2} MiB{}",
        main_bytes as f64 / 1024.0 / 1024.0,
        if sub_totals.is_empty() {
            String::new()
        } else {
            let parts: Vec<String> = sub_totals
                .iter()
                .map(|(root, s)| format!("{root} {:.2} MiB", *s as f64 / 1024.0 / 1024.0))
                .collect();
            format!(
                ", {} (total {:.2} MiB)",
                parts.join(", "),
                total_bytes as f64 / 1024.0 / 1024.0
            )
        }
    );

    let mut violations = Vec::new();
    if main_bytes > SINGLE_PACKAGE_LIMIT {
        violations.push(format!(
            "main package is {:.2} MiB (limit 2.00 MiB)",
            main_bytes as f64 / 1024.0 / 1024.0
        ));
    }
    for (root, bytes) in &sub_totals {
        if *bytes > SINGLE_PACKAGE_LIMIT {
            violations.push(format!(
                "subpackage `{root}` is {:.2} MiB (limit 2.00 MiB)",
                *bytes as f64 / 1024.0 / 1024.0
            ));
        }
    }
    if total_bytes > TOTAL_PACKAGE_LIMIT {
        violations.push(format!(
            "total package size is {:.2} MiB (limit 20.00 MiB)",
            total_bytes as f64 / 1024.0 / 1024.0
        ));
    }

    if !violations.is_empty() {
        let detail = violations.join("; ");
        if allow_oversize {
            eprintln!("warning: WeChat package size limit exceeded: {detail}");
        } else {
            bail!(
                "WeChat Mini Program package size limit exceeded: {detail} \
                 (pass --allow-oversize for local DevTools debugging)"
            );
        }
    }

    Ok(PackageSizes {
        main_bytes,
        subpackages: sub_totals,
        total_bytes,
    })
}

fn entry_size(path: &Path) -> anyhow::Result<u64> {
    Ok(fs::metadata(path)?.len())
}

fn dir_size(dir: &Path) -> anyhow::Result<u64> {
    let mut total = 0u64;
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        for entry in fs::read_dir(&d)? {
            let path = entry?.path();
            if path.is_dir() {
                stack.push(path);
            } else {
                total += entry_size(&path)?;
            }
        }
    }
    Ok(total)
}

/// Copies app assets (`asset:/...` -> `/assets/...`), excluding bundled fonts
/// which WeChat loads via `wx.loadFontFace` from HTTPS URLs.
fn copy_assets(from: &Path, to: &Path) -> anyhow::Result<()> {
    let _ = fs::remove_dir_all(to);
    let mut stack = vec![from.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for entry in fs::read_dir(&dir)? {
            let path = entry?.path();
            if path.is_dir() {
                stack.push(path);
                continue;
            }
            let font = path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| matches!(e, "ttf" | "otf" | "woff" | "woff2" | "txt"));
            if font {
                continue;
            }
            let target = to.join(path.strip_prefix(from)?);
            if let Some(parent) = target.parent() {
                fs::create_dir_all(parent)?;
            }
            fs::copy(&path, &target)?;
        }
    }
    Ok(())
}

fn pretty(value: &serde_json::Value) -> String {
    serde_json::to_string_pretty(value).unwrap_or_default() + "\n"
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;

    #[test]
    fn writes_rust_and_tsx_projects_and_enforces_size_budget() {
        let dir = std::env::temp_dir().join(format!("nsh-mp-project-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let app = dir.join("counter");
        fs::create_dir_all(&app).unwrap();
        fs::write(
            app.join("nsh.json"),
            r#"{ "name": "Counter", "id": "com.example.counter", "miniprogram": { "minBaseLib": "3.7.0", "runtimeConfig": { "environment": "prod", "apiBase": "https://api.example.com" } } }"#,
        )
        .unwrap();
        let config = AppConfig::read(&app).unwrap();
        assert_eq!(config.name, "Counter");
        assert!(!config.is_rust_root);
        assert_eq!(
            config.runtime_config.as_ref().unwrap()["environment"],
            "prod"
        );
        let module = dir.join("app.wasm");
        fs::write(&module, b"\0asm\x01\0\0\0").unwrap();

        // Rust-root single package
        let out_rust = dir.join("out-rust");
        write_rust(&out_rust, &config, &module, None, None, false).unwrap();
        assert!(out_rust.join("nsh/app.wasm.br").is_file());
        assert!(out_rust.join("nsh/mode.js").is_file());
        let app_json = fs::read_to_string(out_rust.join("app.json")).unwrap();
        assert!(app_json.contains("\"navigationBarTitleText\": \"Counter\""));
        assert!(app_json.contains("\"lazyCodeLoading\": \"requiredComponents\""));

        // TSX multi-subpackage layout
        let out_tsx = dir.join("out-tsx");
        let mut subpkg_chunks = BTreeMap::new();
        subpkg_chunks.insert("Screen.js".to_owned(), "module.exports = {};\n".to_owned());
        let bundle = TransformedBundle {
            entry: "module.exports = {};\n".to_owned(),
            main_chunks: BTreeMap::new(),
            subpkg_chunks,
            alias_modules: BTreeMap::new(),
            i18n_json: Some(r#"{"translations":{"zh-CN":{"hi":"你好"}}}"#.to_owned()),
        };
        write_tsx(&out_tsx, &config, &module, &bundle, None, None, None, false).unwrap();
        assert!(out_tsx.join("pkg-nsh-wasm/nsh/app.wasm.br").is_file());
        assert!(out_tsx.join("pkg-app/bundle.js").is_file());
        assert!(out_tsx.join("pkg-app/preload.js").is_file());
        assert!(out_tsx.join("nsh/entry-bridge.js").is_file());
        assert!(out_tsx.join("pkg-i18n/data.js").is_file());
        assert!(out_tsx.join("pkg-chunks/Screen.js").is_file());
        assert!(out_tsx.join("pkg-chunks/loader.js").is_file());
        let mode_js = fs::read_to_string(out_tsx.join("nsh/mode.js")).unwrap();
        assert!(
            mode_js.contains(
                r#"runtimeConfig: {"apiBase":"https://api.example.com","environment":"prod"}"#
            ) || mode_js.contains(
                r#"runtimeConfig: {"environment":"prod","apiBase":"https://api.example.com"}"#
            ),
            "{mode_js}"
        );
        let tsx_app_json: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(out_tsx.join("app.json")).unwrap()).unwrap();
        assert_eq!(tsx_app_json["subpackages"].as_array().unwrap().len(), 4);
        assert_eq!(tsx_app_json["lazyCodeLoading"], "requiredComponents");
        let preload_total: u64 = tsx_app_json["preloadRule"]["pages/index/index"]["packages"]
            .as_array()
            .unwrap()
            .iter()
            .map(|p| dir_size(&out_tsx.join(p.as_str().unwrap())).unwrap())
            .sum();
        assert!(preload_total <= SINGLE_PACKAGE_LIMIT);

        // Size gate rejects > 2 MiB subpackage unless allow_oversize is true.
        let big = vec![0u8; (SINGLE_PACKAGE_LIMIT + 1024) as usize];
        fs::write(out_tsx.join("pkg-nsh-wasm/oversize.bin"), &big).unwrap();
        assert!(
            check_sizes(
                &out_tsx,
                &["pkg-nsh-wasm", "pkg-app", "pkg-i18n", "pkg-chunks"],
                false
            )
            .is_err()
        );
        assert!(
            check_sizes(
                &out_tsx,
                &["pkg-nsh-wasm", "pkg-app", "pkg-i18n", "pkg-chunks"],
                true
            )
            .is_ok()
        );

        fs::remove_dir_all(&dir).unwrap();
    }
}

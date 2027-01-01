//! `nsh-platform-miniprogram`: the `miniprogram` target of the nsh command
//! line. `nsh package --target miniprogram` (and `run`, `dev`, `test`)
//! finds this program on `PATH` and runs it with the command and its
//! arguments, `NSH` set to the nsh executable (NSH's external target
//! protocol, its `docs/dev/platforms.md`).
//!
//! Supports both Rust-root apps (`nsh.json` `"root"`) and TSX apps (`nsh.json`
//! `"entry"` or `App.tsx`, compiled via `nsh build --release --split`, analyzed
//! for minimal `nsh/base` parts by [`prune`], rewritten into CommonJS by
//! [`cjs`], and packaged into WeChat subpackages by [`project`]).

mod cjs;
mod project;
mod prune;
mod runner;
mod wasm;

use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    env,
    ffi::OsString,
    fs,
    path::{Path, PathBuf},
    process::{Command, ExitCode},
};

use anyhow::{Context as _, bail};

const USAGE: &str = "\
nsh-platform-miniprogram: run Native Shell apps (Rust-root and TSX) in WeChat Mini Programs

Usage (through nsh, which finds this program on PATH):
  nsh package [APP] --target miniprogram [--out DIR] [--appid ID] [--allow-oversize]
  nsh run [APP] --target miniprogram [--appid ID]

Commands:
  package   Build the app into a Mini Program project (default: .nsh/out/miniprogram)
  run, dev  Build it into .nsh/miniprogram/project and open it in WeChat DevTools
  test      Not on this platform: `nsh test` runs the app's tests headless

Options:
  -o, --out DIR        Where `package` writes the project
      --appid ID       The Mini Program's AppID (default: nsh.json or touristappid)
      --allow-oversize Warn instead of failing when a package exceeds WeChat's 2 MiB limit
  -v, --verbose        Show cargo's output
  -h, --help           Show this help
  -V, --version        Show the version";

/// What a command was asked to do.
#[derive(Debug, Default, PartialEq)]
struct Options {
    command: String,
    app: Option<PathBuf>,
    out: Option<PathBuf>,
    appid: Option<String>,
    allow_oversize: bool,
    verbose: bool,
}

fn parse(args: impl IntoIterator<Item = OsString>) -> anyhow::Result<Options> {
    let mut options = Options::default();
    let mut args = args.into_iter().map(|a| a.to_string_lossy().into_owned());
    while let Some(arg) = args.next() {
        let mut value = |name: &str| args.next().with_context(|| format!("{name} needs a value"));
        match arg.as_str() {
            "-h" | "--help" => options.command = "help".into(),
            "-V" | "--version" => options.command = "version".into(),
            "-v" | "--verbose" => options.verbose = true,
            "-o" | "--out" => options.out = Some(value(&arg)?.into()),
            "--appid" => options.appid = Some(value(&arg)?),
            "--allow-oversize" => options.allow_oversize = true,
            // `nsh package`'s release flag: packages are release builds here.
            "--release" => {}
            flag if flag.starts_with('-') => {
                bail!("{flag} is not an option of the miniprogram target\n\n{USAGE}")
            }
            _ if options.command.is_empty() => options.command = arg,
            _ if options.app.is_none() => options.app = Some(arg.into()),
            _ => bail!("unexpected argument {arg}\n\n{USAGE}"),
        }
    }
    Ok(options)
}

fn main() -> ExitCode {
    match run(parse(env::args_os().skip(1))) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {e:#}");
            ExitCode::FAILURE
        }
    }
}

fn run(options: anyhow::Result<Options>) -> anyhow::Result<()> {
    let options = options?;
    match options.command.as_str() {
        "" | "help" => println!("{USAGE}"),
        "version" => println!("nsh-platform-miniprogram {}", env!("CARGO_PKG_VERSION")),
        "package" => {
            let app = app_dir(&options)?;
            let out = match &options.out {
                Some(out) => out.clone(),
                None => app.join(".nsh/out/miniprogram"),
            };
            package(&app, &out, &options)?;
            println!("✓ wrote the Mini Program to {}", out.display());
            println!("  open it in WeChat DevTools (微信开发者工具) to preview or upload it");
        }
        "run" | "dev" => {
            let app = app_dir(&options)?;
            let out = app.join(".nsh/miniprogram/project");
            package(&app, &out, &options)?;
            open(&out)?;
        }
        "test" => bail!(
            "the miniprogram target runs no tests itself: `nsh test` runs the app's tests \
             headless, on NSH's engine, as this platform runs it"
        ),
        other => bail!("{other} is not a command of the miniprogram target\n\n{USAGE}"),
    }
    Ok(())
}

/// The app's directory: `APP` (a directory or its entry file) or the
/// current one, with its `nsh.json`.
fn app_dir(options: &Options) -> anyhow::Result<PathBuf> {
    let given = options.app.clone().unwrap_or_else(|| ".".into());
    let dir = match given.is_file() {
        true => given.parent().map(Path::to_path_buf).unwrap_or_default(),
        false => given,
    };
    let dir = if dir.as_os_str().is_empty() {
        PathBuf::from(".")
    } else {
        dir
    };
    if !dir.join("nsh.json").is_file() {
        bail!(
            "{} has no nsh.json: give the app's directory",
            dir.display()
        );
    }
    dir.canonicalize()
        .with_context(|| format!("no {}", dir.display()))
}

/// The nsh executable that ran this one (`NSH`), or the one on `PATH`.
fn nsh() -> OsString {
    env::var_os("NSH").unwrap_or_else(|| "nsh".into())
}

fn package(app: &Path, out: &Path, options: &Options) -> anyhow::Result<()> {
    let config = project::AppConfig::read(app)?;
    let build_out = app.join(".nsh/miniprogram/build");
    if build_out.exists() {
        fs::remove_dir_all(&build_out)
            .with_context(|| format!("clearing {}", build_out.display()))?;
    }
    let mut cmd = Command::new(nsh());
    cmd.arg("build").arg(app).arg("--out").arg(&build_out);
    if !config.is_rust_root {
        cmd.args(["--release", "--split"]);
    }
    let status = cmd
        .status()
        .context("running nsh (set NSH or put nsh on PATH)")?;
    if !status.success() {
        bail!("nsh build failed");
    }

    let runner_dir = app.join(".nsh/miniprogram/runner");
    let assets = build_out.join("assets");
    let assets_dir = assets.is_dir().then_some(assets.as_path());

    if config.is_rust_root {
        let rust_app = [
            app.join(".nsh/rust-describe/rust-app"),
            app.join(".nsh/rust/rust-app"),
        ]
        .into_iter()
        .find(|dir| dir.join("Cargo.toml").is_file())
        .with_context(|| {
            format!(
                "{} declares \"root\" but no generated rust-app crate was found under \
                 .nsh/rust-describe/rust-app or .nsh/rust/rust-app",
                app.display()
            )
        })?;
        runner::write_rust(&runner_dir, &rust_app)?;
        let module = runner::build(&runner_dir, options.verbose)?;
        let wasm_bytes = fs::read(&module)?;
        wasm::check(&wasm::imports(&wasm_bytes)?)?;
        project::write_rust(
            out,
            &config,
            &module,
            assets_dir,
            options.appid.as_deref(),
            options.allow_oversize,
        )?;
        return Ok(());
    }

    // Compile any bare external specifiers that `nsh.json` explicitly maps via
    // `resolve.alias` (for instance when a Rust UI-set nshm shadows
    // `resolve.alias` during `nsh build`).
    let aliases = compile_shadowed_aliases(app, &build_out, &config)?;

    // Statically discover only the `nsh/base` parts and optional features used
    // across `bundle.js`, split chunks, and compiled alias shims.
    let plan = prune::Plan::for_tsx_build(&build_out, &aliases.esm_sources, &config.features)?;
    match &plan.parts {
        Some(parts) if parts.is_empty() => println!("• nsh/base parts: none (minimal)"),
        Some(parts) => println!("• nsh/base parts: {}", parts.join(", ")),
        None => println!("• nsh/base parts: all (full registry)"),
    }

    // Rewrite ESM bundle + split chunks to CommonJS, extract i18n, and build
    // the pruned host-JS (`feature = "browser"`) WebAssembly runner.
    let bundle = cjs::transform_bundle_dir(&build_out, &aliases.cjs)?;
    let ws_manifest = [
        app.join(".nsh/rust-describe/Cargo.toml"),
        app.join(".nsh/rust/Cargo.toml"),
    ]
    .into_iter()
    .find(|p| p.is_file());
    runner::write_tsx(&runner_dir, ws_manifest.as_deref(), &plan)?;
    let module = runner::build(&runner_dir, options.verbose)?;
    let wasm_bytes = fs::read(&module)?;
    wasm::check(&wasm::imports(&wasm_bytes)?)?;
    wasm::check_tsx_exports(&wasm::exports(&wasm_bytes)?)?;
    let capabilities = fs::read_to_string(build_out.join("capabilities.json")).ok();
    project::write_tsx(
        out,
        &config,
        &module,
        &bundle,
        capabilities.as_deref(),
        assets_dir,
        options.appid.as_deref(),
        options.allow_oversize,
    )?;
    Ok(())
}

struct CompiledAliases {
    /// Specifier -> `(filename_in_nsh_aliases, cjs_code)`.
    cjs: BTreeMap<String, (String, String)>,
    /// Compiled ESM bundles fed into [`prune::Plan::for_tsx_build`].
    esm_sources: Vec<(String, String)>,
}

/// Resolves a local `resolve.alias` target path (explicit file, extensionless
/// `.ts`/`.tsx`/`.mts`/`.js`/`.jsx`/`.mjs`, or directory `index.*`).
fn resolve_alias_target(app: &Path, target_rel: &str) -> Option<PathBuf> {
    let base = app.join(target_rel);
    if base.is_file() {
        return Some(base);
    }
    const EXTS: &[&str] = &["ts", "tsx", "mts", "js", "jsx", "mjs"];
    if base.is_dir() {
        for ext in EXTS {
            let candidate = base.join(format!("index.{ext}"));
            if candidate.is_file() {
                return Some(candidate);
            }
        }
        return None;
    }
    for ext in EXTS {
        let mut candidate = base.as_os_str().to_os_string();
        candidate.push(".");
        candidate.push(ext);
        let path = PathBuf::from(candidate);
        if path.is_file() {
            return Some(path);
        }
    }
    None
}

/// Compiles local `resolve.alias` targets for bare external specifiers that
/// survived `nsh build` (e.g. a third-party Rust UI-set nshm shadowed by a
/// transitive dependency) using an isolated `nsh build --release` with no nshm
/// dependencies.
fn compile_shadowed_aliases(
    app: &Path,
    build_out: &Path,
    config: &project::AppConfig,
) -> anyhow::Result<CompiledAliases> {
    let aliases_root = app.join(".nsh/miniprogram/aliases");
    if aliases_root.exists() {
        let _ = fs::remove_dir_all(&aliases_root);
    }

    let mut queue: VecDeque<String> = cjs::unknown_external_specifiers(build_out)?
        .into_iter()
        .collect();
    let mut seen: BTreeSet<String> = queue.iter().cloned().collect();
    let mut built_esm: BTreeMap<String, (String, String)> = BTreeMap::new();

    let mut resolved_aliases = serde_json::Map::new();
    for (k, v) in &config.resolve_aliases {
        let resolved = resolve_alias_target(app, v).unwrap_or_else(|| app.join(v));
        let abs = resolved.canonicalize().unwrap_or(resolved);
        resolved_aliases.insert(
            k.clone(),
            serde_json::Value::String(abs.to_string_lossy().into_owned()),
        );
    }

    while let Some(spec) = queue.pop_front() {
        let Some(target_rel) = config.resolve_aliases.get(&spec) else {
            continue;
        };
        let target_path = resolve_alias_target(app, target_rel).with_context(|| {
            format!("resolve.alias `{spec}` points to `{target_rel}`, which does not exist")
        })?;
        let target_abs = target_path
            .canonicalize()
            .with_context(|| format!("resolving alias `{spec}` -> {}", target_path.display()))?;
        let filename = cjs::sanitize_alias_filename(&spec);
        let work_dir = aliases_root.join(filename.trim_end_matches(".js"));
        let out_dir = work_dir.join("out");
        fs::create_dir_all(&work_dir)?;

        let alias_manifest = serde_json::json!({
            "name": "alias",
            "id": format!("{}.alias.{}", config.id, filename.trim_end_matches(".js")),
            "entry": "entry.ts",
            "resolve": { "alias": resolved_aliases },
        });
        fs::write(
            work_dir.join("nsh.json"),
            serde_json::to_string_pretty(&alias_manifest)?,
        )?;
        let target_lit = serde_json::to_string(&target_abs.to_string_lossy())?;
        let mut entry_src = format!("export * from {target_lit};\n");
        if cjs::has_default_export(&target_abs)? {
            entry_src.push_str(&format!("export {{ default }} from {target_lit};\n"));
        }
        fs::write(work_dir.join("entry.ts"), entry_src)?;

        let status = Command::new(nsh())
            .arg("build")
            .arg(&work_dir)
            .arg("--out")
            .arg(&out_dir)
            .arg("--release")
            .status()
            .with_context(|| format!("building shadowed alias `{spec}` via nsh build"))?;
        if !status.success() {
            bail!("nsh build failed while compiling aliased module `{spec}` ({target_rel})");
        }
        let built_src = fs::read_to_string(out_dir.join("bundle.js"))
            .with_context(|| format!("reading compiled alias bundle for `{spec}`"))?;

        // Enqueue any further bare specifiers imported by this alias that also
        // appear in `resolve.alias`.
        for dep in cjs::static_imports(&filename, &built_src)? {
            if !dep.starts_with("./")
                && !dep.starts_with("../")
                && cjs::builtin_facade_path(&dep).is_none()
                && config.resolve_aliases.contains_key(&dep)
                && seen.insert(dep.clone())
            {
                queue.push_back(dep);
            }
        }
        built_esm.insert(spec, (filename, built_src));
    }

    let mut compiled = BTreeMap::new();
    let mut esm_sources = Vec::with_capacity(built_esm.len());
    for (spec, (filename, built_src)) in &built_esm {
        esm_sources.push((format!("alias:{filename}"), built_src.clone()));
        let pkg_path = format!("nsh/aliases/{filename}");
        let tx = cjs::transform_alias_module(&pkg_path, built_src, |dep| {
            if let Some(facade) = cjs::builtin_facade_path(dep) {
                Ok(cjs::relative_require(&pkg_path, facade))
            } else if let Some((other_file, _)) = built_esm.get(dep) {
                Ok(cjs::relative_require(
                    &pkg_path,
                    &format!("nsh/aliases/{other_file}"),
                ))
            } else {
                bail!("aliased module `{spec}` imports unsupported specifier `{dep}`")
            }
        })?;
        compiled.insert(spec.clone(), (filename.clone(), tx.code));
    }
    Ok(CompiledAliases {
        cjs: compiled,
        esm_sources,
    })
}

/// Opens the project in WeChat DevTools when its command line is there.
fn open(project: &Path) -> anyhow::Result<()> {
    let cli = [
        "/Applications/wechatwebdevtools.app/Contents/MacOS/cli",
        r"C:\Program Files (x86)\Tencent\微信web开发者工具\cli.bat",
    ]
    .into_iter()
    .map(PathBuf::from)
    .find(|p| p.is_file());
    let Some(cli) = cli else {
        println!("✓ wrote the Mini Program to {}", project.display());
        println!("  open that directory in WeChat DevTools (微信开发者工具)");
        return Ok(());
    };
    let status = Command::new(&cli)
        .args(["open", "--project"])
        .arg(project)
        .status()
        .with_context(|| format!("running {}", cli.display()))?;
    if !status.success() {
        bail!(
            "WeChat DevTools could not open {} (turn on its service port in Settings → Security)",
            project.display()
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(line: &str) -> Vec<OsString> {
        line.split_whitespace().map(OsString::from).collect()
    }

    #[test]
    fn nsh_s_arguments() {
        let options = parse(args(
            "-v package examples/counter --out dist --appid wx123 --allow-oversize",
        ))
        .unwrap();
        assert_eq!(
            options,
            Options {
                command: "package".into(),
                app: Some("examples/counter".into()),
                out: Some("dist".into()),
                appid: Some("wx123".into()),
                allow_oversize: true,
                verbose: true,
            }
        );
        assert!(parse(args("package --sign")).is_err());
        assert_eq!(parse(args("run")).unwrap().command, "run");
    }
}

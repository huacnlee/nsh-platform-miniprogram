# Upstream Origin for `src/browser/` and `runtime/nsh/browser/`

Both directories are adapted from [`longbridge/nsh`](https://github.com/longbridge/nsh)
at tag **`v0.12.0`** (commit `7b4d3a7`, Apache-2.0):

- Rust bridge: `crates/nsh-platform-web/src/browser/` → `src/browser/`
- JS helpers: `crates/nsh-platform-web/web/browser/` → `runtime/nsh/browser/`

When upgrading to a newer NSH release, re-copy the upstream files from the
matching NSH tag and re-apply only the local deltas recorded below.

## `src/browser/` (17 files)

### Verbatim copies (12 files)

Identical to `crates/nsh-platform-web/src/browser/` at `7b4d3a7`:

- `animation.rs`
- `bindings.rs`
- `dom.rs`
- `events.rs`
- `gesture.rs`
- `handles.rs`
- `keymap.rs`
- `modules.rs`
- `reactive.rs`
- `resource.rs`
- `rows.rs`
- `values.rs`

### Modified files (5 files)

| File | Delta from `nsh-platform-web@7b4d3a7` |
|---|---|
| `canvas.rs` | Formatting and doc-comment cleanup only (no logic changes). |
| `compat.rs` | Removed unused `throw_range` helper. |
| `engine.rs` | Report `e.os.name()` instead of hardcoded `"web"` in platform payload; stub web-only timer, frame, and fetch hooks (`wants_frame`, `run_frame`, `next_timer`, `run_timers`, `take_network`, `fetch_event`, `fetch_refused`) because Mini Program JS uses native timers. |
| `mod.rs` | Removed web-only submodules (`fetch`, `fixtures`, `standard`, `timers`) and their opcodes (fetch, test fixtures, manual timers, HMR); wired `nsh_browser_start` through `crate::ffi::start_browser` and `crate::ffi::request_pump`; added `ensure_linked()` to anchor `nsh_browser_*` exports in `cdylib` runners. |
| `protocol.rs` | Removed unused `JSON_DEPTH` constant. |

### Omitted upstream files (4 files)

`fetch.rs`, `fixtures.rs`, `standard.rs`, and `timers.rs` (browser fetch,
test-fixture harness, web standard-library globals, and manual test clock).

## `runtime/nsh/browser/` (17 files)

### Mechanical ESM-to-CommonJS ports (12 files)

Logic unchanged from `crates/nsh-platform-web/web/browser/` at `7b4d3a7`;
converted `import`/`export` syntax to `'use strict'`, `require(...)`, and
`module.exports`:

- `animation.js`
- `canvas.js`
- `components.js`
- `gesture.js`
- `host.js`
- `keymap.js`
- `list.js`
- `modules.js`
- `navigation.js`
- `reactive.js`
- `resource.js`
- `values.js`

### Adapted files (5 files)

| File | Delta from `nsh-platform-web@7b4d3a7` |
|---|---|
| `back.js` | ESM-to-CommonJS conversion and formatting cleanup. |
| `dom.js` | ESM-to-CommonJS conversion; replaced `document.baseURI` fallback in `metaUrl` with `"https://miniprogram.invalid/"`. |
| `environment.js` | ESM-to-CommonJS conversion; changed initial defaults from web/desktop (`shaders: true`) to Mini Program phone (`name: "miniprogram"`, `os: "ios"`, `idiom: "phone"`, `desktop: false`, `shaders: false`). |
| `i18n.js` | ESM-to-CommonJS conversion; guarded `Intl.getCanonicalLocales` with a BCP 47 regex fallback for Mini Program runtimes where `Intl` is absent. |
| `scope.js` | ESM-to-CommonJS conversion; removed browser-realm barrel re-exports (`standard`, `testing`, `fetch`, `hot`) while keeping `configureAPIs`. |

### Omitted upstream files

Web-only host/DOM/loader/HMR/test files (`address.js`, `bootstrap.js`,
`buffer.js`, `extensions.js`, `fetch.js`, `hot.js`, `loader.js`, `page.js`,
`path.js`, `realm.js`, `rewrite.js`, `runtime.js`, `standard.js`,
`testing.js`, `web-bridge.js`, and `*.test.mjs`) are omitted and replaced by
`runtime/nsh/browser-host.js`, `runtime/nsh/facades/*`, and
`runtime/nsh/polyfills.js`.

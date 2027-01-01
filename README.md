# nsh-platform-miniprogram

[![crates.io](https://img.shields.io/crates/v/nsh-platform-miniprogram.svg)](https://crates.io/crates/nsh-platform-miniprogram)
[![docs.rs](https://img.shields.io/docsrs/nsh-platform-miniprogram)](https://docs.rs/nsh-platform-miniprogram)

[中文](README.zh-CN.md)

Run [Native Shell](https://github.com/longbridge/nsh) (NSH) apps in **WeChat Mini Programs** (微信小程序).

> **A demonstration, not an official NSH platform.** This project shows how a platform is built on NSH's public
> platform extension points, outside the NSH repository. NSH does not ship, test or support it, and its author does not
> plan to maintain it long term: there is no need for Mini Programs in our own work. If you would like to take over its
> maintenance, please get in touch ([@huacnlee](https://github.com/huacnlee)). Issues and pull requests belong here, not
> in `longbridge/nsh`.

It is also the worked example for [Building a platform](https://github.com/longbridge/nsh/blob/main/website/docs/platform-extensions.md):
every part of an NSH backend (the engine, mount batches, text, input, the command line's target) appears here in a
small, complete form. Read this repository alongside that page if you want to bring NSH to another platform.

## Usage

The platform is a [platform nshm](https://github.com/longbridge/nsh/blob/main/website/docs/nshm.md#platform-nshm),
published on crates.io as [`nsh-platform-miniprogram`](https://crates.io/crates/nsh-platform-miniprogram). Add it to
the app:

```sh
rustup target add wasm32-unknown-unknown
cd my-app
nsh add nsh-platform-miniprogram                    # "dependencies" in nsh.json, pinned in nsh.lock

nsh package --target miniprogram --out dist         # writes a Mini Program project
nsh run --target miniprogram                        # builds it and opens it in WeChat DevTools
```

`nsh.json` then has:

```json
{ "dependencies": { "nsh-platform-miniprogram": "^0.12.0" } }
```

Optional WeChat settings live under `"miniprogram"` in `nsh.json`:

```json
{
  "miniprogram": {
    "appId": "wx1234567890abcdef",
    "minBaseLib": "3.7.0",
    "features": ["highlight", "math"]
  }
}
```

- `appId`: Mini Program AppID (`--appid <id>` overrides it; default: `touristappid`).
- `minBaseLib`: minimum WeChat base library written to `project.config.json` (default: `3.7.0`).
- `features`: optional `nsh/base` features or parts to retain in TSX runners (also reads top-level `"features"`). Heavy enhancements such as `highlight` and `math` stay off by default on Mini Program to protect WeChat's 2 MiB subpackage limit.

> Note: `nsh 0.12.0` prints ``unknown key `miniprogram`, ignored`` when reading these settings; the platform CLI still reads and applies them.

For third-party native UI-set nshms that do not target WebAssembly, map them to a TypeScript/JavaScript implementation via `"resolve": { "alias": { "my-native-ui": "./src/mp-shim.ts" } }` in `nsh.json`.

For `--target miniprogram`, `nsh` builds the platform's binary `nsh-platform-miniprogram` in the app's
`.nsh/platforms/miniprogram` and runs it. The app is not linked with the platform: it stays a TSX or Rust app as it
was. The project it writes opens in
[WeChat DevTools](https://developers.weixin.qq.com/miniprogram/dev/devtools/download.html) (`brew install --cask
wechatwebdevtools`); `nsh run` opens it through DevTools' command line, which needs **Settings → Security → Service port** turned on.

To track this repository's `main` directly instead of a crates.io release, add it from GitHub:
`nsh add github:huacnlee/nsh-platform-miniprogram`.

In the app, the platform is `platform.name === "miniprogram"` (TSX) or `platform_name() == "miniprogram"` (Rust); `platform.os` is the OS of the phone WeChat runs on (`"ios"` or `"android"`).

## How it works

```
your app (Rust or TSX)  components, layout, state
nsh-engine              LocalEngine (plus nsh-engine/browser for TSX), in WebAssembly in the logic layer
nsh-platform-miniprogram (one crate: the library is the backend, the binary the CLI)
  src/lib.rs            Runtime: starts the engine, pumps it, sends taps, scrolls and device/lifecycle updates
  src/encode.rs         each MountBatch → JSON operations (["c", 2, "view"], ["f", 2, 0, 0, 100, 40], ...)
  src/text.rs           a TextEngine on the logic layer's canvas measureText; lines of styled runs broken on the engine's side
  src/effects.rs        shadows, gradients, filters, transforms, transitions as CSS
  src/anim.rs           NSH's animation graph, ticked on the Mini Program's frames; bound values as inline CSS
  src/canvas.rs         a canvas's drawing as 2D context calls, replayed by nsh/canvas.js
  src/browser/          host-JS value and reactive bridge adapted from NSH's nsh-platform-web (feature `browser`)
  src/host_backends.rs  Storage, Clipboard, Picker, and Audio backends wired to WeChat `wx.*` APIs
  src/ffi.rs            the module's exports (nsh_mp_*, nsh_browser_*) and imports (nsh_mp.*, nsh_browser.*, nsh.*)
runtime/
  nsh/nsh-mp.js         loads app.wasm.br (WXWebAssembly), runs timers and frames, routes events and host services
  nsh/browser-host.js   wires nsh_browser_* to WeChat's JS engine via static CommonJS facades (no `eval`)
  nsh/polyfills.js      WASM-backed WHATWG URL + URLSearchParams, TextEncoder/TextDecoder, Blob/File, AbortController, WeakRef, and clear-error fetch/WebSocket stubs
  nsh/tree.js           the views as a tree of plain objects; each batch becomes the fewest setData paths
  components/nsh-node   a recursive component: each view absolutely positioned at the frame NSH laid out
src/cli/ (the nshm's binary nsh-platform-miniprogram)
  package / run         Rust-root: links NSH's `nsh_rust_app` (`app_ui_sets()`) into a single package
                        TSX: `$NSH build --release --split`, prunes `nsh/base` parts (`prune.rs`), rewrites ESM
                        to CommonJS with OXC (`cjs.rs`), extracts i18n, builds a `browser` runner, checks
                        imports/exports, and writes WeChat subpackages with 2 MiB budget enforcement
```

NSH lays out everything; the Mini Program only places views at their frames and draws text lines where the engine
measured them. TSX apps run directly in WeChat's JavaScript engine via NSH's `nsh-engine/browser` bridge without
embedding QuickJS or using `eval`.

## Status

- Supports both **Rust-root** (`nsh.json` `"rust"` + `"root"`) and **TSX** (`nsh.json` `"entry"` / `App.tsx`) apps.
- Shown: views (background, corners, borders, opacity, clipping, shadows, gradients, filters, the backdrop's blur,
  transforms, style transitions and keyframes), text (spans of their own font, size, weight, color, decoration and
  spacing on a shared baseline, inline views), images by URL and the app's own, videos (`<video>`: `autoplay`, `loop`,
  `muted`, `controls`, `fit`, plus runtime `play`/`pause` and `playbackRate` via `VideoContext`), canvases (drawn in
  the logic layer and shown as pictures), scroll views (and scrolling them from the app), text inputs (single and
  multiline: typing, submit, focus; `adjust-position` is disabled so WeChat does not shift the page on top of NSH's
  `keyboardFrame()` / `env(keyboard-inset-height)`, matching iOS, Android, and HarmonyOS), taps (`onPress`,
  `onPressIn` / `onPressOut`, `onLongPress`) and press states (`active:`), the native animation graph (springs,
  timings, values that follow scroll offsets), navigation stacks on the Mini Program's own pages (its navigation
  bar, back button and back gesture), modals and sheets over the top page, light and dark appearance, safe areas,
  software keyboard height, locale, foreground/background lifecycle, window resizes, and WeChat-backed `Storage`,
  `Clipboard` (synchronous `clipboardGet` returns only text last written by the current Mini Program session, not text
  copied from other apps, because `wx.getClipboardData` is asynchronous and triggers a WeChat system toast), `Picker`
  (binary `ArrayBuffer` transfer via WASM linear memory), `AudioPlayer`, and `nsh/i18n` for TSX apps.
- Not yet: `fetch` and `WebSocket` (when absent, stubs reject/throw with a clear message pointing to `wx.request` /
  `wx.connectSocket`), the app's font files, video `volume` control (WeChat `<video>` has no volume API; only `muted`
  is supported), gestures beyond taps (drags, pinches), pull to refresh, sticky list cells, images on canvases, inline
  views aligned other than on the baseline, web views, custom shaders.

Pull requests for any of these are welcome.

## Package size

WeChat limits each package (main or subpackage) to **2 MiB** and the whole Mini Program to **20 MiB**. Modules are
built with `opt-level = "z"`, fat LTO, `panic = "abort"`, and wasm32 size-gating features in `nsh-core`, then shipped
brotli-compressed (`app.wasm.br`, loaded by `WXWebAssembly`):

- **Rust-root apps** ship as a single package (`nsh/app.wasm.br`), linking only `nsh_rust_app::app_ui_sets()`.
- **TSX apps** statically prune `nsh/base` to the exact parts the bundle imports (zero parts for apps that only use
  primitives or `NavStack`/`Input`) and split output into WeChat subpackages: `pkg-nsh-wasm` (WASM engine), `pkg-app`
  (compiled app bundle), optional `pkg-i18n` (extracted UTF-8 translations), and optional `pkg-chunks` (dynamic split
  chunks), with a budget-checked `preloadRule` and `lazyCodeLoading: "requiredComponents"`.

| App | Mode | Uncompressed WASM | Brotli `.wasm.br` |
|---|---|---|---|
| `examples/counter` | Rust-root | 3.19 MB | 0.93 MB |
| `examples/counter-tsx` | TSX (pruned) | 4.05 MB | 1.14 MB |

`package` fails when any package exceeds 2 MiB or the total exceeds 20 MiB (`--allow-oversize` downgrades this to a
warning for local DevTools debugging).

## Following NSH

The platform is built against NSH `0.12.0`: mount items, the text engine, the browser bridge protocol, and events grow
with each release. Each release of this platform aligns its version with the NSH release it supports; `package` checks
every WebAssembly import (`nsh.*`, `nsh_mp.*`, `nsh_browser.*`) and TSX export before writing the project.

## Development

```sh
cargo test --locked                                        # backend (LocalEngine counter) and CLI (prune, CJS, project)
node --test 'runtime/test/*.test.js'                       # tree, polyfills, and CJS facade unit tests

# End-to-end headless verification on Node through the real runtime and compiled WASM modules
cargo install --path . --locked
nsh package examples/counter --target miniprogram --out /tmp/mp-counter
nsh package examples/counter-tsx --target miniprogram --out /tmp/mp-counter-tsx
NSH_MP_PROJECT=/tmp/mp-counter \
NSH_MP_TSX_PROJECT=/tmp/mp-counter-tsx \
NSH_MP_WASM=examples/counter-tsx/.nsh/miniprogram/runner/target/wasm32-unknown-unknown/release/nsh_miniprogram_runner.wasm \
  node --test 'runtime/test/*.test.js'
```

`NSH_MINIPROGRAM_SOURCE=<checkout>` makes the CLI build runners against a local checkout of this repository.

## License

Apache-2.0.

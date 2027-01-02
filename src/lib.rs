//! A community-maintained NSH platform: Native Shell apps in WeChat mini
//! programs. It is also the worked example of NSH's platform extension
//! points (NSH's `docs/dev/platforms.md`): a backend built only on NSH's
//! public engine API, outside NSH's repository.
//!
//! How it fits together:
//!
//! - The engine ([`nsh_engine::LocalEngine`]: the core, layout, the
//!   reactive graph and the app's Rust components) runs in WebAssembly in
//!   the Mini Program's logic layer, driven by its timers ([`Runtime`]).
//! - Each commit's [`nsh_core::MountBatch`] becomes JSON operations
//!   ([`encode`]) that the runtime `runtime/nsh-mp.js` applies to a tree of
//!   plain objects and hands to the render layer with `setData`; a
//!   recursive component (`runtime/components/nsh-node`) draws each node at
//!   the frame the engine laid out.
//! - Text is measured with the host's fonts and broken into lines here
//!   ([`text`]); the render layer draws the lines where they were placed.
//! - Taps come back as `onPress` / `onPressIn` / `onPressOut` events, and
//!   scroll views report their offsets, through [`EngineControl`].
//!
//! The platform names itself `"miniprogram"` (`platform.name`,
//! [`Environment::platform`]) and reports the OS of the device WeChat
//! runs on in `platform.os` (iOS, Android, or a desktop OS in WeChat for
//! PC), a phone ([`Idiom::Phone`]).
//!
//! A runner crate (the CLI writes it) starts an app with [`app!`] and links
//! this crate for `wasm32-unknown-unknown`, where `ffi` exports the
//! functions `nsh-mp.js` calls.

mod anim;
#[cfg(all(feature = "browser", target_arch = "wasm32"))]
#[doc(hidden)]
pub mod browser;
pub mod canvas;
mod effects;
pub mod encode;
#[cfg(target_arch = "wasm32")]
pub mod ffi;
pub(crate) mod host_backends;
pub mod text;
#[cfg(all(feature = "browser", any(test, target_arch = "wasm32")))]
pub(crate) mod url_parse;

#[cfg(feature = "browser")]
#[doc(hidden)]
pub use nsh_base;

use std::sync::{Arc, Mutex};

use nsh_core::{
    EventKind, EventPayload, MountBatch, Points, Size,
    element::{Registry, Root},
    geometry::{Edges, point},
    platform::{ColorScheme, Idiom, Lifecycle, Locale, Os},
};
use nsh_engine::{App, EngineConfig, EngineControl, Environment, LocalEngine, MountSink};
use serde_json::Value;

use crate::host_backends::HostBackends;
use crate::text::{Measure, MiniProgramTextEngine};

/// The name this platform reports in `platform.name` and is selected with
/// (`nsh run --target miniprogram`).
pub const PLATFORM_NAME: &str = "miniprogram";

/// What the Mini Program reports about the device at start
/// (`wx.getWindowInfo()`, `wx.getAppBaseInfo()`, `wx.getDeviceInfo()`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Device {
    /// The page's size in px (points).
    pub width: f32,
    /// The page's height.
    pub height: f32,
    /// Device pixels per px.
    pub pixel_ratio: f32,
    /// The system shows dark mode.
    pub dark: bool,
    /// The OS WeChat runs on (`wx.getDeviceInfo().platform`).
    pub os: Os,
    /// Safe-area insets `[top, right, bottom, left]` in points.
    pub safe_area: [f32; 4],
    /// Current software keyboard height in points.
    pub keyboard_height: f32,
    /// Active BCP 47 locale tag.
    pub locale: Locale,
    /// Application foreground/background lifecycle state.
    pub lifecycle: Lifecycle,
}

impl Default for Device {
    fn default() -> Self {
        Device {
            width: 375.0,
            height: 667.0,
            pixel_ratio: 2.0,
            dark: false,
            os: Os::Ios,
            safe_area: [0.0; 4],
            keyboard_height: 0.0,
            locale: Locale::EN_US,
            lifecycle: Lifecycle::Active,
        }
    }
}

impl Device {
    /// The environment the engine runs the app in.
    pub fn environment(&self) -> Environment {
        let mut env = Environment {
            window: Size::new(Points(self.width), Points(self.height)),
            safe_area: Edges {
                top: Points(self.safe_area[0]),
                right: Points(self.safe_area[1]),
                bottom: Points(self.safe_area[2]),
                left: Points(self.safe_area[3]),
            },
            keyboard_height: Points(self.keyboard_height),
            color_scheme: match self.dark {
                true => ColorScheme::Dark,
                false => ColorScheme::Light,
            },
            pixel_ratio: self.pixel_ratio,
            locale: self.locale,
            lifecycle: self.lifecycle,
            os: self.os,
            platform: Some(PLATFORM_NAME),
            idiom: Idiom::Phone,
            tab_bar: false,
            clipboard_images: Some(false),
            scheme_links: Some(false),
            audio: cfg!(feature = "browser"),
            web_input: false,
            web_evaluate: false,
            web_views: false,
            shaders: false,
            ..Environment::default()
        };
        env.locale_settings.languages = nsh_core::platform::Languages::one(self.locale);
        env
    }
}

/// What the engine hands the Mini Program between two pumps.
#[derive(Default)]
struct Outbox {
    /// Each commit's operations ([`encode::batch`]), in order.
    batches: Vec<Value>,
    /// The engine asked for a display frame.
    frame: bool,
    /// Errors of the app, as text.
    errors: Vec<String>,
    /// The native animation graph, which the batches drive.
    anim: anim::Anim,
    /// Live inline image payloads (`data:` URIs, `blob:` URLs, RGBA buffers).
    inline_images: nsh_core::image::InlineImages,
    /// Newly registered inline images to deliver before `batches`.
    new_images: Vec<InlineImage>,
}

/// A newly referenced inline image payload (`data:`, `blob:`, or RGBA)
/// to deliver to the host runtime before applying commit batches.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InlineImage {
    /// The engine's cache key (`data:<mime>;nsh-key=<digest>`).
    pub uri: String,
    /// The resolved MIME type (e.g. `image/svg+xml`, `image/png`).
    pub mime: String,
    /// Encoded image bytes (RGBA buffers are PNG-encoded lazily via
    /// [`nsh_core::ImageData::bytes`]).
    pub bytes: Vec<u8>,
}

impl InlineImage {
    /// Encodes this payload as a `data:<mime>;base64,...` URI.
    pub fn data_uri(&self) -> String {
        use base64::Engine as _;
        let encoded = base64::engine::general_purpose::STANDARD.encode(&self.bytes);
        format!("data:{};base64,{encoded}", self.mime)
    }

    /// File extension matching [`Self::mime`] for host temp-file offload.
    pub fn extension(&self) -> &'static str {
        if self.mime.eq_ignore_ascii_case("image/svg+xml") {
            "svg"
        } else {
            nsh_core::picker::extension(&self.mime).unwrap_or("bin")
        }
    }
}

/// Resolves the MIME type of an inline image from `nsh-core`'s `data:<mime>;`
/// key prefix, falling back to `nsh_core::svg::sniff` and
/// `nsh_core::picker::sniff`.
fn resolve_inline_mime(uri: &str, bytes: &[u8]) -> String {
    if let Some(rest) = uri.strip_prefix("data:") {
        let end = rest.find([';', ',']).unwrap_or(rest.len());
        let mime = rest[..end].trim();
        if mime.contains('/') {
            return mime.to_ascii_lowercase();
        }
    }
    if nsh_core::svg::sniff(bytes) {
        return "image/svg+xml".to_owned();
    }
    nsh_core::picker::sniff(bytes)
        .unwrap_or("application/octet-stream")
        .to_owned()
}

/// Registers an inline [`nsh_core::ImageSource`] payload once while referenced.
fn register_image(outbox: &mut Outbox, source: &nsh_core::ImageSource) {
    let Some(data) = &source.data else { return };
    if !outbox.inline_images.register(source) {
        return;
    }
    // `ImageData::bytes()` lazily PNG-encodes RGBA pixel buffers.
    let bytes = data.bytes().to_vec();
    let mime = resolve_inline_mime(&source.uri, &bytes);
    outbox.new_images.push(InlineImage {
        uri: source.uri.to_string(),
        mime,
        bytes,
    });
}

/// The engine's [`MountSink`]: encodes each commit into the outbox.
struct Sink(Arc<Mutex<Outbox>>);

impl MountSink for Sink {
    fn submit(&self, batch: MountBatch) {
        let mut outbox = self.0.lock().unwrap_or_else(|e| e.into_inner());
        for item in &batch.items {
            outbox.anim.apply(item);
            if let nsh_core::MountItem::Image {
                source: Some(source),
                ..
            } = item
            {
                register_image(&mut outbox, source);
            }
            if encode::item(item).is_none() && !animation(item) {
                skipped(item);
            }
        }
        let mut ops = encode::batch(&batch);
        // Bound properties follow the styles just set.
        let animated = outbox.anim.outputs();
        if let Some(list) = ops.as_array_mut() {
            list.extend(animated);
            if !list.is_empty() {
                outbox.batches.push(ops);
            }
        }
    }

    fn request_frame(&self) {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).frame = true;
    }

    fn report_error(&self, message: &str) {
        log::error!("{message}");
        let mut outbox = self.0.lock().unwrap_or_else(|e| e.into_inner());
        outbox.errors.push(message.to_owned());
    }
}

/// Items the animation graph takes ([`anim::Anim`]).
fn animation(item: &nsh_core::MountItem) -> bool {
    use nsh_core::MountItem as M;
    matches!(
        item,
        M::Animation(_) | M::AnimationBindings { .. } | M::Gestures { .. } | M::StickyCells { .. }
    )
}

/// Logs each kind of mount item this platform does not show yet, once:
/// what an app uses that the Mini Program leaves out.
fn skipped(item: &nsh_core::MountItem) {
    use std::{collections::HashSet, sync::OnceLock};
    static SEEN: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();
    let debug = format!("{item:?}");
    let kind = debug
        .split(|c: char| !c.is_alphanumeric())
        .next()
        .unwrap_or_default()
        .to_owned();
    let mut seen = SEEN
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    if seen.insert(kind.clone()) {
        log::info!("not shown on this platform yet: MountItem::{kind}");
    }
}

/// What a pump leaves for the Mini Program to do.
#[derive(Debug, Default, PartialEq)]
pub struct Pumped {
    /// The operations of the commits it made, one array per commit.
    pub batches: Vec<Value>,
    /// Call [`Runtime::frame`] at the next display frame.
    pub frame: bool,
    /// Pump again in this many milliseconds (`None`: only on input).
    pub next: Option<f64>,
    /// Errors of the app to show.
    pub errors: Vec<String>,
    /// Newly referenced inline image payloads to register before applying
    /// [`Self::batches`].
    pub inline_images: Vec<InlineImage>,
    /// Inline image keys no longer referenced by the engine, to release after
    /// applying [`Self::batches`].
    pub released_images: Vec<String>,
}

/// One running app: the engine, its input and what it committed.
pub struct Runtime<M: Measure + 'static> {
    engine: LocalEngine<MiniProgramTextEngine<M>>,
    control: EngineControl,
    outbox: Arc<Mutex<Outbox>>,
    device: Device,
}

impl<M: Measure + 'static> Runtime<M> {
    /// Starts `root` with `ui_sets` (`nsh/base` and the app's) on `device`,
    /// measuring text with `measure`; `None` if the app could not start
    /// (the reason is in the log).
    pub fn start(root: Root, ui_sets: Vec<Registry>, device: Device, measure: M) -> Option<Self> {
        Self::start_app(
            App::Rust(root),
            ui_sets,
            device,
            measure,
            HostBackends::default(),
        )
    }

    /// Starts a TSX app (`App::Js`) backed by `nsh_engine::browser::register`.
    #[cfg(all(feature = "browser", target_arch = "wasm32"))]
    pub(crate) fn start_js(
        bundle: nsh_engine::Bundle,
        ui_sets: Vec<Registry>,
        device: Device,
        measure: M,
        backends: HostBackends,
    ) -> Option<Self> {
        Self::start_app(App::Js(bundle), ui_sets, device, measure, backends)
    }

    fn start_app(
        app: App,
        ui_sets: Vec<Registry>,
        device: Device,
        measure: M,
        backends: HostBackends,
    ) -> Option<Self> {
        let outbox = Arc::new(Mutex::new(Outbox::default()));
        let mut config = EngineConfig {
            viewport: Size::new(Points(device.width), Points(device.height)),
            environment: device.environment(),
            // NSH draws no header: the Mini Program's navigation bar is the
            // system's, and a page's `header` slot sits at its top.
            header_heights: nsh_core::NO_NATIVE_HEADER,
            ui_sets,
            ..EngineConfig::new(app)
        };
        backends.apply(&mut config);
        let engine = LocalEngine::start(
            config,
            MiniProgramTextEngine::new(measure),
            Sink(outbox.clone()),
        )?;
        let control = engine.control();
        Some(Runtime {
            engine,
            control,
            outbox,
            device,
        })
    }

    /// Runs what is due and returns what the commits made.
    pub fn pump(&mut self) -> Pumped {
        let deadline = self.engine.pump();
        let mut outbox = self.outbox.lock().unwrap_or_else(|e| e.into_inner());
        let finished = outbox.anim.finished();
        if !finished.is_empty() {
            self.control.animations_finished(finished);
        }
        let animating = outbox.anim.animating();
        let released_images = outbox
            .inline_images
            .prune()
            .into_iter()
            .map(|uri| uri.to_string())
            .collect();
        Pumped {
            batches: std::mem::take(&mut outbox.batches),
            frame: std::mem::take(&mut outbox.frame) || animating,
            next: deadline.map(|at| {
                at.saturating_duration_since(nsh_core::time::Instant::now())
                    .as_secs_f64()
                    * 1000.0
            }),
            errors: std::mem::take(&mut outbox.errors),
            inline_images: std::mem::take(&mut outbox.new_images),
            released_images,
        }
    }

    /// A display frame (asked for with [`Pumped::frame`]).
    pub fn frame(&mut self) -> Pumped {
        {
            let mut outbox = self.outbox.lock().unwrap_or_else(|e| e.into_inner());
            if outbox.anim.animating() {
                outbox.anim.tick();
                let ops = outbox.anim.outputs();
                if !ops.is_empty() {
                    outbox.batches.push(Value::Array(ops));
                }
            }
        }
        self.control.frame();
        self.pump()
    }

    /// The user's finger on view `id`: `kind` is `onPress`, `onPressIn`,
    /// `onPressOut` or `onLongPress` ([`EventKind::from_prop`]).
    pub fn event(&mut self, id: u32, kind: &str) -> Pumped {
        if let Some(kind) = EventKind::from_prop(kind) {
            self.control.dispatch_event(id, kind, EventPayload::None);
        } else {
            log::warn!("unknown event {kind}");
        }
        self.pump()
    }

    /// Input `id` reported `kind` (`onChangeText`, `onSubmitEditing`) with
    /// its whole `text`, after its `count`th edit by the user.
    pub fn text(&mut self, id: u32, kind: &str, text: String, count: u32) -> Pumped {
        match EventKind::from_prop(kind) {
            Some(kind) => self
                .control
                .dispatch_event(id, kind, EventPayload::Text { text, count }),
            None => log::warn!("unknown event {kind}"),
        }
        self.pump()
    }

    /// The interaction states of view `id` the core tracks
    /// ([`nsh_core::MountItem::TrackStates`], `nsh_core::tailwind::state`
    /// bits): pressed, focused.
    pub fn states(&mut self, id: u32, states: u16) -> Pumped {
        self.control.set_states(id, states);
        self.pump()
    }

    /// Scroll view `id` is at `(x, y)`.
    pub fn scroll(&mut self, id: u32, x: f32, y: f32) -> Pumped {
        let offset = point(Points(x), Points(y));
        {
            let mut outbox = self.outbox.lock().unwrap_or_else(|e| e.into_inner());
            if outbox.anim.scrolled(id, offset) {
                let ops = outbox.anim.outputs();
                if !ops.is_empty() {
                    outbox.batches.push(Value::Array(ops));
                }
            }
        }
        self.control.scroll(id, offset, 0);
        self.pump()
    }

    /// The page changed size or appearance.
    pub fn set_device(&mut self, device: Device) -> Pumped {
        self.device = device;
        self.control
            .resize(Size::new(Points(device.width), Points(device.height)));
        self.control.set_environment(self.device.environment());
        self.pump()
    }

    /// Updates viewport dimensions, appearance, and host OS while preserving
    /// safe-area, keyboard, locale, and lifecycle state.
    pub fn set_viewport(
        &mut self,
        width: f32,
        height: f32,
        pixel_ratio: f32,
        dark: bool,
        os: Os,
    ) -> Pumped {
        self.device.width = width;
        self.device.height = height;
        self.device.pixel_ratio = pixel_ratio;
        self.device.dark = dark;
        self.device.os = os;
        self.control
            .resize(Size::new(Points(width), Points(height)));
        self.control.set_environment(self.device.environment());
        self.pump()
    }

    /// Updates safe-area insets `[top, right, bottom, left]` in points.
    pub fn set_safe_area(&mut self, top: f32, right: f32, bottom: f32, left: f32) -> Pumped {
        self.device.safe_area = [top, right, bottom, left];
        self.control.set_environment(self.device.environment());
        self.pump()
    }

    /// Updates software keyboard height in points.
    pub fn set_keyboard_height(&mut self, height: f32) -> Pumped {
        self.device.keyboard_height = height.max(0.0);
        self.control.set_environment(self.device.environment());
        self.pump()
    }

    /// Updates application lifecycle state (`Active`, `Inactive`, `Background`).
    pub fn set_lifecycle(&mut self, lifecycle: Lifecycle) -> Pumped {
        self.device.lifecycle = lifecycle;
        self.control.set_environment(self.device.environment());
        self.pump()
    }

    /// Updates host locale from a BCP 47 tag (e.g. `"zh-CN"`, `"en-US"`).
    pub fn set_locale(&mut self, tag: &str) -> Pumped {
        if let Some(locale) = Locale::parse(tag) {
            self.device.locale = locale;
            self.control.set_environment(self.device.environment());
        }
        self.pump()
    }
}

/// Makes the runner a Mini Program's runtime of a Rust app: `$sets` are
/// its UI sets (`nsh/base` and the app's, a `Vec<Registry>`) and `$root`
/// its root (a [`Root`]), as NSH's generated crate `nsh_rust_app` gives
/// them:
///
/// ```ignore
/// nsh_platform_miniprogram::app!(nsh_rust_app::ui_sets(), nsh_rust_app::root());
/// ```
#[macro_export]
macro_rules! app {
    ($sets:expr, $root:expr) => {
        /// Registers the app (`nsh-mp.js` calls it before starting).
        #[cfg(target_arch = "wasm32")]
        #[unsafe(no_mangle)]
        pub extern "C" fn nsh_mp_init() {
            $crate::ffi::set_app(|| ($sets, $root));
        }
    };
}

/// Makes the runner a Mini Program's runtime of a TSX app (`feature = "browser"`),
/// anchoring both `nsh_mp_*` and `nsh_browser_*` exports.
///
/// Pass `parts = [...]` to link only the `nsh/base` parts the app imports (as
/// generated by `nsh-platform-miniprogram`), or no arguments to link the full
/// `nsh_base::registry()`:
///
/// ```ignore
/// nsh_platform_miniprogram::tsx_app!(parts = [core, overlays]);
/// ```
#[cfg(feature = "browser")]
#[macro_export]
macro_rules! tsx_app {
    () => {
        /// Registers the TSX app with the full `nsh/base` registry.
        #[cfg(target_arch = "wasm32")]
        #[unsafe(no_mangle)]
        pub extern "C" fn nsh_mp_init() {
            $crate::ffi::init_tsx($crate::nsh_base::registry);
        }
    };
    (parts = [$($part:ident),* $(,)?]) => {
        /// Registers the TSX app with only the pruned `nsh/base` parts.
        #[cfg(target_arch = "wasm32")]
        #[unsafe(no_mangle)]
        pub extern "C" fn nsh_mp_init() {
            $crate::ffi::init_tsx(|| {
                $crate::nsh_base::registry_of([
                    $($crate::nsh_base::parts::$part as $crate::nsh_base::parts::Part,)*
                ])
            });
        }
    };
}

#[cfg(test)]
mod tests {
    use nsh_core::prelude::*;

    use super::*;
    use crate::text::ApproxMeasure;

    #[component]
    fn Counter() -> impl IntoElement {
        let count = signal(0);
        view()
            .test_id("button")
            .bg(rgb(0x2563eb))
            .on_press(move || count.update(|n| *n += 1))
            .child(text(move || format!("Count {}", count.get())))
    }

    /// The text ops' runs, in order.
    fn texts(pumped: &Pumped) -> Vec<String> {
        pumped
            .batches
            .iter()
            .flat_map(|b| b.as_array().unwrap().clone())
            .filter(|op| op[0] == "t")
            .flat_map(|op| {
                op[2]["runs"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|l| l[0].as_str().unwrap().to_owned())
                    .collect::<Vec<_>>()
            })
            .collect()
    }

    #[test]
    fn an_app_renders_and_answers_presses() {
        let mut runtime = Runtime::start(
            Root::of::<Counter>(),
            Vec::new(),
            Device::default(),
            ApproxMeasure,
        )
        .unwrap();
        let first = runtime.pump();
        assert_eq!(texts(&first), ["Count 0"]);
        let ops: Vec<Value> = first
            .batches
            .iter()
            .flat_map(|b| b.as_array().unwrap().clone())
            .collect();
        // The button reports presses, and has its background.
        let button = ops
            .iter()
            .find(|op| op[0] == "e" && op[2].as_u64().unwrap() & 1 == 1)
            .map(|op| op[1].as_u64().unwrap() as u32)
            .expect("a view reporting presses");
        assert!(ops.iter().any(|op| op[0] == "s"
            && op[1] == button
            && op[2] == "background-color:rgb(37,99,235);"));
        let pressed = runtime.event(button, "onPress");
        assert_eq!(texts(&pressed), ["Count 1"]);
    }

    #[test]
    fn the_platform_reports_its_own_name() {
        let environment = Device::default().environment();
        assert_eq!(environment.platform_name(), "miniprogram");
        assert_eq!(environment.os, Os::Ios);
        assert!(!environment.desktop());
        let android = Device {
            os: Os::Android,
            safe_area: [44.0, 0.0, 34.0, 0.0],
            keyboard_height: 280.0,
            locale: Locale::parse("zh_CN").unwrap(),
            lifecycle: Lifecycle::Background,
            ..Device::default()
        }
        .environment();
        assert_eq!(android.os.name(), "android");
        assert_eq!(android.platform_name(), "miniprogram");
        assert!(!android.tab_bar);
        assert_eq!(android.clipboard_images, Some(false));
        assert_eq!(android.scheme_links, Some(false));
        assert!(!android.web_views);
        assert!(!android.shaders);
        assert_eq!(android.safe_area.top.0, 44.0);
        assert_eq!(android.safe_area.bottom.0, 34.0);
        assert_eq!(android.keyboard_height.0, 280.0);
        assert_eq!(android.locale.as_str(), "zh-CN");
        assert_eq!(android.lifecycle, Lifecycle::Background);
    }

    #[test]
    fn inline_images_register_deduplicate_and_prune() {
        const SVG_DATA_URI: &str = "data:image/svg+xml;base64,PHN2ZyB4bWxucz0iaHR0cDovL3d3dy53My5vcmcvMjAwMC9zdmciIHdpZHRoPSIxMCIgaGVpZ2h0PSIxMCIvPg==";
        const EXPECTED_SVG: &[u8] =
            br#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"/>"#;

        #[component]
        fn InlineGallery() -> impl IntoElement {
            let shown = signal(true);
            view()
                .on_press(move || shown.set(false))
                .child(dynamic(move || {
                    if shown.get() {
                        view()
                            .child(image(SVG_DATA_URI))
                            .child(image(SVG_DATA_URI))
                            .child(image(nsh_core::element::ImageSrc::rgba(
                                1,
                                1,
                                vec![255, 0, 0, 255],
                            )))
                    } else {
                        view()
                    }
                }))
        }

        let mut runtime = Runtime::start(
            Root::of::<InlineGallery>(),
            Vec::new(),
            Device::default(),
            ApproxMeasure,
        )
        .unwrap();
        let first = runtime.pump();
        assert_eq!(
            first.inline_images.len(),
            2,
            "duplicate data URI must register once alongside RGBA image"
        );
        let svg_img = first
            .inline_images
            .iter()
            .find(|img| img.mime == "image/svg+xml")
            .expect("inline SVG image");
        assert!(
            svg_img.uri.starts_with("data:image/svg+xml;nsh-key="),
            "unexpected inline key: {}",
            svg_img.uri
        );
        assert_eq!(svg_img.extension(), "svg");
        assert_eq!(svg_img.bytes.as_slice(), EXPECTED_SVG);
        assert_eq!(svg_img.data_uri(), SVG_DATA_URI);

        let rgba_img = first
            .inline_images
            .iter()
            .find(|img| img.mime == "image/png")
            .expect("inline RGBA PNG image");
        assert!(
            rgba_img.uri.starts_with("data:image/png;nsh-key="),
            "unexpected RGBA key: {}",
            rgba_img.uri
        );
        assert_eq!(rgba_img.extension(), "png");
        assert!(rgba_img.bytes.starts_with(b"\x89PNG\r\n\x1a\n"));
        assert!(rgba_img.data_uri().starts_with("data:image/png;base64,"));
        assert!(first.released_images.is_empty());

        let ops: Vec<Value> = first
            .batches
            .iter()
            .flat_map(|b| b.as_array().unwrap().clone())
            .collect();
        let im_ops: Vec<&Value> = ops.iter().filter(|op| op[0] == "im").collect();
        assert_eq!(im_ops.len(), 3);
        assert_eq!(
            im_ops
                .iter()
                .filter(|op| op[2].as_str() == Some(svg_img.uri.as_str()))
                .count(),
            2
        );
        assert_eq!(
            im_ops
                .iter()
                .filter(|op| op[2].as_str() == Some(rgba_img.uri.as_str()))
                .count(),
            1
        );

        let button = ops
            .iter()
            .find(|op| op[0] == "e" && op[2].as_u64().unwrap() & 1 == 1)
            .map(|op| op[1].as_u64().unwrap() as u32)
            .expect("pressable root");
        let after = runtime.event(button, "onPress");
        assert!(after.inline_images.is_empty());
        assert_eq!(after.released_images.len(), 2);
        assert!(after.released_images.contains(&svg_img.uri));
        assert!(after.released_images.contains(&rgba_img.uri));

        // Sniff fallbacks when URI carries no MIME type.
        assert_eq!(
            resolve_inline_mime("data:;nsh-key=0", EXPECTED_SVG),
            "image/svg+xml"
        );
        assert_eq!(
            resolve_inline_mime("data:;nsh-key=0", &rgba_img.bytes),
            "image/png"
        );
    }
}

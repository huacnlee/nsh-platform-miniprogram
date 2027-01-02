//! The WebAssembly module's interface with `runtime/nsh-mp.js`, the mini
//! program's side. Strings cross as a pointer and a length into this
//! module's memory (UTF-8); JS copies them before a call returns.
//!
//! Exports: `nsh_mp_alloc` / `nsh_mp_free` (memory for strings JS passes),
//! `nsh_mp_init` (the runner's [`crate::app!`] or [`crate::tsx_app!`]),
//! `nsh_mp_start`, `nsh_mp_stop`, `nsh_mp_pump`, `nsh_mp_frame`,
//! `nsh_mp_event`, `nsh_mp_text`, `nsh_mp_states`, `nsh_mp_scroll`,
//! `nsh_mp_device`, `nsh_mp_safe_area`, `nsh_mp_keyboard`, `nsh_mp_lifecycle`,
//! `nsh_mp_locale`, plus `nsh_mp_host_reply`, `nsh_mp_audio_event`,
//! `nsh_mp_url_parse`, `nsh_mp_url_set`, and `nsh_browser_*` under feature
//! `browser`. After each, what the engine made arrives through the imports:
//! `submit` per commit, `request_frame`, `schedule` (the next pump, in ms;
//! -1 for none) and `report_error`.
//!
//! Imports, module `nsh_mp`: those, `measure_text`, `log`, `image_uri`,
//! `image_mount`, `release_image`, plus host capability hooks under feature
//! `browser`. NSH's core asks for three more,
//! module `nsh`: `now_ms` (a monotonic clock in ms), `date_now_ms`
//! (`Date.now()`), and `local_offset` (seconds east of UTC). Under feature
//! `browser`, `nsh_browser.value` crosses the host-JS value channel.

use std::cell::RefCell;

use nsh_core::{
    element::{Registry, Root},
    platform::{Lifecycle, Os},
};

use crate::{Device, Pumped, Runtime, text::Measure};

#[link(wasm_import_module = "nsh_mp")]
unsafe extern "C" {
    #[link_name = "submit"]
    fn js_submit(json: *const u8, len: usize);
    #[link_name = "request_frame"]
    fn js_request_frame();
    #[link_name = "schedule"]
    fn js_schedule(delay_ms: f64);
    #[link_name = "report_error"]
    fn js_report_error(message: *const u8, len: usize);
    #[link_name = "measure_text"]
    fn js_measure_text(font: *const u8, font_len: usize, text: *const u8, text_len: usize) -> f64;
    #[link_name = "log"]
    fn js_log(level: u32, message: *const u8, len: usize);
    #[link_name = "image_uri"]
    fn js_image_uri(uri: *const u8, uri_len: usize, src: *const u8, src_len: usize);
    #[link_name = "image_mount"]
    fn js_image_mount(
        uri: *const u8,
        uri_len: usize,
        ext: *const u8,
        ext_len: usize,
        data: *const u8,
        data_len: usize,
    ) -> u32;
    #[link_name = "release_image"]
    fn js_release_image(uri: *const u8, uri_len: usize);
}

#[cfg(feature = "browser")]
#[link(wasm_import_module = "nsh_mp")]
unsafe extern "C" {
    #[link_name = "request_pump"]
    fn js_request_pump();
    #[link_name = "storage_load"]
    fn js_storage_load(prefix: *const u8, len: usize) -> i32;
    #[link_name = "storage_set"]
    fn js_storage_set(
        prefix: *const u8,
        prefix_len: usize,
        key: *const u8,
        key_len: usize,
        value: *const u8,
        value_len: usize,
    ) -> i32;
    #[link_name = "storage_remove"]
    fn js_storage_remove(
        prefix: *const u8,
        prefix_len: usize,
        key: *const u8,
        key_len: usize,
    ) -> i32;
    #[link_name = "storage_clear"]
    fn js_storage_clear(prefix: *const u8, prefix_len: usize) -> i32;
    #[link_name = "clipboard_get"]
    fn js_clipboard_get() -> i32;
    #[link_name = "clipboard_set"]
    fn js_clipboard_set(text: *const u8, len: usize, present: u32);
    #[link_name = "pick_media"]
    fn js_pick_media(request_id: u32, limit: u32);
    #[link_name = "audio_cmd"]
    fn js_audio_cmd(json: *const u8, len: usize);
}

/// Measures with the logic layer's canvas (`measure_text`).
struct HostMeasure;

impl Measure for HostMeasure {
    fn width(&self, font: &str, text: &str) -> f32 {
        measure_text(font, text)
    }
}

pub(crate) fn measure_text(font: &str, text: &str) -> f32 {
    // SAFETY: both ranges are live strings JS only reads during the call.
    unsafe { js_measure_text(font.as_ptr(), font.len(), text.as_ptr(), text.len()) as f32 }
}

type MakeApp = Box<dyn Fn() -> (Vec<Registry>, Root)>;
#[cfg(feature = "browser")]
type MakeBase = Box<dyn Fn() -> Registry>;

thread_local! {
    static APP: RefCell<Option<MakeApp>> = RefCell::new(None);
    #[cfg(feature = "browser")]
    static TSX_BASE: RefCell<Option<MakeBase>> = RefCell::new(None);
    static RUNTIME: RefCell<Option<Runtime<HostMeasure>>> = const { RefCell::new(None) };
    #[cfg(feature = "browser")]
    static SYNC_REPLY: RefCell<Option<String>> = const { RefCell::new(None) };
}

/// The OS `nsh-mp.js` passes: 0 iOS, 1 Android, 2 macOS, 3 Windows,
/// 4 Linux (`osCode` there).
pub(crate) fn os_of(code: u32) -> Os {
    match code {
        1 => Os::Android,
        2 => Os::MacOs,
        3 => Os::Windows,
        4 => Os::Linux,
        _ => Os::Ios,
    }
}

fn lifecycle_of(code: u32) -> Lifecycle {
    match code {
        1 => Lifecycle::Inactive,
        2 => Lifecycle::Background,
        _ => Lifecycle::Active,
    }
}

/// Sets the app [`nsh_mp_start`] starts ([`crate::app!`]).
pub fn set_app(make: impl Fn() -> (Vec<Registry>, Root) + 'static) {
    APP.with(|a| *a.borrow_mut() = Some(Box::new(make)));
}

/// Initializes logging, stores the pruned `nsh/base` registry factory, and
/// anchors `nsh_browser_*` exports for TSX runners ([`crate::tsx_app!`]).
#[cfg(feature = "browser")]
#[doc(hidden)]
pub fn init_tsx(make_base: impl Fn() -> Registry + 'static) {
    init_logging();
    TSX_BASE.with(|slot| *slot.borrow_mut() = Some(Box::new(make_base)));
    crate::browser::ensure_linked();
}

/// Builds the `nsh/base` registry configured by [`init_tsx`] (empty base
/// registry when uninitialized so unused parts are never pulled in).
#[cfg(feature = "browser")]
pub(crate) fn base_registry() -> Registry {
    TSX_BASE.with(|slot| {
        slot.borrow()
            .as_ref()
            .map_or_else(|| nsh_base::registry_of([]), |make| make())
    })
}

struct Logger;

impl log::Log for Logger {
    fn enabled(&self, metadata: &log::Metadata<'_>) -> bool {
        metadata.level() <= log::Level::Info
    }

    fn log(&self, record: &log::Record<'_>) {
        if !self.enabled(record.metadata()) {
            return;
        }
        let message = format!("[{}] {}", record.target(), record.args());
        // SAFETY: a live string JS only reads during the call.
        unsafe { js_log(record.level() as u32, message.as_ptr(), message.len()) };
    }

    fn flush(&self) {}
}

static LOGGER: Logger = Logger;

pub(crate) fn report_error(message: &str) {
    // SAFETY: a live string JS only reads during the call.
    unsafe { js_report_error(message.as_ptr(), message.len()) };
}

#[cfg(feature = "browser")]
pub(crate) fn request_pump() {
    // SAFETY: a host function without pointer arguments.
    unsafe { js_request_pump() };
}

#[cfg(feature = "browser")]
fn take_sync_reply() -> Option<String> {
    SYNC_REPLY.with(|slot| slot.borrow_mut().take())
}

#[cfg(feature = "browser")]
pub(crate) fn storage_load(prefix: &str) -> Result<String, String> {
    SYNC_REPLY.with(|slot| *slot.borrow_mut() = None);
    // SAFETY: live UTF-8 slice read synchronously by JS.
    let ok = unsafe { js_storage_load(prefix.as_ptr(), prefix.len()) };
    let reply = take_sync_reply().unwrap_or_default();
    if ok != 0 { Ok(reply) } else { Err(reply) }
}

#[cfg(feature = "browser")]
pub(crate) fn storage_set(prefix: &str, key: &str, value: &str) -> Result<(), String> {
    SYNC_REPLY.with(|slot| *slot.borrow_mut() = None);
    // SAFETY: live UTF-8 slices read synchronously by JS.
    let ok = unsafe {
        js_storage_set(
            prefix.as_ptr(),
            prefix.len(),
            key.as_ptr(),
            key.len(),
            value.as_ptr(),
            value.len(),
        )
    };
    if ok != 0 {
        Ok(())
    } else {
        Err(take_sync_reply().unwrap_or_else(|| "storage write failed".into()))
    }
}

#[cfg(feature = "browser")]
pub(crate) fn storage_remove(prefix: &str, key: &str) -> Result<(), String> {
    SYNC_REPLY.with(|slot| *slot.borrow_mut() = None);
    // SAFETY: live UTF-8 slices read synchronously by JS.
    let ok = unsafe { js_storage_remove(prefix.as_ptr(), prefix.len(), key.as_ptr(), key.len()) };
    if ok != 0 {
        Ok(())
    } else {
        Err(take_sync_reply().unwrap_or_else(|| "storage remove failed".into()))
    }
}

#[cfg(feature = "browser")]
pub(crate) fn storage_clear(prefix: &str) -> Result<(), String> {
    SYNC_REPLY.with(|slot| *slot.borrow_mut() = None);
    // SAFETY: live UTF-8 slice read synchronously by JS.
    let ok = unsafe { js_storage_clear(prefix.as_ptr(), prefix.len()) };
    if ok != 0 {
        Ok(())
    } else {
        Err(take_sync_reply().unwrap_or_else(|| "storage clear failed".into()))
    }
}

#[cfg(feature = "browser")]
pub(crate) fn clipboard_get() -> Option<String> {
    SYNC_REPLY.with(|slot| *slot.borrow_mut() = None);
    // SAFETY: synchronous host query.
    let ok = unsafe { js_clipboard_get() };
    if ok != 0 { take_sync_reply() } else { None }
}

#[cfg(feature = "browser")]
pub(crate) fn clipboard_set(text: Option<&str>) {
    match text {
        // SAFETY: live UTF-8 slice read synchronously by JS.
        Some(t) => unsafe { js_clipboard_set(t.as_ptr(), t.len(), 1) },
        None => unsafe { js_clipboard_set(std::ptr::null(), 0, 0) },
    }
}

#[cfg(feature = "browser")]
pub(crate) fn pick_media(request_id: u32, limit: u32) {
    // SAFETY: primitive integer arguments.
    unsafe { js_pick_media(request_id, limit) };
}

#[cfg(feature = "browser")]
pub(crate) fn audio_cmd(json: &str) {
    // SAFETY: live UTF-8 slice read synchronously by JS.
    unsafe { js_audio_cmd(json.as_ptr(), json.len()) };
}

/// Starts a TSX app (`App::Js`) via `nsh_engine::browser`.
#[cfg(feature = "browser")]
pub(crate) fn start_browser(
    bundle: nsh_engine::Bundle,
    app_id: Option<&str>,
    device: Device,
) -> Result<(), String> {
    init_logging();
    let ui_sets = vec![base_registry()];
    let backends = crate::host_backends::wasm::backends(app_id);
    let runtime = Runtime::start_js(bundle, ui_sets, device, HostMeasure, backends)
        .ok_or_else(|| "browser engine failed to start".to_owned())?;
    RUNTIME.with(|r| *r.borrow_mut() = Some(runtime));
    with_runtime(Runtime::pump);
    Ok(())
}

/// Raw byte threshold below which inline images are encoded directly as
/// `data:<mime>;base64,...` URIs; larger payloads try host-native mounting
/// (`wx.createBufferURL` for raster images or `USER_DATA_PATH/nsh-img/` files)
/// first so `setData` stays well under WeChat's 1 MB transfer cap, falling back
/// to a `data:` URI when host mounting is unavailable.
const INLINE_DATA_URI_LIMIT: usize = 64 * 1024;

/// Hands what a pump made to JS.
fn deliver(pumped: Pumped) {
    // Register inline images before submitting batches that reference them.
    for img in pumped.inline_images {
        let mounted = img.bytes.len() > INLINE_DATA_URI_LIMIT && {
            let ext = img.extension();
            // SAFETY: live UTF-8 and byte slices JS copies during the call.
            unsafe {
                js_image_mount(
                    img.uri.as_ptr(),
                    img.uri.len(),
                    ext.as_ptr(),
                    ext.len(),
                    img.bytes.as_ptr(),
                    img.bytes.len(),
                ) != 0
            }
        };
        if !mounted {
            let src = img.data_uri();
            // SAFETY: live UTF-8 slices JS reads during the call.
            unsafe { js_image_uri(img.uri.as_ptr(), img.uri.len(), src.as_ptr(), src.len()) };
        }
    }
    for batch in pumped.batches {
        let json = batch.to_string();
        // SAFETY: a live string JS only reads during the call.
        unsafe { js_submit(json.as_ptr(), json.len()) };
    }
    // Release pruned inline images after batches drop their last view reference.
    for uri in pumped.released_images {
        // SAFETY: live UTF-8 slice JS only reads during the call.
        unsafe { js_release_image(uri.as_ptr(), uri.len()) };
    }
    for error in pumped.errors {
        report_error(&error);
    }
    if pumped.frame {
        // SAFETY: a host function without arguments.
        unsafe { js_request_frame() };
    }
    // SAFETY: a host function taking a number.
    unsafe { js_schedule(pumped.next.unwrap_or(-1.0)) };
}

fn with_runtime(f: impl FnOnce(&mut Runtime<HostMeasure>) -> Pumped) {
    let pumped = RUNTIME.with(|r| r.borrow_mut().as_mut().map(f));
    if let Some(pumped) = pumped {
        deliver(pumped);
    }
}

/// `len` bytes of memory for a string JS passes in.
#[unsafe(no_mangle)]
pub extern "C" fn nsh_mp_alloc(len: usize) -> *mut u8 {
    let mut buffer = Vec::<u8>::with_capacity(len.max(1));
    let ptr = buffer.as_mut_ptr();
    std::mem::forget(buffer);
    ptr
}

/// Frees memory from [`nsh_mp_alloc`].
///
/// # Safety
///
/// `ptr` came from `nsh_mp_alloc(len)` and is not used again.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nsh_mp_free(ptr: *mut u8, len: usize) {
    // SAFETY: guaranteed by the caller.
    drop(unsafe { Vec::from_raw_parts(ptr, 0, len.max(1)) });
}

pub(crate) fn init_logging() {
    static INIT: std::sync::Once = std::sync::Once::new();
    INIT.call_once(|| {
        let _ = log::set_logger(&LOGGER);
        log::set_max_level(log::LevelFilter::Info);
        std::panic::set_hook(Box::new(|info| {
            report_error(&format!("nsh panicked: {info}"))
        }));
    });
}

/// Starts the app on a page `width` × `height` px; 1 if it started.
#[unsafe(no_mangle)]
pub extern "C" fn nsh_mp_start(
    width: f32,
    height: f32,
    pixel_ratio: f32,
    dark: u32,
    os: u32,
) -> u32 {
    init_logging();
    let Some((sets, root)) = APP.with(|a| a.borrow().as_ref().map(|make| make())) else {
        report_error("this module has no app: its runner calls `nsh_platform_miniprogram::app!`");
        return 0;
    };
    let device = Device {
        width,
        height,
        pixel_ratio,
        dark: dark != 0,
        os: os_of(os),
        ..Device::default()
    };
    let Some(runtime) = Runtime::start(root, sets, device, HostMeasure) else {
        return 0;
    };
    RUNTIME.with(|r| *r.borrow_mut() = Some(runtime));
    with_runtime(Runtime::pump);
    1
}

/// Stops and drops the running engine instance.
#[unsafe(no_mangle)]
pub extern "C" fn nsh_mp_stop() {
    RUNTIME.with(|r| *r.borrow_mut() = None);
}

/// Runs what is due (at the time `schedule` asked for, or after input JS
/// handled itself).
#[unsafe(no_mangle)]
pub extern "C" fn nsh_mp_pump() {
    with_runtime(Runtime::pump);
}

/// A display frame (after `request_frame`).
#[unsafe(no_mangle)]
pub extern "C" fn nsh_mp_frame() {
    with_runtime(Runtime::frame);
}

/// An event on view `id`, named by its prop (`onPress`).
///
/// # Safety
///
/// `name..name + len` is memory from [`nsh_mp_alloc`] holding UTF-8.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nsh_mp_event(id: u32, name: *const u8, len: usize) {
    // SAFETY: guaranteed by the caller.
    let bytes = unsafe { std::slice::from_raw_parts(name, len) };
    let name = String::from_utf8_lossy(bytes).into_owned();
    with_runtime(|r| r.event(id, &name));
}

/// Input `id` reported event `name` with its whole text, after the user's
/// `count`th edit.
///
/// # Safety
///
/// Both strings are memory from [`nsh_mp_alloc`] holding UTF-8.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nsh_mp_text(
    id: u32,
    name: *const u8,
    name_len: usize,
    text: *const u8,
    text_len: usize,
    count: u32,
) {
    // SAFETY: guaranteed by the caller.
    let (name, text) = unsafe {
        (
            std::slice::from_raw_parts(name, name_len),
            std::slice::from_raw_parts(text, text_len),
        )
    };
    let name = String::from_utf8_lossy(name).into_owned();
    let text = String::from_utf8_lossy(text).into_owned();
    with_runtime(|r| r.text(id, &name, text, count));
}

/// View `id` shows interaction `states` (`nsh_core::tailwind::state`).
#[unsafe(no_mangle)]
pub extern "C" fn nsh_mp_states(id: u32, states: u32) {
    with_runtime(|r| r.states(id, states as u16));
}

/// Scroll view `id` scrolled to `(x, y)`.
#[unsafe(no_mangle)]
pub extern "C" fn nsh_mp_scroll(id: u32, x: f32, y: f32) {
    with_runtime(|r| r.scroll(id, x, y));
}

/// The page's size or appearance changed.
#[unsafe(no_mangle)]
pub extern "C" fn nsh_mp_device(width: f32, height: f32, pixel_ratio: f32, dark: u32, os: u32) {
    with_runtime(|r| r.set_viewport(width, height, pixel_ratio, dark != 0, os_of(os)));
}

/// Updates safe-area insets in points.
#[unsafe(no_mangle)]
pub extern "C" fn nsh_mp_safe_area(top: f32, right: f32, bottom: f32, left: f32) {
    with_runtime(|r| r.set_safe_area(top, right, bottom, left));
}

/// Updates software keyboard height in points.
#[unsafe(no_mangle)]
pub extern "C" fn nsh_mp_keyboard(height: f32) {
    with_runtime(|r| r.set_keyboard_height(height));
}

/// Updates lifecycle state (`0` active, `1` inactive, `2` background).
#[unsafe(no_mangle)]
pub extern "C" fn nsh_mp_lifecycle(state: u32) {
    with_runtime(|r| r.set_lifecycle(lifecycle_of(state)));
}

/// Updates the host BCP 47 locale tag.
///
/// # Safety
///
/// `ptr..ptr + len` is memory from [`nsh_mp_alloc`] holding UTF-8.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nsh_mp_locale(ptr: *const u8, len: usize) {
    // SAFETY: guaranteed by the caller.
    let bytes = unsafe { std::slice::from_raw_parts(ptr, len) };
    let tag = String::from_utf8_lossy(bytes).into_owned();
    with_runtime(|r| r.set_locale(&tag));
}

/// Supplies either a synchronous host reply (`id == 0`) or settles an async
/// host capability call (`id > 0`, e.g. media picker).
///
/// # Safety
///
/// `ptr..ptr + len` is memory from [`nsh_mp_alloc`] holding UTF-8.
#[cfg(feature = "browser")]
#[doc(hidden)]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nsh_mp_host_reply(id: u32, ok: u32, ptr: *const u8, len: usize) {
    // SAFETY: guaranteed by the caller.
    let bytes = unsafe { std::slice::from_raw_parts(ptr, len) };
    let payload = String::from_utf8_lossy(bytes).into_owned();
    if id == 0 {
        SYNC_REPLY.with(|slot| *slot.borrow_mut() = Some(payload));
        return;
    }
    crate::host_backends::wasm::resolve_pick(id, ok != 0, &payload);
    with_runtime(Runtime::pump);
}

/// Delivers an audio player event from WeChat `InnerAudioContext`.
///
/// # Safety
///
/// `ptr..ptr + len` is memory from [`nsh_mp_alloc`] holding UTF-8.
#[cfg(feature = "browser")]
#[doc(hidden)]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nsh_mp_audio_event(id: u32, ptr: *const u8, len: usize) {
    // SAFETY: guaranteed by the caller.
    let bytes = unsafe { std::slice::from_raw_parts(ptr, len) };
    let payload = String::from_utf8_lossy(bytes).into_owned();
    crate::host_backends::wasm::deliver_audio_event(id, &payload);
    with_runtime(Runtime::pump);
}

/// Parses a URL using Rust's WHATWG `url` crate for `runtime/nsh/polyfills.js`.
///
/// Writes `[status_byte, utf8_bytes...]` into `out..out + out_len` when it fits
/// (`status_byte == 0` for a JSON URL component object, `1` for an error
/// message) and returns the total required byte length.
///
/// # Safety
///
/// `input..input + input_len`, optional `base..base + base_len`, and
/// `out..out + out_len` must be valid buffers in linear memory.
#[cfg(feature = "browser")]
#[doc(hidden)]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nsh_mp_url_parse(
    input: *const u8,
    input_len: usize,
    base: *const u8,
    base_len: usize,
    has_base: u32,
    out: *mut u8,
    out_len: usize,
) -> usize {
    let input_str = if input_len == 0 {
        ""
    } else {
        // SAFETY: guaranteed by the caller.
        let bytes = unsafe { std::slice::from_raw_parts(input, input_len) };
        match std::str::from_utf8(bytes) {
            Ok(s) => s,
            Err(_) => return write_url_reply(1, b"Invalid UTF-8 URL", out, out_len),
        }
    };
    let base_str = if has_base == 0 {
        None
    } else if base_len == 0 {
        Some("")
    } else {
        // SAFETY: guaranteed by the caller.
        let bytes = unsafe { std::slice::from_raw_parts(base, base_len) };
        match std::str::from_utf8(bytes) {
            Ok(s) => Some(s),
            Err(_) => return write_url_reply(1, b"Invalid UTF-8 base URL", out, out_len),
        }
    };
    match crate::url_parse::parse_url_json(input_str, base_str) {
        Ok(json) => write_url_reply(0, json.as_bytes(), out, out_len),
        Err(err) => write_url_reply(1, err.as_bytes(), out, out_len),
    }
}

/// Mutates a single WHATWG URL component on `href` using Rust's `url::Url`
/// typed setters for `runtime/nsh/polyfills.js`.
///
/// Writes `[status_byte, utf8_bytes...]` into `out..out + out_len` when it fits
/// (`status_byte == 0` for a JSON URL component object, `1` for an error
/// message) and returns the total required byte length.
///
/// # Safety
///
/// `href..href + href_len`, `field..field + field_len`,
/// `value..value + value_len`, and `out..out + out_len` must be valid buffers
/// in linear memory.
#[cfg(feature = "browser")]
#[doc(hidden)]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nsh_mp_url_set(
    href: *const u8,
    href_len: usize,
    field: *const u8,
    field_len: usize,
    value: *const u8,
    value_len: usize,
    out: *mut u8,
    out_len: usize,
) -> usize {
    let read_utf8 = |ptr: *const u8, len: usize| -> Result<&str, ()> {
        if len == 0 {
            return Ok("");
        }
        // SAFETY: guaranteed by the caller.
        let bytes = unsafe { std::slice::from_raw_parts(ptr, len) };
        std::str::from_utf8(bytes).map_err(|_| ())
    };
    let (Ok(href_str), Ok(field_str), Ok(value_str)) = (
        read_utf8(href, href_len),
        read_utf8(field, field_len),
        read_utf8(value, value_len),
    ) else {
        return write_url_reply(1, b"Invalid UTF-8 URL input", out, out_len);
    };
    match crate::url_parse::set_url_part_json(href_str, field_str, value_str) {
        Ok(json) => write_url_reply(0, json.as_bytes(), out, out_len),
        Err(err) => write_url_reply(1, err.as_bytes(), out, out_len),
    }
}

#[cfg(feature = "browser")]
fn write_url_reply(status: u8, payload: &[u8], out: *mut u8, out_len: usize) -> usize {
    let total = payload.len().saturating_add(1);
    if total <= out_len && !out.is_null() {
        // SAFETY: `out..out + out_len` is valid for `total <= out_len` bytes.
        unsafe {
            *out = status;
            std::ptr::copy_nonoverlapping(payload.as_ptr(), out.add(1), payload.len());
        }
    }
    total
}

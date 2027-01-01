//! NSH host service backends (`StorageBackend`, `ClipboardBackend`,
//! `PickerBackend`, `AudioBackend`) wired to WeChat Mini Program APIs.

use std::sync::Arc;

use nsh_core::{
    audio::AudioBackend, clipboard::ClipboardBackend, picker::PickerBackend,
    storage::StorageBackend,
};
use nsh_engine::EngineConfig;

/// Optional host capability backends attached to [`EngineConfig`].
#[derive(Default)]
pub(crate) struct HostBackends {
    /// Persistent key-value storage (`wx.getStorageSync` / `wx.setStorageSync`).
    pub(crate) storage: Option<Arc<dyn StorageBackend>>,
    /// Clipboard access (`wx.setClipboardData` and session-cached text).
    pub(crate) clipboard: Option<Arc<dyn ClipboardBackend>>,
    /// Image/media picker (`wx.chooseMedia`).
    pub(crate) picker: Option<Arc<dyn PickerBackend>>,
    /// Audio playback (`wx.createInnerAudioContext`).
    pub(crate) audio: Option<Arc<dyn AudioBackend>>,
}

impl HostBackends {
    /// Installs configured backends into `config`.
    pub(crate) fn apply(self, config: &mut EngineConfig) {
        if self.storage.is_some() {
            config.storage = self.storage;
        }
        if self.clipboard.is_some() {
            config.clipboard = self.clipboard;
        }
        if self.picker.is_some() {
            config.picker = self.picker;
        }
        if self.audio.is_some() {
            config.audio = self.audio;
        }
    }
}

/// Parses a JSON array of `{ name, mime, ptr, len }` picked-file descriptors
/// and takes ownership of EVERY allocated `(ptr, len)` buffer via `take_buffer`.
///
/// Buffers are always reclaimed — even for malformed items, `ok == false`, or
/// cancelled requests — so linear WASM memory never leaks. Duplicate non-zero
/// pointers are ignored to prevent double-frees on malformed payloads.
#[cfg(any(test, all(feature = "browser", target_arch = "wasm32")))]
pub(crate) fn parse_picked_files(
    ok: bool,
    payload: &str,
    mut take_buffer: impl FnMut(usize, usize) -> Vec<u8>,
) -> Vec<nsh_core::picker::PickedFile> {
    use std::collections::HashSet;

    use nsh_core::{image::ImageData, picker::PickedFile};
    use serde_json::Value;

    let Ok(Value::Array(items)) = serde_json::from_str::<Value>(payload) else {
        return Vec::new();
    };
    let mut seen_ptrs = HashSet::new();
    let mut files = Vec::new();
    for item in items {
        let ptr = item
            .get("ptr")
            .and_then(Value::as_u64)
            .and_then(|v| usize::try_from(v).ok())
            .unwrap_or(0);
        let len = item
            .get("len")
            .and_then(Value::as_u64)
            .and_then(|v| usize::try_from(v).ok())
            .unwrap_or(0);
        let bytes = if ptr != 0 && seen_ptrs.insert(ptr) {
            take_buffer(ptr, len)
        } else {
            Vec::new()
        };
        if !ok {
            drop(bytes);
            continue;
        }
        let Some(name) = item.get("name").and_then(Value::as_str) else {
            drop(bytes);
            continue;
        };
        let Some(mime) = item.get("mime").and_then(Value::as_str) else {
            drop(bytes);
            continue;
        };
        files.push(PickedFile::new(
            name.to_owned(),
            mime.to_owned(),
            ImageData::from(bytes),
        ));
    }
    files
}

#[cfg(all(feature = "browser", target_arch = "wasm32"))]
pub(crate) mod wasm {
    use std::{
        cell::RefCell,
        collections::{BTreeMap, HashMap},
        future::Future,
        pin::Pin,
        sync::{Arc, Mutex},
        task::{Context, Poll, Waker},
        time::Duration,
    };

    use nsh_core::{
        audio::{AudioBackend, AudioCommand, AudioError, AudioEvent, AudioSink},
        clipboard::ClipboardBackend,
        picker::{PickFuture, PickRequest, PickedFile, PickerBackend},
        storage::{StorageBackend, StorageChange},
    };
    use serde_json::Value;

    use crate::ffi;

    use super::{HostBackends, parse_picked_files};

    /// Builds WeChat-backed host capability implementations for `wasm32`.
    pub(crate) fn backends(app_id: Option<&str>) -> HostBackends {
        let prefix = nsh_engine::local_storage_prefix(app_id, "miniprogram");
        HostBackends {
            storage: Some(Arc::new(MpStorage { prefix })),
            clipboard: Some(Arc::new(MpClipboard)),
            picker: Some(Arc::new(MpPicker)),
            audio: Some(Arc::new(MpAudio)),
        }
    }

    struct MpStorage {
        prefix: String,
    }

    impl StorageBackend for MpStorage {
        fn load(&self) -> Result<BTreeMap<String, String>, String> {
            let reply = ffi::storage_load(&self.prefix)?;
            let value: Value = serde_json::from_str(&reply).map_err(|e| e.to_string())?;
            let Some(obj) = value.as_object() else {
                return Ok(BTreeMap::new());
            };
            Ok(obj
                .iter()
                .filter_map(|(k, v)| v.as_str().map(|s| (k.clone(), s.to_owned())))
                .collect())
        }

        fn write(&self, change: StorageChange) -> Result<(), String> {
            match change {
                StorageChange::Set(key, value) => ffi::storage_set(&self.prefix, &key, &value),
                StorageChange::Remove(key) => ffi::storage_remove(&self.prefix, &key),
                StorageChange::Clear => ffi::storage_clear(&self.prefix),
            }
        }
    }

    struct MpClipboard;

    impl ClipboardBackend for MpClipboard {
        fn text(&self) -> Option<String> {
            ffi::clipboard_get()
        }

        fn set_text(&self, text: Option<String>) {
            ffi::clipboard_set(text.as_deref());
        }
    }

    struct PendingPick {
        result: Option<Vec<PickedFile>>,
        waker: Option<Waker>,
    }

    struct PickOnce(Arc<Mutex<PendingPick>>);

    impl Future for PickOnce {
        type Output = Vec<PickedFile>;

        fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
            let mut state = self.0.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(files) = state.result.take() {
                return Poll::Ready(files);
            }
            state.waker = Some(cx.waker().clone());
            Poll::Pending
        }
    }

    thread_local! {
        static NEXT_REQ: RefCell<u32> = const { RefCell::new(1) };
        static PENDING_PICKS: RefCell<HashMap<u32, Arc<Mutex<PendingPick>>>> = RefCell::new(HashMap::new());
        static AUDIO_SINKS: RefCell<HashMap<u32, AudioSink>> = RefCell::new(HashMap::new());
    }

    fn reclaim_wasm_buffer(ptr: usize, len: usize) -> Vec<u8> {
        if ptr == 0 {
            return Vec::new();
        }
        if len == 0 {
            // SAFETY: `ptr` came from `nsh_mp_alloc(0)`, which allocates capacity 1.
            unsafe { ffi::nsh_mp_free(ptr as *mut u8, 0) };
            return Vec::new();
        }
        // SAFETY: `ptr` came from `nsh_mp_alloc(len)` (a forgotten `Vec<u8>`
        // with exact capacity `len.max(1) == len`), and JS initialized `len`
        // bytes before transferring ownership to Rust.
        unsafe { Vec::from_raw_parts(ptr as *mut u8, len, len) }
    }

    /// Resolves an asynchronous picker reply sent from JS (`nsh_mp_host_reply`).
    pub(crate) fn resolve_pick(id: u32, ok: bool, payload: &str) {
        let slot = PENDING_PICKS.with(|map| map.borrow_mut().remove(&id));
        // Always parse and reclaim every `(ptr, len)` allocation, even when
        // `ok` is false or the request slot is already gone.
        let files = parse_picked_files(ok && slot.is_some(), payload, reclaim_wasm_buffer);
        let Some(slot) = slot else {
            return;
        };
        let waker = {
            let mut state = slot.lock().unwrap_or_else(|e| e.into_inner());
            state.result = Some(files);
            state.waker.take()
        };
        if let Some(waker) = waker {
            waker.wake();
        }
    }

    struct MpPicker;

    impl PickerBackend for MpPicker {
        fn pick_images(&self, request: PickRequest) -> PickFuture {
            let id = NEXT_REQ.with(|next| {
                let mut value = next.borrow_mut();
                let id = *value;
                *value = value.wrapping_add(1).max(1);
                id
            });
            let slot = Arc::new(Mutex::new(PendingPick {
                result: None,
                waker: None,
            }));
            PENDING_PICKS.with(|map| map.borrow_mut().insert(id, slot.clone()));
            ffi::pick_media(id, request.limit);
            Box::pin(PickOnce(slot))
        }
    }

    struct MpAudio;

    impl AudioBackend for MpAudio {
        fn available(&self) -> bool {
            true
        }

        fn command(&self, command: AudioCommand, events: &AudioSink) {
            let id = command.id();
            if command.ends() {
                AUDIO_SINKS.with(|sinks| sinks.borrow_mut().remove(&id));
            } else {
                AUDIO_SINKS.with(|sinks| {
                    sinks.borrow_mut().insert(id, events.clone());
                });
            }
            let payload = match command {
                AudioCommand::Open { id, src, settings } => serde_json::json!({
                    "op": "open",
                    "id": id,
                    "src": src,
                    "volume": settings.volume,
                    "rate": settings.rate,
                    "looped": settings.looped,
                }),
                AudioCommand::Preload { id } => serde_json::json!({ "op": "preload", "id": id }),
                AudioCommand::Resume { id } => serde_json::json!({ "op": "resume", "id": id }),
                AudioCommand::Pause { id } => serde_json::json!({ "op": "pause", "id": id }),
                AudioCommand::Seek { id, position } => serde_json::json!({
                    "op": "seek",
                    "id": id,
                    "positionMs": position.as_millis() as u64,
                }),
                AudioCommand::Set { id, settings } => serde_json::json!({
                    "op": "set",
                    "id": id,
                    "volume": settings.volume,
                    "rate": settings.rate,
                    "looped": settings.looped,
                }),
                AudioCommand::Close { id } => serde_json::json!({ "op": "close", "id": id }),
                AudioCommand::Load { .. } | AudioCommand::LoadUrl { .. } => {
                    events.send(AudioEvent::Failed {
                        error: AudioError::NotSupported,
                        message: "one-shot Sound decoding is not supported on Mini Program"
                            .to_owned(),
                    });
                    return;
                }
                AudioCommand::Play { id, .. }
                | AudioCommand::Stop { id }
                | AudioCommand::Unload { id } => {
                    serde_json::json!({ "op": "stop", "id": id })
                }
                _ => return,
            };
            ffi::audio_cmd(&payload.to_string());
        }
    }

    /// Delivers an audio player lifecycle event reported by WeChat's `InnerAudioContext`.
    pub(crate) fn deliver_audio_event(id: u32, payload: &str) {
        let Ok(raw) = serde_json::from_str::<Value>(payload) else {
            return;
        };
        let Some(kind) = raw.get("kind").and_then(Value::as_str) else {
            return;
        };
        let duration_ms = raw.get("duration_ms").and_then(Value::as_u64);
        let position_ms = raw.get("position_ms").and_then(Value::as_u64);
        let sink = AUDIO_SINKS.with(|sinks| sinks.borrow().get(&id).cloned());
        let Some(sink) = sink else {
            return;
        };
        let event = match kind {
            "load" => AudioEvent::Load {
                duration: duration_ms.map(Duration::from_millis),
            },
            "playing" => AudioEvent::Playing,
            "paused" => AudioEvent::Paused,
            "ended" => AudioEvent::Ended,
            "time" => AudioEvent::Progress {
                position: Duration::from_millis(position_ms.unwrap_or(0)),
                duration: duration_ms.map(Duration::from_millis),
            },
            _ => AudioEvent::Failed {
                error: AudioError::Decode,
                message: "Mini Program audio playback error".to_owned(),
            },
        };
        sink.send(event);
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use serde_json::json;

    use super::*;

    struct Arena {
        live: HashMap<usize, Vec<u8>>,
        next: usize,
        freed: usize,
    }

    impl Arena {
        fn new() -> Self {
            Self {
                live: HashMap::new(),
                next: 1024,
                freed: 0,
            }
        }

        fn alloc(&mut self, data: &[u8]) -> (usize, usize) {
            let ptr = self.next;
            self.next += data.len().max(1) + 16;
            self.live.insert(ptr, data.to_vec());
            (ptr, data.len())
        }

        fn take(&mut self, ptr: usize, len: usize) -> Vec<u8> {
            let data = self
                .live
                .remove(&ptr)
                .expect("unexpected or double-freed buffer pointer");
            assert_eq!(data.len(), len);
            self.freed += 1;
            data
        }
    }

    #[test]
    fn binary_picker_round_trip_and_zero_leak_cleanup() {
        let mut arena = Arena::new();
        let png = [0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a, 42];
        let jpg = [0xff, 0xd8, 0xff, 0xe0, 0x00, 0x10];
        let (p1, l1) = arena.alloc(&png);
        let (p2, l2) = arena.alloc(&jpg);
        let payload = json!([
            { "name": "a.png", "mime": "image/png", "ptr": p1, "len": l1 },
            { "name": "b.jpg", "mime": "image/jpeg", "ptr": p2, "len": l2 },
            { "name": "empty.jpg", "mime": "image/jpeg", "ptr": 0, "len": 0 },
        ])
        .to_string();

        let files = parse_picked_files(true, &payload, |ptr, len| arena.take(ptr, len));
        assert_eq!(files.len(), 3);
        assert_eq!(files[0].name, "a.png");
        assert_eq!(files[0].mime, "image/png");
        assert_eq!(files[0].data.bytes(), &png);
        assert_eq!(files[0].len, png.len() as u64);
        assert_eq!(files[1].name, "b.jpg");
        assert_eq!(files[1].data.bytes(), &jpg);
        assert_eq!(files[2].name, "empty.jpg");
        assert!(files[2].data.is_empty());
        assert!(arena.live.is_empty(), "all buffers must be reclaimed");
        assert_eq!(arena.freed, 2);
    }

    #[test]
    fn malformed_and_failed_picker_replies_free_every_buffer_once() {
        let mut arena = Arena::new();
        let (p_bad_name, l_bad_name) = arena.alloc(&[1, 2, 3, 4]);
        let (p_bad_mime, l_bad_mime) = arena.alloc(&[5, 6]);
        let (p_ok, l_ok) = arena.alloc(&[7, 8, 9]);
        // Includes missing `name`, missing `mime`, and a duplicate pointer.
        let malformed = json!([
            { "mime": "image/png", "ptr": p_bad_name, "len": l_bad_name },
            { "name": "no-mime.png", "ptr": p_bad_mime, "len": l_bad_mime },
            { "name": "dup.png", "mime": "image/png", "ptr": p_bad_name, "len": l_bad_name },
            { "name": "ok.png", "mime": "image/png", "ptr": p_ok, "len": l_ok },
        ])
        .to_string();

        let files = parse_picked_files(true, &malformed, |ptr, len| arena.take(ptr, len));
        assert_eq!(files.len(), 2);
        assert_eq!(files[0].name, "dup.png");
        assert!(files[0].data.is_empty());
        assert_eq!(files[1].name, "ok.png");
        assert_eq!(files[1].data.bytes(), &[7, 8, 9]);
        assert!(arena.live.is_empty());
        assert_eq!(arena.freed, 3);

        // `ok == false` still reclaims every allocated buffer.
        let (p_fail, l_fail) = arena.alloc(&[10, 20, 30]);
        let failed = json!([
            { "name": "cancelled.png", "mime": "image/png", "ptr": p_fail, "len": l_fail }
        ])
        .to_string();
        let none = parse_picked_files(false, &failed, |ptr, len| arena.take(ptr, len));
        assert!(none.is_empty());
        assert!(arena.live.is_empty());
        assert_eq!(arena.freed, 4);
    }
}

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
pub struct HostBackends {
    /// Persistent key-value storage (`wx.getStorageSync` / `wx.setStorageSync`).
    pub storage: Option<Arc<dyn StorageBackend>>,
    /// Clipboard access (`wx.setClipboardData` and cached text).
    pub clipboard: Option<Arc<dyn ClipboardBackend>>,
    /// Image/media picker (`wx.chooseMedia`).
    pub picker: Option<Arc<dyn PickerBackend>>,
    /// Audio playback (`wx.createInnerAudioContext`).
    pub audio: Option<Arc<dyn AudioBackend>>,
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
        image::ImageData,
        picker::{PickFuture, PickRequest, PickedFile, PickerBackend},
        storage::{StorageBackend, StorageChange},
    };
    use serde_json::Value;

    use crate::ffi;

    use super::HostBackends;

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

    fn parse_picked_file(item: &Value) -> Option<PickedFile> {
        let name = item.get("name")?.as_str()?.to_owned();
        let mime = item.get("mime")?.as_str()?.to_owned();
        let bytes: Vec<u8> = item
            .get("bytes")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(|v| v.as_u64().and_then(|n| u8::try_from(n).ok()))
                    .collect()
            })
            .unwrap_or_default();
        let mut file = PickedFile::new(name, mime, ImageData::from(bytes));
        let len = item.get("len").and_then(Value::as_u64).unwrap_or(0);
        if len > 0 && file.len == 0 {
            file.len = len;
        }
        Some(file)
    }

    /// Resolves an asynchronous picker reply sent from JS (`nsh_mp_host_reply`).
    pub(crate) fn resolve_pick(id: u32, ok: bool, payload: &str) {
        let Some(slot) = PENDING_PICKS.with(|map| map.borrow_mut().remove(&id)) else {
            return;
        };
        let files = if ok {
            serde_json::from_str::<Value>(payload)
                .ok()
                .and_then(|v| v.as_array().cloned())
                .map(|items| items.iter().filter_map(parse_picked_file).collect())
                .unwrap_or_default()
        } else {
            Vec::new()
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

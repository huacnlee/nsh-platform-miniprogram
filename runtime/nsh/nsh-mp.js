// WeChat Mini Program logic-layer host for `nsh-platform-miniprogram`.
// Supports both Rust-root apps (`App::Rust`) and TSX apps (`App::Js` via
// `nsh-engine/browser`, `browser-host.js`, and static CommonJS facades).

'use strict'

const {
  utf8Decode,
  utf8Encode,
  bindWasmUrlParser,
  unbindWasmUrlParser,
} = require('./polyfills.js')
const { Tree, ROOT_ID, STATE_PRESSED, STATE_FOCUSED, isCssMaskSafeUrl } = require('./tree.js')
const canvases = require('./canvas.js')

/** Default Rust-root WASM path when no generated `nsh/mode.js` overrides it. */
const WASM_PATH = '/nsh/app.wasm.br'

const OS_CODES = { ios: 0, android: 1, macos: 2, windows: 3, linux: 4 }
const LIFECYCLE_CODES = { active: 0, inactive: 1, background: 2 }

/**
 * Maximum local image size (64 KiB) inlined into a CSS `mask-image: url(data:...)`.
 * Keeps `setData` payloads well under WeChat's 1 MB transfer limit; larger files
 * fall back cleanly to an untinted `<image>`.
 */
const MASK_DATA_URI_LIMIT = 64 * 1024
/** Base64 length of 64 KiB (`ceil(65536 / 3) * 4`). */
const MASK_MAX_BASE64_LEN = 87384

/** Supported image extensions for local CSS mask `data:` URIs. */
const MASK_MIME_BY_EXT = {
  svg: 'image/svg+xml',
  png: 'image/png',
  jpg: 'image/jpeg',
  jpeg: 'image/jpeg',
  gif: 'image/gif',
  webp: 'image/webp',
  bmp: 'image/bmp',
  avif: 'image/avif',
}

function stripQueryAndHash(src) {
  const cut = src.search(/[?#]/)
  return cut < 0 ? src : src.slice(0, cut)
}

function maskMimeOf(filePath) {
  const slash = Math.max(filePath.lastIndexOf('/'), filePath.lastIndexOf('\\'))
  const base = slash < 0 ? filePath : filePath.slice(slash + 1)
  const dot = base.lastIndexOf('.')
  if (dot <= 0) return null
  const ext = base.slice(dot + 1).toLowerCase()
  return Object.prototype.hasOwnProperty.call(MASK_MIME_BY_EXT, ext)
    ? MASK_MIME_BY_EXT[ext]
    : null
}

/**
 * Reads a packaged or sandboxed local image via WeChat's `FileSystemManager`
 * into a `data:<mime>;base64,...` URI, or returns `null` when the extension is
 * unsupported, the file exceeds 64 KiB, or reading fails.
 */
function readMaskDataUriFromFs(fs, src) {
  if (!fs || typeof fs.readFileSync !== 'function' || typeof src !== 'string' || !src) {
    return null
  }
  const filePath = stripQueryAndHash(src)
  const mime = maskMimeOf(filePath)
  if (!mime) return null
  const candidates = [filePath]
  if (filePath.startsWith('/')) {
    const trimmed = filePath.replace(/^\/+/, '')
    if (trimmed) candidates.push(trimmed)
  } else if (!/^[a-z][a-z0-9+.-]*:/i.test(filePath)) {
    const cleaned = filePath.replace(/^\.\//, '')
    if (cleaned && cleaned !== filePath) candidates.push(cleaned)
    if (cleaned) candidates.push(`/${cleaned}`)
  }
  for (const candidate of candidates) {
    if (typeof fs.statSync === 'function') {
      try {
        const st = fs.statSync(candidate)
        if (st && typeof st.isDirectory === 'function' && st.isDirectory()) return null
        if (st && typeof st.size === 'number' && st.size > MASK_DATA_URI_LIMIT) return null
      } catch {}
    }
    let base64
    try {
      base64 = fs.readFileSync(candidate, 'base64')
    } catch {
      continue
    }
    if (typeof base64 !== 'string' || base64.length === 0) return null
    if (base64.length > MASK_MAX_BASE64_LEN) return null
    const padding = base64.endsWith('==') ? 2 : base64.endsWith('=') ? 1 : 0
    if ((base64.length * 3) / 4 - padding > MASK_DATA_URI_LIMIT) return null
    return `data:${mime};base64,${base64}`
  }
  return null
}

/**
 * Resolves image sources for CSS `mask-image: url(...)` and caches local
 * `data:` URI conversions for the lifetime of one app session.
 */
function createMaskUriResolver(host) {
  const cache = new Map()
  return {
    resolve(src) {
      if (typeof src !== 'string' || !src) return null
      if (isCssMaskSafeUrl(src)) return src
      if (cache.has(src)) return cache.get(src)
      let resolved = null
      if (host && typeof host.readMaskDataUri === 'function') {
        try {
          const value = host.readMaskDataUri(src)
          if (typeof value === 'string' && isCssMaskSafeUrl(value)) resolved = value
        } catch {
          resolved = null
        }
      }
      cache.set(src, resolved)
      return resolved
    },
    clear() {
      cache.clear()
    },
    get size() {
      return cache.size
    },
  }
}

/** Maps `wx.getDeviceInfo()` platform/system into NSH's OS name. */
function osOf(platform = '', system = '') {
  const name = platform === 'devtools' ? system.split(' ')[0].toLowerCase() : platform
  if (name === 'android' || name === 'ohos') return 'android'
  if (name === 'mac' || name === 'macos') return 'macos'
  if (name === 'windows') return 'windows'
  if (name === 'linux') return 'linux'
  return 'ios'
}

/** Seconds east of UTC of local time at `ms` (NSH's `local_offset`). */
function localOffset(ms) {
  return -new Date(ms).getTimezoneOffset() * 60
}

/** Reads the build-generated `nsh/mode.js` descriptor when present. */
function defaultMode() {
  try {
    return require('./mode.js')
  } catch {
    return { mode: 'rust', wasmPath: WASM_PATH }
  }
}

/**
 * Computes safe-area insets `[top, right, bottom, left]` in page coordinates
 * from `wx.getWindowInfo()`.
 *
 * WeChat reports `safeArea` in screen coordinates while the page starts at
 * `screenTop` (below the native navigation bar, or `screenHeight - windowHeight`
 * when `screenTop` is omitted).
 */
function safeAreaOf(info) {
  if (!info || !info.safeArea) return [0, 0, 0, 0]
  const sa = info.safeArea
  const w = info.windowWidth || 0
  const h = info.windowHeight || 0
  const offset =
    typeof info.screenTop === 'number'
      ? info.screenTop
      : Math.max(0, (info.screenHeight || h) - h)
  const top = sa.top != null ? sa.top : offset
  const bottom = sa.bottom != null ? sa.bottom : offset + h
  const left = sa.left != null ? sa.left : 0
  const right = sa.right != null ? sa.right : w
  return [
    Math.max(0, top - offset),
    Math.max(0, w - right),
    Math.max(0, offset + h - bottom),
    Math.max(0, left),
  ]
}

/** Normalizes WeChat language tags (e.g. `zh_CN`) to BCP 47 (`zh-CN`). */
function normalizeLocale(lang) {
  if (!lang || typeof lang !== 'string') return 'en-US'
  return lang.replace(/_/g, '-')
}

/** Normalizes binary payloads (`ArrayBuffer` / typed array) into a `Uint8Array`. */
function toUint8Array(value) {
  if (!value) return new Uint8Array(0)
  if (value instanceof Uint8Array) return value
  if (ArrayBuffer.isView(value)) {
    return new Uint8Array(value.buffer, value.byteOffset, value.byteLength)
  }
  if (value instanceof ArrayBuffer) return new Uint8Array(value)
  return new Uint8Array(0)
}

/**
 * Copies picked media buffers directly into WASM linear memory (`nsh_mp_alloc`)
 * and returns JSON-only metadata `{ name, mime, ptr, len }` plus the allocation
 * list for rollback if delivery fails before ownership crosses to Rust.
 */
function encodePickedFiles(files, rawExports) {
  const allocated = []
  const meta = []
  try {
    for (const item of files || []) {
      const bytes = toUint8Array(item && item.bytes)
      let ptr = 0
      const len = bytes.byteLength
      if (len > 0) {
        ptr = rawExports.nsh_mp_alloc(len) >>> 0
        allocated.push([ptr, len])
        new Uint8Array(rawExports.memory.buffer, ptr, len).set(bytes)
      }
      meta.push({
        name: (item && item.name) || 'image.jpg',
        mime: (item && item.mime) || 'image/jpeg',
        ptr,
        len,
      })
    }
    return { meta, allocated }
  } catch (error) {
    for (const [ptr, len] of allocated) rawExports.nsh_mp_free(ptr, len)
    throw error
  }
}

/** WeChat Mini Program host adapter (`wx.*` + `WXWebAssembly`). */
function wxHost() {
  /* global wx, WXWebAssembly */
  const canvas = wx.createOffscreenCanvas({ type: '2d', width: 1, height: 1 })
  const context = canvas.getContext('2d')
  const started = Date.now()
  let lastClipboard = null
  const audioPlayers = new Map()

  return {
    instantiate: (path, imports) => WXWebAssembly.instantiate(path, imports),
    measure(font, text) {
      context.font = font
      return context.measureText(text).width
    },
    device() {
      const info = wx.getWindowInfo()
      const base = wx.getAppBaseInfo ? wx.getAppBaseInfo() : {}
      const device = wx.getDeviceInfo ? wx.getDeviceInfo() : {}
      return {
        width: info.windowWidth,
        height: info.windowHeight,
        pixelRatio: info.pixelRatio,
        dark: base.theme === 'dark',
        os: osOf(device.platform, device.system),
        safeArea: safeAreaOf(info),
        locale: normalizeLocale(base.language),
      }
    },
    onThemeChange: (f) => {
      if (!wx.onThemeChange) return () => {}
      wx.onThemeChange(f)
      return () => wx.offThemeChange && wx.offThemeChange(f)
    },
    onResize: (f) => {
      if (!wx.onWindowResize) return () => {}
      wx.onWindowResize(f)
      return () => wx.offWindowResize && wx.offWindowResize(f)
    },
    onKeyboardHeightChange: (f) => {
      if (!wx.onKeyboardHeightChange) return () => {}
      const listener = (res) => f((res && res.height) || 0)
      wx.onKeyboardHeightChange(listener)
      return () => wx.offKeyboardHeightChange && wx.offKeyboardHeightChange(listener)
    },
    storageLoad(prefix) {
      const info = wx.getStorageInfoSync()
      const out = {}
      const keys = (info && info.keys) || []
      for (const full of keys) {
        if (full.startsWith(prefix)) {
          const val = wx.getStorageSync(full)
          if (typeof val === 'string') out[full.slice(prefix.length)] = val
        }
      }
      return out
    },
    storageSet(prefix, key, value) {
      wx.setStorageSync(prefix + key, value)
    },
    storageRemove(prefix, key) {
      wx.removeStorageSync(prefix + key)
    },
    storageClear(prefix) {
      const info = wx.getStorageInfoSync()
      const keys = (info && info.keys) || []
      for (const full of keys) {
        if (full.startsWith(prefix)) wx.removeStorageSync(full)
      }
    },
    // `wx.getClipboardData` is asynchronous and prompts a WeChat system toast,
    // so synchronous reads return the last text written through this session.
    clipboardGet() {
      return lastClipboard
    },
    clipboardSet(text) {
      lastClipboard = text
      if (wx.setClipboardData) {
        wx.setClipboardData({ data: text == null ? '' : String(text) })
      }
    },
    pickMedia(limit, done) {
      if (!wx.chooseMedia) {
        done(false, [])
        return
      }
      wx.chooseMedia({
        count: Math.max(1, Math.min(9, limit || 1)),
        mediaType: ['image'],
        success(res) {
          const fs = wx.getFileSystemManager ? wx.getFileSystemManager() : null
          const files = []
          for (const item of (res && res.tempFiles) || []) {
            let bytes = new Uint8Array(0)
            if (fs && item.tempFilePath) {
              try {
                bytes = toUint8Array(fs.readFileSync(item.tempFilePath))
              } catch {
                bytes = new Uint8Array(0)
              }
            }
            const name = (item.tempFilePath || 'image.jpg').split('/').pop() || 'image.jpg'
            files.push({
              name,
              mime: name.toLowerCase().endsWith('.png') ? 'image/png' : 'image/jpeg',
              bytes,
            })
          }
          done(true, files)
        },
        fail() {
          done(false, [])
        },
      })
    },
    audioCmd(cmd, emit) {
      if (!wx.createInnerAudioContext) return
      const id = cmd.id
      if (cmd.op === 'open') {
        const old = audioPlayers.get(id)
        if (old) old.destroy()
        const ctx = wx.createInnerAudioContext()
        ctx.src = cmd.src || ''
        if (typeof cmd.volume === 'number') ctx.volume = cmd.volume
        if (typeof cmd.rate === 'number') ctx.playbackRate = cmd.rate
        ctx.loop = !!cmd.looped
        ctx.onCanplay(() => emit(id, { kind: 'load', duration_ms: Math.round((ctx.duration || 0) * 1000) }))
        ctx.onPlay(() => emit(id, { kind: 'playing' }))
        ctx.onPause(() => emit(id, { kind: 'paused' }))
        ctx.onEnded(() => emit(id, { kind: 'ended' }))
        ctx.onTimeUpdate(() =>
          emit(id, { kind: 'time', position_ms: Math.round((ctx.currentTime || 0) * 1000) }),
        )
        ctx.onError(() => emit(id, { kind: 'error' }))
        audioPlayers.set(id, ctx)
        return
      }
      const ctx = audioPlayers.get(id)
      if (!ctx) return
      if (cmd.op === 'resume') ctx.play()
      else if (cmd.op === 'pause') ctx.pause()
      else if (cmd.op === 'stop') ctx.stop()
      else if (cmd.op === 'seek') ctx.seek((cmd.positionMs || 0) / 1000)
      else if (cmd.op === 'set') {
        if (typeof cmd.volume === 'number') ctx.volume = cmd.volume
        if (typeof cmd.rate === 'number') ctx.playbackRate = cmd.rate
        ctx.loop = !!cmd.looped
      } else if (cmd.op === 'close') {
        ctx.destroy()
        audioPlayers.delete(id)
      }
    },
    now: () => Date.now() - started,
    setTimeout: (f, ms) => setTimeout(f, ms),
    clearTimeout: (t) => clearTimeout(t),
    navigateTo: (url) => new Promise((resolve) => wx.navigateTo({ url, complete: resolve })),
    navigateBack: (delta) => new Promise((resolve) => wx.navigateBack({ delta, complete: resolve })),
    setTitle: (title) => wx.setNavigationBarTitle({ title }),
    readMaskDataUri(src) {
      if (isCssMaskSafeUrl(src)) return src
      const fs = wx.getFileSystemManager ? wx.getFileSystemManager() : null
      return readMaskDataUriFromFs(fs, src)
    },
    offscreenCanvas: (() => {
      let offscreen = null
      return () =>
        offscreen || (offscreen = wx.createOffscreenCanvas({ type: '2d', width: 1, height: 1 }))
    })(),
    error: (message) => console.error(message),
    log: (level, message) => (level <= 2 ? console.warn(message) : console.log(message)),
  }
}

/**
 * Starts the NSH app in `page`; resolves to the running app controller.
 *
 * `modeConfig` defaults to generated `nsh/mode.js` (or Rust mode when absent).
 */
async function start(page, host = wxHost(), path = null, modeConfig = null) {
  const mode = modeConfig || defaultMode()
  const isTsx = mode.mode === 'tsx'
  const wasmPath = path || mode.wasmPath || WASM_PATH

  const maskResolver = createMaskUriResolver(host)
  const tree = new Tree({ resolveMask: (src) => maskResolver.resolve(src) })
  let rawExports = null
  let exports = null
  let browserHost = null
  let browserSession = null
  let pumpTimer = null
  let pumpQueued = false
  let frameTimer = null
  let stopped = false

  const ratio = host.device().pixelRatio || 2
  let flushQueued = false
  const afterLayoutCallbacks = []
  const pages = new Map([[ROOT_ID, page]])
  const opened = []
  const leaving = new Set()
  const dismissed = new Set()
  let navigating = Promise.resolve()

  const top = () => pages.get(opened.length ? opened[opened.length - 1] : ROOT_ID)
  const showOverlays = (target) => {
    if (target) target.setData({ ov: target === page ? tree.modals : tree.overlays() })
  }
  const syncPages = () => {
    const all = tree.pages()
    const live = new Set(all)
    for (const id of dismissed) if (!live.has(id)) dismissed.delete(id)
    const want = all.filter((id) => !dismissed.has(id))
    let common = 0
    while (common < opened.length && common < want.length && opened[common] === want[common]) {
      common++
    }
    const back = opened.length - common
    if (back > 0) {
      const gone = opened.splice(common, back)
      for (const id of gone) leaving.add(id)
      navigating = navigating.then(() => host.navigateBack(back))
    }
    for (const id of want.slice(common)) {
      opened.push(id)
      navigating = navigating.then(() => host.navigateTo(`/pages/index/index?screen=${id}`))
    }
  }
  const flush = () => {
    flushQueued = false
    if (stopped) return
    const { pages: changes, overlays, titles } = tree.take()
    for (const [id, data] of changes) {
      const target = pages.get(id)
      if (target && Object.keys(data).length > 0) target.setData(data)
    }
    if (overlays) showOverlays(top())
    const topId = opened.length ? opened[opened.length - 1] : null
    for (const [id, title] of titles) {
      if (id === topId || (topId == null && !tree.isPage(id))) host.setTitle(title)
    }
    syncPages()
    while (afterLayoutCallbacks.length > 0) {
      const fn = afterLayoutCallbacks.shift()
      try {
        fn()
      } catch (error) {
        host.error(String(error))
      }
    }
  }
  const queueFlush = () => {
    if (!flushQueued) {
      flushQueued = true
      Promise.resolve().then(flush)
    }
  }
  const apply = (ops) => {
    tree.add(ops)
    if (tree.redraw.size > 0) {
      canvases.render(tree, tree.redraw, ratio, host.offscreenCanvas, (id, url) =>
        tree.update(id, 'cv', url),
      )
      tree.redraw.clear()
    }
    queueFlush()
  }
  const requestPump = () => {
    if (pumpQueued || stopped) return
    pumpQueued = true
    Promise.resolve().then(() => {
      pumpQueued = false
      if (!stopped && exports && exports.nsh_mp_pump) exports.nsh_mp_pump()
    })
  }

  const read = (ptr, len) => utf8Decode(new Uint8Array(rawExports.memory.buffer, ptr >>> 0, len >>> 0))
  const withString = (text, f) => {
    const bytes = utf8Encode(text)
    const ptr = rawExports.nsh_mp_alloc(bytes.length)
    new Uint8Array(rawExports.memory.buffer, ptr >>> 0, bytes.length).set(bytes)
    try {
      return f(ptr, bytes.length)
    } finally {
      rawExports.nsh_mp_free(ptr, bytes.length)
    }
  }
  const deliverSyncReply = (text) => {
    withString(text, (ptr, len) => rawExports.nsh_mp_host_reply(0, 1, ptr, len))
  }

  if (isTsx) {
    const mod = mode.createBrowserHost ? mode.createBrowserHost() : require('./browser-host.js')
    browserHost = mod.createBrowserHost({
      requestPump,
      reportError: (msg) => host.error(msg),
      afterLayout: (fn) => {
        afterLayoutCallbacks.push(fn)
        queueFlush()
      },
    })
  }

  const imports = {
    nsh: {
      now_ms: () => host.now(),
      date_now_ms: () => Date.now(),
      local_offset: localOffset,
    },
    nsh_mp: {
      submit(ptr, len) {
        apply(JSON.parse(read(ptr, len)))
      },
      request_frame() {
        if (frameTimer != null || stopped) return
        frameTimer = host.setTimeout(() => {
          frameTimer = null
          if (!stopped) exports.nsh_mp_frame()
        }, 16)
      },
      schedule(ms) {
        if (pumpTimer != null) host.clearTimeout(pumpTimer)
        pumpTimer = null
        if (ms < 0 || stopped) return
        pumpTimer = host.setTimeout(() => {
          pumpTimer = null
          if (!stopped) exports.nsh_mp_pump()
        }, Math.max(0, Math.ceil(ms)))
      },
      report_error: (ptr, len) => host.error(read(ptr, len)),
      measure_text: (fp, fl, tp, tl) => host.measure(read(fp, fl), read(tp, tl)),
      log: (level, ptr, len) => host.log(level, read(ptr, len)),
      request_pump: () => requestPump(),
      storage_load(ptr, len) {
        try {
          const data = host.storageLoad ? host.storageLoad(read(ptr, len)) : {}
          deliverSyncReply(JSON.stringify(data || {}))
          return 1
        } catch (error) {
          deliverSyncReply(String(error))
          return 0
        }
      },
      storage_set(pp, pl, kp, kl, vp, vl) {
        try {
          if (host.storageSet) host.storageSet(read(pp, pl), read(kp, kl), read(vp, vl))
          return 1
        } catch (error) {
          deliverSyncReply(String(error))
          return 0
        }
      },
      storage_remove(pp, pl, kp, kl) {
        try {
          if (host.storageRemove) host.storageRemove(read(pp, pl), read(kp, kl))
          return 1
        } catch (error) {
          deliverSyncReply(String(error))
          return 0
        }
      },
      storage_clear(pp, pl) {
        try {
          if (host.storageClear) host.storageClear(read(pp, pl))
          return 1
        } catch (error) {
          deliverSyncReply(String(error))
          return 0
        }
      },
      clipboard_get() {
        const text = host.clipboardGet ? host.clipboardGet() : null
        if (text == null) return 0
        deliverSyncReply(String(text))
        return 1
      },
      clipboard_set(ptr, len, present) {
        if (host.clipboardSet) host.clipboardSet(present ? read(ptr, len) : null)
      },
      pick_media(requestId, limit) {
        if (!host.pickMedia) {
          if (!stopped && exports && exports.nsh_mp_host_reply) {
            withString('[]', (p, l) => exports.nsh_mp_host_reply(requestId, 0, p, l))
          }
          return
        }
        host.pickMedia(limit, (ok, files) => {
          if (stopped || !exports || !exports.nsh_mp_host_reply) return
          if (!ok || !Array.isArray(files) || files.length === 0) {
            withString('[]', (p, l) => exports.nsh_mp_host_reply(requestId, ok ? 1 : 0, p, l))
            return
          }
          let encoded
          try {
            encoded = encodePickedFiles(files, rawExports)
          } catch (error) {
            host.error(String(error))
            withString('[]', (p, l) => exports.nsh_mp_host_reply(requestId, 0, p, l))
            return
          }
          let delivered = false
          try {
            withString(JSON.stringify(encoded.meta), (p, l) => {
              delivered = true
              exports.nsh_mp_host_reply(requestId, 1, p, l)
            })
          } catch (error) {
            if (!delivered) {
              for (const [ptr, len] of encoded.allocated) rawExports.nsh_mp_free(ptr, len)
              delivered = true
            }
            host.error(String(error))
            try {
              withString('[]', (p, l) => exports.nsh_mp_host_reply(requestId, 0, p, l))
            } catch {}
          } finally {
            if (!delivered) {
              for (const [ptr, len] of encoded.allocated) rawExports.nsh_mp_free(ptr, len)
            }
          }
        })
      },
      audio_cmd(ptr, len) {
        if (!host.audioCmd) return
        let cmd
        try {
          cmd = JSON.parse(read(ptr, len))
        } catch {
          return
        }
        host.audioCmd(cmd, (id, event) => {
          if (stopped || !exports || !exports.nsh_mp_audio_event) return
          withString(JSON.stringify(event), (p, l) => exports.nsh_mp_audio_event(id, p, l))
        })
      },
    },
    nsh_browser: browserHost
      ? browserHost.imports
      : {
          value() {
            throw new Error('nsh_browser.value called in Rust-root mode')
          },
        },
  }

  const deviceArgs = () => {
    const d = host.device()
    return [d.width, d.height, d.pixelRatio, d.dark ? 1 : 0, OS_CODES[d.os] || 0]
  }

  // Preload TSX subpackages (`pkg-nsh-wasm`, `pkg-app`, optional `pkg-i18n`) in
  // parallel before instantiating WebAssembly or executing `pkg-app/bundle.js`.
  let i18nData = null
  if (isTsx) {
    const tasks = []
    if (typeof mode.loadWasmPkg === 'function') tasks.push(Promise.resolve(mode.loadWasmPkg()))
    if (typeof mode.preloadApp === 'function') tasks.push(Promise.resolve(mode.preloadApp()))
    if (typeof mode.loadI18n === 'function') {
      tasks.push(
        Promise.resolve(mode.loadI18n()).then((data) => {
          i18nData = data
        }),
      )
    }
    if (tasks.length > 0) await Promise.all(tasks)
  }

  const result = await host.instantiate(wasmPath, imports)
  rawExports = (result.instance || result).exports
  exports = browserHost ? browserHost.bind(rawExports) : rawExports

  if (exports.nsh_mp_init) exports.nsh_mp_init()
  bindWasmUrlParser(rawExports)

  const syncInitialExtras = () => {
    const d = host.device()
    if (d.safeArea && exports.nsh_mp_safe_area) {
      exports.nsh_mp_safe_area(d.safeArea[0], d.safeArea[1], d.safeArea[2], d.safeArea[3])
    }
    if (d.locale && exports.nsh_mp_locale) {
      withString(d.locale, (p, l) => exports.nsh_mp_locale(p, l))
    }
  }

  if (isTsx) {
    browserSession = await browserHost.start(rawExports, exports, deviceArgs(), {
      appId: mode.appId || '',
      capabilities: mode.capabilities || '',
      i18nData,
      loadChunkLoader: mode.loadChunkLoader || null,
      loadEntry: mode.loadEntry || null,
    })
    syncInitialExtras()
  } else {
    if (!exports.nsh_mp_start(...deviceArgs())) throw new Error('the app did not start')
    syncInitialExtras()
  }

  const updateDevice = () => {
    if (stopped) return
    exports.nsh_mp_device(...deviceArgs())
    const d = host.device()
    if (d.safeArea && exports.nsh_mp_safe_area) {
      exports.nsh_mp_safe_area(d.safeArea[0], d.safeArea[1], d.safeArea[2], d.safeArea[3])
    }
  }
  const updateKeyboard = (height) => {
    if (!stopped && exports.nsh_mp_keyboard) exports.nsh_mp_keyboard(height || 0)
  }
  const unlisten = [
    host.onThemeChange && host.onThemeChange(updateDevice),
    host.onResize && host.onResize(updateDevice),
    host.onKeyboardHeightChange && host.onKeyboardHeightChange(updateKeyboard),
  ]

  const app = {
    tree,
    apply,
    attach(target, id) {
      pages.set(id, target)
      const screen = tree.nodes.get(id)
      target.setData({ root: screen || { id, c: [] }, ov: tree.overlays() })
      if (screen && screen.title) host.setTitle(screen.title)
    },
    detach(id) {
      pages.delete(id)
      if (leaving.delete(id)) return
      const i = opened.indexOf(id)
      if (i >= 0) for (const gone of opened.splice(i)) dismissed.add(gone)
      else dismissed.add(id)
      this.event(id, 'onBackRequest')
      this.event(id, 'onDismiss')
    },
    event(id, name) {
      if (name === 'onFocus' || name === 'onBlur') {
        tree.update(id, 'fo', name === 'onFocus')
        queueFlush()
        this.state(id, STATE_FOCUSED, name === 'onFocus')
      }
      if (name === 'onPressIn' || name === 'onPressOut') {
        this.state(id, STATE_PRESSED, name === 'onPressIn')
      }
      if (name === 'onPressIn' || name === 'onPressOut') {
        const node = tree.nodes.get(id)
        if (!node || !node.io) return
      }
      if (!stopped) withString(name, (ptr, len) => exports.nsh_mp_event(id, ptr, len))
    },
    text(id, name, text) {
      if (stopped) return
      const count = name === 'onChangeText' ? tree.edited(id, text) : tree.edits.get(id) || 0
      withString(name, (np, nl) =>
        withString(text, (tp, tl) => exports.nsh_mp_text(id, np, nl, tp, tl, count)),
      )
    },
    state(id, state, on) {
      const states = tree.state(id, state, on)
      if (states != null && !stopped) exports.nsh_mp_states(id, states)
    },
    scroll(id, x, y) {
      tree.scrolled(id, x, y)
      if (!stopped) exports.nsh_mp_scroll(id, x, y)
    },
    safeArea(top, right, bottom, left) {
      if (!stopped && exports.nsh_mp_safe_area) exports.nsh_mp_safe_area(top, right, bottom, left)
    },
    keyboard(height) {
      if (!stopped && exports.nsh_mp_keyboard) exports.nsh_mp_keyboard(height)
    },
    lifecycle(state) {
      if (!stopped && exports.nsh_mp_lifecycle) {
        const code = typeof state === 'number' ? state : LIFECYCLE_CODES[state] ?? 0
        exports.nsh_mp_lifecycle(code)
      }
    },
    locale(tag) {
      if (!stopped && exports.nsh_mp_locale) {
        withString(normalizeLocale(tag), (p, l) => exports.nsh_mp_locale(p, l))
      }
    },
    stop() {
      stopped = true
      for (const off of unlisten) if (typeof off === 'function') off()
      if (pumpTimer != null) host.clearTimeout(pumpTimer)
      if (frameTimer != null) host.clearTimeout(frameTimer)
      if (browserSession) browserSession.stop()
      else if (exports && exports.nsh_mp_stop) exports.nsh_mp_stop()
      maskResolver.clear()
      unbindWasmUrlParser(rawExports)
      if (current === app) current = null
    },
  }
  current = app
  return app
}

let current = null
const running = () => current

module.exports = {
  start,
  running,
  osOf,
  safeAreaOf,
  encodePickedFiles,
  createMaskUriResolver,
  MASK_DATA_URI_LIMIT,
  wxHost,
  utf8Decode,
  utf8Encode,
}

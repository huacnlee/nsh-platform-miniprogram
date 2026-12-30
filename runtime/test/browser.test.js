// Tests for Mini Program polyfills, video tree ops, CJS facades, and
// end-to-end TSX execution against a compiled `feature = "browser"` WASM module
// when `NSH_MP_WASM` is set.

'use strict'

const { test } = require('node:test')
const assert = require('node:assert/strict')
const fs = require('node:fs')
const path = require('node:path')
const zlib = require('node:zlib')

const {
  installPolyfills,
  PolyfillTextEncoder,
  PolyfillTextDecoder,
  PolyfillURL,
  PolyfillBlob,
  PolyfillFile,
  PolyfillAbortController,
} = require('../nsh/polyfills.js')
const { Tree } = require('../nsh/tree.js')
const { start } = require('../nsh/nsh-mp.js')

test('polyfills implement TextEncoder/TextDecoder with UTF-8 CJK and emoji encodeInto', () => {
  const enc = new PolyfillTextEncoder()
  const dec = new PolyfillTextDecoder()
  const sample = 'Hi 你好 🚀!'
  const bytes = enc.encode(sample)
  assert.equal(dec.decode(bytes), sample)

  // Truncated destination buffer stops before splitting multi-byte sequence.
  const dest = new Uint8Array(6)
  const res = enc.encodeInto(sample, dest)
  assert.equal(res.read, 4) // 'H', 'i', ' ', '你' (1+1+1+3 = 6 bytes)
  assert.equal(res.written, 6)
  assert.equal(dec.decode(dest.subarray(0, res.written)), 'Hi 你')
})

test('polyfills implement URL, Blob, File, AbortController, and global installation', async () => {
  const base = 'https://miniprogram.invalid/app/main.js'
  const resolved = new PolyfillURL('../assets/logo.png?v=1#top', base)
  assert.equal(resolved.href, 'https://miniprogram.invalid/assets/logo.png?v=1#top')
  assert.equal(resolved.origin, 'https://miniprogram.invalid')
  assert.equal(resolved.pathname, '/assets/logo.png')
  assert.equal(resolved.search, '?v=1')
  assert.equal(resolved.hash, '#top')

  const blob = new PolyfillBlob(['hello ', new Uint8Array([0xe4, 0xbd, 0xa0])], { type: 'Text/Plain' })
  assert.equal(blob.type, 'text/plain')
  assert.equal(blob.size, 9)
  assert.equal(await blob.text(), 'hello 你')

  const file = new PolyfillFile([blob], 'note.txt', { type: 'text/plain', lastModified: 1234 })
  assert.equal(file.name, 'note.txt')
  assert.equal(file.lastModified, 1234)
  assert.equal(await file.text(), 'hello 你')

  const ac = new PolyfillAbortController()
  let fired = 0
  ac.signal.addEventListener('abort', () => fired++)
  ac.abort('stop')
  assert.equal(ac.signal.aborted, true)
  assert.equal(ac.signal.reason, 'stop')
  assert.equal(fired, 1)

  const sandbox = { Object: {} }
  installPolyfills(sandbox)
  for (const name of [
    'TextEncoder',
    'TextDecoder',
    'queueMicrotask',
    'performance',
    'AbortController',
    'AbortSignal',
    'URL',
    'Blob',
    'File',
    'WeakRef',
    'FinalizationRegistry',
  ]) {
    assert.ok(sandbox[name], `missing polyfill ${name}`)
  }
  assert.equal(sandbox.Object.hasOwn({ a: 1 }, 'a'), true)
  assert.equal(sandbox.Object.hasOwn({ a: 1 }, 'b'), false)
  assert.equal(typeof sandbox.performance.now(), 'number')
})

test('tree applies video node op (vd)', () => {
  const tree = new Tree()
  const patch = tree.apply([
    ['c', 2, 'video'],
    ['i', 1, 2, null],
    ['vd', 2, { src: 'https://example.com/v.mp4', autoplay: true, controls: true, fit: 'contain' }],
  ])
  assert.equal(patch['root.c'].length, 1)
  assert.equal(patch['root.c'][0].k, 'video')
  assert.equal(patch['root.c'][0].vd.src, 'https://example.com/v.mp4')
})

test('static CJS facades delegate live to globalThis.__nsh_mp_modules', () => {
  const prev = globalThis.__nsh_mp_modules
  try {
    const map = new Map([
      ['nsh', { marker: 1, ping: () => 'pong' }],
      ['nsh:rt', { element: () => 'el' }],
    ])
    globalThis.__nsh_mp_modules = map
    const nshFacade = require('../nsh/facades/nsh.js')
    const rtFacade = require('../nsh/facades/nsh-rt.js')
    assert.equal(nshFacade.marker, 1)
    assert.equal(nshFacade.ping(), 'pong')
    assert.equal('marker' in nshFacade, true)
    assert.deepEqual(Object.keys(nshFacade), ['marker', 'ping'])
    assert.equal(rtFacade.element(), 'el')

    // Rebinding the active runtime updates cached facade references dynamically.
    globalThis.__nsh_mp_modules = new Map([['nsh', { marker: 2 }]])
    assert.equal(nshFacade.marker, 2)
  } finally {
    globalThis.__nsh_mp_modules = prev
  }
})

const wasmPath = process.env.NSH_MP_WASM
test('end-to-end TSX app runs through real feature=browser WASM and CJS facades', { skip: !wasmPath }, async () => {
  const wasmBytes = fs.readFileSync(wasmPath)
  const storage = new Map()
  const errors = []
  const sets = []
  const page = {
    setData(data) {
      sets.push(data)
    },
  }
  const host = {
    instantiate: (_path, imports) => WebAssembly.instantiate(wasmBytes, imports),
    measure: (_font, text) => text.length * 8,
    device: () => ({
      width: 390,
      height: 844,
      pixelRatio: 3,
      dark: false,
      os: 'ios',
      safeArea: [47, 0, 34, 0],
      locale: 'zh-CN',
    }),
    onThemeChange: () => () => {},
    onResize: () => () => {},
    onKeyboardHeightChange: () => () => {},
    storageLoad: (prefix) => {
      const out = {}
      for (const [k, v] of storage) if (k.startsWith(prefix)) out[k.slice(prefix.length)] = v
      return out
    },
    storageSet: (prefix, k, v) => storage.set(prefix + k, v),
    storageRemove: (prefix, k) => storage.delete(prefix + k),
    storageClear: (prefix) => {
      for (const k of [...storage.keys()]) if (k.startsWith(prefix)) storage.delete(k)
    },
    clipboardGet: () => 'copied-text',
    clipboardSet: () => {},
    now: () => Date.now(),
    setTimeout,
    clearTimeout,
    navigateTo: () => Promise.resolve(),
    navigateBack: () => Promise.resolve(),
    setTitle: () => {},
    offscreenCanvas: () => null,
    error: (msg) => errors.push(msg),
    log: () => {},
  }

  let observed = {}
  const app = await start(page, host, wasmPath, {
    mode: 'tsx',
    appId: 'com.example.mp.test',
    capabilities: '',
    runtimeConfig: { environment: 'prod', apiBase: 'https://api.example.com' },
    loadI18n: () => Promise.resolve({ translations: { 'zh-CN': { greeting: '你好' }, en: { greeting: 'Hello' } } }),
    loadEntry() {
      const rt = require('../nsh/facades/nsh-rt.js')
      const nsh = require('../nsh/facades/nsh.js')
      const i18n = require('../nsh/facades/nsh-i18n.js')

      globalThis.__nsh_mp_i18n_ready(rt.i18n)

      const count = nsh.signal(0)
      observed = {
        platformName: nsh.platform.name,
        platformOs: nsh.platform.os,
        platformDesktop: nsh.platform.desktop,
        runtimeConfig: globalThis.__NSH_MP_CONFIG__,
        shadersAvailable: nsh.shadersAvailable(),
        hasWebView: typeof nsh.WebView === 'function' && typeof nsh.WebView.available === 'function',
        webViewAvailablePromise: nsh.WebView.available(),
        hasAudioPlayer: typeof nsh.AudioPlayer === 'function',
        hasStorage: Boolean(nsh.Storage),
        hasClipboard: Boolean(nsh.Clipboard),
        hasNotifications: Boolean(nsh.Notifications),
        hasImagePrefetch: typeof nsh.Image.prefetch === 'function',
        hasNativeComponent: typeof nsh.nativeComponent === 'function',
        safeArea: nsh.safeArea,
        keyboardFrame: nsh.keyboardFrame,
        lifecycle: nsh.lifecycle,
        translated: i18n.t('greeting', { locale: 'zh-CN' }),
        count,
      }

      nsh.mount(() => {
        const box = rt.element('view')
        rt.prop(box, 'onPress', () => count.set(count() + 1))
        const label = rt.element('text')
        rt.insert(label, () => `Count ${count()}`)
        rt.append(box, label)
        return box
      })
    },
  })

  await new Promise((r) => setTimeout(r, 20))

  assert.equal(errors.length, 0, `unexpected runtime errors: ${errors.join('; ')}`)
  assert.equal(observed.platformName, 'miniprogram')
  assert.equal(observed.platformOs, 'ios')
  assert.equal(observed.platformDesktop, false)
  assert.deepEqual(observed.runtimeConfig, { environment: 'prod', apiBase: 'https://api.example.com' })
  assert.equal(observed.shadersAvailable, false)
  assert.equal(observed.hasWebView, true)
  assert.equal(await observed.webViewAvailablePromise, false)
  assert.equal(observed.hasAudioPlayer, true)
  assert.equal(observed.hasStorage, true)
  assert.equal(observed.hasClipboard, true)
  assert.equal(observed.hasNotifications, true)
  assert.equal(observed.hasImagePrefetch, true)
  assert.equal(observed.hasNativeComponent, true)
  assert.equal(observed.translated, '你好')

  // Verify initial rendered tree has `Count 0` and a pressable node.
  const allTexts = () =>
    [...app.tree.nodes.values()]
      .filter((n) => n.t && Array.isArray(n.t.runs))
      .flatMap((n) => n.t.runs.map((r) => r[0]))
  assert.ok(allTexts().includes('Count 0'), `expected Count 0 in ${JSON.stringify(allTexts())}`)
  const pressable = [...app.tree.nodes.values()].find((n) => n.p)
  assert.ok(pressable, 'expected a pressable node')

  // Trigger tap -> reactive signal updates -> `Count 1` rendered.
  app.event(pressable.id, 'onPress')
  await new Promise((r) => setTimeout(r, 20))
  assert.equal(observed.count(), 1)
  assert.ok(allTexts().includes('Count 1'), `expected Count 1 in ${JSON.stringify(allTexts())}`)

  // Verify environment bridge updates (`safeArea`, `keyboardFrame`, `lifecycle`).
  app.safeArea(44, 0, 34, 0)
  app.keyboard(280)
  app.lifecycle('background')
  assert.deepEqual(observed.safeArea(), { top: 44, right: 0, bottom: 34, left: 0 })
  assert.equal(observed.keyboardFrame().height, 280)
  assert.equal(observed.lifecycle(), 'background')

  app.stop()
  assert.equal(errors.length, 0, `unexpected runtime errors on stop: ${errors.join('; ')}`)
})

const tsxProject = process.env.NSH_MP_TSX_PROJECT
test(
  'packaged TSX Mini Program project boots headless in Node and renders UI',
  { skip: !tsxProject },
  async () => {
    const proj = path.resolve(tsxProject)
    const storage = new Map()
    const errors = []
    const sets = []
    const prevWx = globalThis.wx
    globalThis.wx = {
      env: { USER_DATA_PATH: '/tmp/nsh-mp-e2e-fs' },
      getWindowInfo: () => ({
        windowWidth: 390,
        windowHeight: 844,
        pixelRatio: 3,
        safeArea: { top: 47, right: 390, bottom: 810, left: 0 },
      }),
      getAppBaseInfo: () => ({ theme: 'light', language: 'zh_CN', SDKVersion: '3.7.0' }),
      getDeviceInfo: () => ({ platform: 'ios', system: 'iOS 18.0', model: 'iPhone 15' }),
      getStorageInfoSync: () => ({ keys: [...storage.keys()] }),
      getStorageSync: (k) => (storage.has(k) ? storage.get(k) : ''),
      setStorageSync: (k, v) => storage.set(k, v),
      removeStorageSync: (k) => storage.delete(k),
      getFileSystemManager: () => ({
        accessSync: () => {
          throw new Error('ENOENT')
        },
        mkdirSync: () => {},
        readdirSync: () => [],
        readFileSync: () => new ArrayBuffer(0),
        writeFileSync: () => {},
        unlinkSync: () => {},
        statSync: () => ({ size: 0, isDirectory: () => false }),
      }),
      request: (opts) => {
        const timer = setTimeout(
          () => opts && opts.fail && opts.fail({ errMsg: 'request:fail offline-test' }),
          5,
        )
        if (timer.unref) timer.unref()
        return {
          abort() {
            clearTimeout(timer)
          },
        }
      },
      connectSocket: () => ({
        onOpen() {},
        onMessage() {},
        onClose() {},
        onError() {},
        send() {},
        close() {},
      }),
      getRealtimeLogManager: () => ({ info() {}, warn() {}, error() {} }),
      getPrivacySetting: (opts) =>
        opts && opts.success && opts.success({ needAuthorization: false, privacyContractName: '' }),
      onError: () => {},
      onThemeChange: () => {},
      offThemeChange: () => {},
      onWindowResize: () => {},
      offWindowResize: () => {},
      onKeyboardHeightChange: () => {},
      offKeyboardHeightChange: () => {},
      setNavigationBarTitle: () => {},
      navigateTo: (o) => o && o.complete && o.complete(),
      navigateBack: (o) => o && o.complete && o.complete(),
      setClipboardData: () => {},
      createOffscreenCanvas: () => ({
        getContext: () => ({ measureText: (t) => ({ width: [...String(t)].length * 8 }) }),
      }),
    }
    const timers = new Set()
    let app = null
    try {
      const { start: startProject } = require(path.join(proj, 'nsh/nsh-mp.js'))
      const page = {
        setData(data) {
          sets.push(data)
        },
      }
      const host = {
        instantiate: (file, imports) => {
          const clean = file.replace(/^\/+/, '')
          const raw = zlib.brotliDecompressSync(fs.readFileSync(path.join(proj, clean)))
          return WebAssembly.instantiate(raw, imports)
        },
        measure: (_font, text) => [...String(text)].length * 8,
        device: () => ({
          width: 390,
          height: 844,
          pixelRatio: 3,
          dark: false,
          os: 'ios',
          safeArea: [47, 0, 34, 0],
          locale: 'zh-CN',
        }),
        onThemeChange: () => () => {},
        onResize: () => () => {},
        onKeyboardHeightChange: () => () => {},
        storageLoad: (prefix) => {
          const out = {}
          for (const [k, v] of storage) if (k.startsWith(prefix)) out[k.slice(prefix.length)] = v
          return out
        },
        storageSet: (p, k, v) => storage.set(p + k, v),
        storageRemove: (p, k) => storage.delete(p + k),
        storageClear: (p) => {
          for (const k of [...storage.keys()]) if (k.startsWith(p)) storage.delete(k)
        },
        clipboardGet: () => null,
        clipboardSet: () => {},
        now: () => performance.now(),
        setTimeout: (fn, ms) => {
          const t = setTimeout(fn, ms)
          if (t.unref) t.unref()
          timers.add(t)
          return t
        },
        clearTimeout: (t) => {
          timers.delete(t)
          clearTimeout(t)
        },
        navigateTo: () => Promise.resolve(),
        navigateBack: () => Promise.resolve(),
        setTitle: () => {},
        offscreenCanvas: () => null,
        error: (msg) => errors.push(msg),
        log: () => {},
      }

      app = await startProject(page, host)
      await new Promise((r) => setTimeout(r, 150))

      assert.equal(errors.length, 0, `unexpected runtime errors: ${errors.join('; ')}`)
      assert.ok(app.tree.nodes.size > 1, `expected mounted UI tree, got ${app.tree.nodes.size} nodes`)
      assert.ok(sets.length > 0, 'expected at least one setData commit')
      const texts = [...app.tree.nodes.values()]
        .filter((n) => n.t && Array.isArray(n.t.runs))
        .flatMap((n) => n.t.runs.map((r) => r[0]))
      assert.ok(texts.length > 0, 'expected non-empty rendered text runs')
    } finally {
      if (app) app.stop()
      for (const t of timers) clearTimeout(t)
      if (prevWx === undefined) delete globalThis.wx
      else globalThis.wx = prevWx
    }
  },
)

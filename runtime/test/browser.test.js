// Tests for Mini Program polyfills, URL/URLSearchParams, fetch/WebSocket stubs,
// binary picker transfer, CJS facades, capabilities refusal, and end-to-end TSX
// execution against compiled `feature = "browser"` WASM (`NSH_MP_WASM`) and
// packaged TSX projects (`NSH_MP_TSX_PROJECT`).

'use strict'

const { test } = require('node:test')
const assert = require('node:assert/strict')
const fs = require('node:fs')
const path = require('node:path')
const zlib = require('node:zlib')

const {
  installPolyfills,
  bindWasmUrlParser,
  unbindWasmUrlParser,
  PolyfillTextEncoder,
  PolyfillTextDecoder,
  PolyfillURL,
  PolyfillURLSearchParams,
  polyfillFetch,
  PolyfillWebSocket,
  PolyfillBlob,
  PolyfillFile,
  PolyfillAbortController,
} = require('../nsh/polyfills.js')
const { Tree } = require('../nsh/tree.js')
const { start, encodePickedFiles, wxHost } = require('../nsh/nsh-mp.js')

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

test('polyfills implement WHATWG URLSearchParams', () => {
  const params = new PolyfillURLSearchParams('?a=1&b=hello+world&a=2&empty')
  assert.equal(params.size, 4)
  assert.equal(params.get('a'), '1')
  assert.deepEqual(params.getAll('a'), ['1', '2'])
  assert.equal(params.get('b'), 'hello world')
  assert.equal(params.get('empty'), '')
  assert.equal(params.get('missing'), null)
  assert.equal(params.has('a'), true)
  assert.equal(params.has('a', '2'), true)
  assert.equal(params.has('a', '3'), false)

  params.set('a', '9')
  assert.deepEqual(params.getAll('a'), ['9'])
  params.append('c', '你好 !')
  assert.equal(params.toString(), 'a=9&b=hello+world&empty=&c=%E4%BD%A0%E5%A5%BD+%21')

  params.delete('a', 'wrong')
  assert.equal(params.get('a'), '9')
  params.delete('a', '9')
  assert.equal(params.has('a'), false)

  const fromPairs = new PolyfillURLSearchParams([
    ['z', '1'],
    ['a', '2'],
  ])
  fromPairs.sort()
  assert.deepEqual([...fromPairs.keys()], ['a', 'z'])
  assert.deepEqual([...fromPairs.values()], ['2', '1'])

  const fromObj = new PolyfillURLSearchParams({ k: 'v', n: 42 })
  assert.equal(fromObj.toString(), 'k=v&n=42')

  // Before WASM URL parser is bound, PolyfillURL fails cleanly without regex fallback.
  unbindWasmUrlParser()
  assert.throws(() => new PolyfillURL('https://example.com'), TypeError)
  assert.equal(PolyfillURL.canParse('https://example.com'), false)
  assert.equal(PolyfillURL.parse('https://example.com'), null)
})

test('polyfills implement Blob, File, AbortController, fetch/WebSocket stubs, and global installation', async () => {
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
    'URLSearchParams',
    'URL',
    'fetch',
    'WebSocket',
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

  await assert.rejects(
    () => sandbox.fetch('https://example.com'),
    (err) =>
      err instanceof Error &&
      err.message.includes('nsh-platform-miniprogram') &&
      err.message.includes('wx.request'),
  )
  assert.throws(
    () => new sandbox.WebSocket('wss://example.com'),
    (err) =>
      err instanceof Error &&
      err.message.includes('nsh-platform-miniprogram') &&
      err.message.includes('wx.connectSocket'),
  )
  assert.equal(sandbox.fetch, polyfillFetch)
  assert.equal(sandbox.WebSocket, PolyfillWebSocket)
})

test('encodePickedFiles transfers binary ArrayBuffers via WASM memory and frees on error', () => {
  const buf = new ArrayBuffer(1024)
  let nextPtr = 64
  const live = new Map()
  const mockExports = {
    memory: { buffer: buf },
    nsh_mp_alloc(len) {
      if (len > 512) throw new Error('simulated OOM')
      const ptr = nextPtr
      nextPtr += Math.max(1, len) + 8
      live.set(ptr, len)
      return ptr
    },
    nsh_mp_free(ptr, len) {
      assert.equal(live.get(ptr), len)
      live.delete(ptr)
    },
  }

  const pngBytes = new Uint8Array([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a])
  const jpgBuf = new Uint8Array([0xff, 0xd8, 0xff, 0xe0]).buffer
  const { meta, allocated } = encodePickedFiles(
    [
      { name: 'a.png', mime: 'image/png', bytes: pngBytes },
      { name: 'b.jpg', mime: 'image/jpeg', bytes: jpgBuf },
      { name: 'empty.jpg', mime: 'image/jpeg', bytes: new Uint8Array(0) },
    ],
    mockExports,
  )

  assert.equal(meta.length, 3)
  assert.equal('bytes' in meta[0], false)
  assert.equal(meta[0].name, 'a.png')
  assert.equal(meta[0].mime, 'image/png')
  assert.equal(meta[0].len, pngBytes.byteLength)
  assert.deepEqual(
    new Uint8Array(buf, meta[0].ptr, meta[0].len),
    pngBytes,
  )
  assert.deepEqual(
    new Uint8Array(buf, meta[1].ptr, meta[1].len),
    new Uint8Array(jpgBuf),
  )
  assert.equal(meta[2].ptr, 0)
  assert.equal(meta[2].len, 0)
  assert.equal(allocated.length, 2)
  for (const [ptr, len] of allocated) mockExports.nsh_mp_free(ptr, len)
  assert.equal(live.size, 0)

  // Rollback frees earlier allocations if a subsequent allocation throws.
  assert.throws(
    () =>
      encodePickedFiles(
        [
          { name: 'ok.png', mime: 'image/png', bytes: pngBytes },
          { name: 'huge.png', mime: 'image/png', bytes: new Uint8Array(600) },
        ],
        mockExports,
      ),
    /simulated OOM/,
  )
  assert.equal(live.size, 0, 'rollback must free all earlier allocations')
})

test('wxHost().pickMedia keeps raw Uint8Array bytes without JSON number array conversion', () => {
  const prevWx = globalThis.wx
  const sample = new Uint8Array([0x89, 0x50, 0x4e, 0x47, 1, 2, 3])
  try {
    globalThis.wx = {
      createOffscreenCanvas: () => ({ getContext: () => ({ measureText: () => ({ width: 0 }) }) }),
      chooseMedia(opts) {
        opts.success({ tempFiles: [{ tempFilePath: '/tmp/photo.png', size: sample.byteLength }] })
      },
      getFileSystemManager: () => ({
        readFileSync: () => sample.buffer.slice(0),
      }),
    }
    const host = wxHost()
    let gotOk = false
    let gotFiles = null
    host.pickMedia(1, (ok, files) => {
      gotOk = ok
      gotFiles = files
    })
    assert.equal(gotOk, true)
    assert.equal(gotFiles.length, 1)
    assert.equal(gotFiles[0].name, 'photo.png')
    assert.equal(gotFiles[0].mime, 'image/png')
    assert.ok(gotFiles[0].bytes instanceof Uint8Array, 'picked bytes must stay binary Uint8Array')
    assert.deepEqual(gotFiles[0].bytes, sample)
  } finally {
    if (prevWx === undefined) delete globalThis.wx
    else globalThis.wx = prevWx
  }
})

test('tree applies video node op (vd)', () => {
  const tree = new Tree()
  const patch = tree.apply([
    ['c', 2, 'video'],
    ['i', 1, 2, null],
    ['vd', 2, { src: 'https://example.com/v.mp4', autoplay: true, paused: false, rate: 1, controls: true, fit: 'contain' }],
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

test('session module instantiator re-executes cached factories with circular bindings across restarts', () => {
  const { createModuleInstantiator } = require('../nsh/browser-host.js')
  const prev = globalThis.__nsh_mp_modules
  try {
    const nshFacade = require('../nsh/facades/nsh.js')
    // Two circular CJS factories matching `src/cli/cjs.rs` output, reused across sessions.
    let sharedMod
    const entryMod = {
      __nsh_mp_id: 'pkg-app/bundle.js',
      __nsh_mp_init(exports, __nsh_r) {
        let count = 0
        Object.defineProperty(exports, 'getCount', { enumerable: true, get: () => () => count })
        const __nsh_m0 = __nsh_r(nshFacade)
        const { tag } = __nsh_m0
        const __nsh_m1 = __nsh_r(sharedMod)
        count = __nsh_m1.seed()
        exports.summary = () => `${tag}:${count}:${__nsh_m1.readEntry()}`
        exports.inc = () => {
          count += 1
        }
      },
    }
    sharedMod = {
      __nsh_mp_id: 'nsh/chunks/shared.js',
      __nsh_mp_init(exports, __nsh_r) {
        const __nsh_m0 = __nsh_r(nshFacade)
        const { base } = __nsh_m0
        const __nsh_m1 = __nsh_r(entryMod)
        exports.seed = () => base
        exports.readEntry = () => __nsh_m1.getCount()
      },
    }

    globalThis.__nsh_mp_modules = new Map([['nsh', { tag: 's1', base: 10 }]])
    const s1 = createModuleInstantiator()(entryMod)
    assert.equal(s1.summary(), 's1:10:10')
    s1.inc()
    assert.equal(s1.summary(), 's1:11:11')

    // Second session reuses the exact same cached factory objects (`require.cache`),
    // destructures fresh facade bindings, and starts with fresh module state.
    globalThis.__nsh_mp_modules = new Map([['nsh', { tag: 's2', base: 20 }]])
    const s2 = createModuleInstantiator()(entryMod)
    assert.equal(s2.summary(), 's2:20:20')
    assert.equal(s1.summary(), 's1:11:11')

    // Failed init does not poison the session cache.
    let shouldFail = true
    const flaky = {
      __nsh_mp_id: 'pkg-chunks/flaky.js',
      __nsh_mp_init(exports) {
        if (shouldFail) throw new Error('boom')
        exports.ok = true
      },
    }
    const inst = createModuleInstantiator()
    assert.throws(() => inst(flaky), /boom/)
    shouldFail = false
    assert.equal(inst(flaky).ok, true)
  } finally {
    globalThis.__nsh_mp_modules = prev
  }
})

function makeWasmHost(wasmBytes, overrides = {}) {
  const storage = new Map()
  const errors = []
  return {
    storage,
    errors,
    host: {
      instantiate: (_path, imports) => WebAssembly.instantiate(wasmBytes, imports),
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
      ...overrides,
    },
  }
}

const wasmPath = process.env.NSH_MP_WASM

test('WASM-backed PolyfillURL passes WHATWG URL cases and syncs URLSearchParams', { skip: !wasmPath }, async () => {
  const wasmBytes = fs.readFileSync(wasmPath)
  const { instance } = await WebAssembly.instantiate(wasmBytes, {
    nsh: { now_ms: () => 0, date_now_ms: () => 0, local_offset: () => 0 },
    nsh_mp: {
      submit() {},
      request_frame() {},
      schedule() {},
      report_error() {},
      measure_text: () => 0,
      log() {},
      request_pump() {},
      storage_load: () => 0,
      storage_set: () => 0,
      storage_remove: () => 0,
      storage_clear: () => 0,
      clipboard_get: () => 0,
      clipboard_set() {},
      pick_media() {},
      audio_cmd() {},
    },
    nsh_browser: { value: () => 0 },
  })
  assert.equal(bindWasmUrlParser(instance.exports), true)
  try {
    // 1. Percent-encoded dot segment collapses.
    assert.equal(new PolyfillURL('https://e.com/a/%2e%2e/secret').href, 'https://e.com/secret')

    // 2. Embedded scheme/double-slash in path is preserved.
    assert.equal(
      new PolyfillURL('https://proxy.example/https://img.example/a.png').href,
      'https://proxy.example/https://img.example/a.png',
    )

    // 3. Backslash terminates authority for special schemes (cannot hijack host).
    const bs = new PolyfillURL('https://good.example\\@evil.example/x')
    assert.equal(bs.hostname, 'good.example')
    assert.equal(bs.host, 'good.example')
    assert.equal(bs.origin, 'https://good.example')
    assert.equal(bs.pathname, '/@evil.example/x')

    // 4. Uppercase host is lowercased and default port 443 is stripped.
    const up = new PolyfillURL('https://EXAMPLE.com:443/a')
    assert.equal(up.href, 'https://example.com/a')
    assert.equal(up.hostname, 'example.com')
    assert.equal(up.port, '')

    // 5. Invalid port and whitespace fail with TypeError.
    assert.throws(() => new PolyfillURL('https://e.com:abc/'), TypeError)
    assert.throws(() => new PolyfillURL('https://a b/'), TypeError)
    assert.equal(PolyfillURL.canParse('https://e.com:abc/'), false)
    assert.equal(PolyfillURL.canParse('https://a b/'), false)

    // 6. Empty relative input preserves base path and query.
    assert.equal(new PolyfillURL('', 'https://e.com/a?b').href, 'https://e.com/a?b')

    // 7. Live searchParams reading and mutation syncs with url.search and url.href.
    const u = new PolyfillURL('https://a.b/?x=1#top')
    assert.equal(u.searchParams.get('x'), '1')
    u.searchParams.set('y', 'hello world')
    assert.equal(u.search, '?x=1&y=hello+world')
    assert.equal(u.href, 'https://a.b/?x=1&y=hello+world#top')
    u.searchParams.delete('x')
    assert.equal(u.search, '?y=hello+world')
    assert.equal(u.href, 'https://a.b/?y=hello+world#top')
    u.search = '?k=2'
    assert.equal(u.searchParams.get('k'), '2')
    assert.equal(u.searchParams.has('y'), false)
    assert.equal(u.href, 'https://a.b/?k=2#top')

    // 8. Component setters delegate to Rust `url::Url` (preventing injection/desync).
    const s = new PolyfillURL('https://example.com/a?x=1#top')
    s.pathname = 'b?c=2#d'
    assert.equal(s.href, 'https://example.com/b%3Fc=2%23d?x=1#top')
    assert.equal(s.search, '?x=1')
    assert.equal(s.searchParams.get('x'), '1')
    assert.equal(s.hash, '#top')

    s.username = 'u/evil'
    assert.equal(s.hostname, 'example.com')
    assert.equal(s.username, 'u%2Fevil')

    s.protocol = 'http://evil.com'
    assert.equal(s.protocol, 'http:')
    assert.equal(s.hostname, 'example.com')

    s.hostname = 'evil.com:9999'
    assert.equal(s.hostname, 'example.com')
    assert.equal(s.port, '')

    s.hostname = 'evil.com/p'
    assert.equal(s.hostname, 'example.com')
    assert.equal(s.pathname, '/b%3Fc=2%23d')

    s.port = '8080/p'
    assert.equal(s.port, '')
    assert.equal(s.pathname, '/b%3Fc=2%23d')

    s.host = 'other.com:8080'
    assert.equal(s.hostname, 'other.com')
    assert.equal(s.port, '8080')

    s.search = '?k=2#evil'
    assert.equal(s.search, '?k=2%23evil')
    assert.equal(s.searchParams.get('k'), '2#evil')
    assert.equal(s.hash, '#top')
  } finally {
    unbindWasmUrlParser(instance.exports)
  }
})

test('end-to-end TSX app runs through real feature=browser WASM, binary Picker, and CJS facades', { skip: !wasmPath }, async () => {
  const wasmBytes = fs.readFileSync(wasmPath)
  const sets = []
  const page = {
    setData(data) {
      sets.push(data)
    },
  }
  const pickedBytes = new Uint8Array([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 9, 8, 7])
  const { host, errors } = makeWasmHost(wasmBytes, {
    pickMedia(_limit, done) {
      setTimeout(() => {
        done(true, [{ name: 'sample.png', mime: 'image/png', bytes: pickedBytes }])
      }, 5)
    },
  })

  let observed = {}
  const app = await start(page, host, wasmPath, {
    mode: 'tsx',
    appId: 'com.example.mp.test',
    capabilities: '',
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
        shadersAvailable: nsh.shadersAvailable(),
        hasWebView: typeof nsh.WebView === 'function' && typeof nsh.WebView.available === 'function',
        webViewAvailablePromise: nsh.WebView.available(),
        hasAudioPlayer: typeof nsh.AudioPlayer === 'function',
        hasStorage: Boolean(nsh.Storage),
        hasClipboard: Boolean(nsh.Clipboard),
        hasNotifications: Boolean(nsh.Notifications),
        hasImagePrefetch: typeof nsh.Image.prefetch === 'function',
        hasNativeComponent: typeof nsh.nativeComponent === 'function',
        pickPromise: nsh.Picker && typeof nsh.Picker.pickImages === 'function' ? nsh.Picker.pickImages({ limit: 1 }) : null,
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

  await new Promise((r) => setTimeout(r, 30))

  assert.equal(errors.length, 0, `unexpected runtime errors: ${errors.join('; ')}`)
  assert.equal(globalThis.__NSH_MP_CONFIG__, undefined)
  assert.equal(observed.platformName, 'miniprogram')
  assert.equal(observed.platformOs, 'ios')
  assert.equal(observed.platformDesktop, false)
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

  // Verify binary photo picker round-trip through real WASM linear memory.
  assert.ok(observed.pickPromise, 'expected nsh.Picker.pickImages')
  const picked = await observed.pickPromise
  assert.equal(picked.length, 1)
  assert.ok(picked[0].file, 'expected PickedImage.file')
  assert.equal(picked[0].file.name, 'sample.png')
  assert.equal(picked[0].file.type, 'image/png')
  const roundTripped = new Uint8Array(await picked[0].file.arrayBuffer())
  assert.deepEqual(roundTripped, pickedBytes)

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

test(
  'capabilities.network refuses %2e%2e traversal image URL even without native globalThis.URL',
  { skip: !wasmPath },
  async () => {
    const wasmBytes = fs.readFileSync(wasmPath)
    const { host } = makeWasmHost(wasmBytes)
    const page = { setData() {} }
    const prevURL = globalThis.URL
    const prevUSP = globalThis.URLSearchParams
    let app = null
    try {
      // Simulate WeChat Mini Program's environment where native URL/URLSearchParams are absent.
      delete globalThis.URL
      delete globalThis.URLSearchParams
      installPolyfills(globalThis)
      assert.equal(globalThis.URL, PolyfillURL)
      assert.equal(globalThis.URLSearchParams, PolyfillURLSearchParams)

      const capabilities = JSON.stringify({
        network: {
          http: [{ host: 'ok.example', pathPrefixes: ['/public'] }],
        },
      })
      app = await start(page, host, wasmPath, {
        mode: 'tsx',
        appId: 'com.example.mp.caps',
        capabilities,
        loadEntry() {
          const rt = require('../nsh/facades/nsh-rt.js')
          const nsh = require('../nsh/facades/nsh.js')
          // App code can also use globalThis.URL + searchParams directly.
          assert.equal(new URL('https://a.b/?x=1').searchParams.get('x'), '1')
          nsh.mount(() => {
            const root = rt.element('view')
            const allowed = rt.element('image')
            rt.prop(allowed, 'src', 'https://ok.example/public/ok.png')
            const escaped = rt.element('image')
            rt.prop(escaped, 'src', 'https://ok.example/public/%2e%2e/private/a.png')
            rt.append(root, allowed)
            rt.append(root, escaped)
            return root
          })
        },
      })

      await new Promise((r) => setTimeout(r, 30))

      const imageSrcs = [...app.tree.nodes.values()]
        .filter((n) => n.k === 'image' && n.im && n.im.src)
        .map((n) => n.im.src)
      assert.ok(
        imageSrcs.includes('https://ok.example/public/ok.png'),
        `expected allowed image in ${JSON.stringify(imageSrcs)}`,
      )
      assert.equal(
        imageSrcs.some((src) => src.includes('private') || src.includes('%2e%2e')),
        false,
        `traversal image URL must be refused, got ${JSON.stringify(imageSrcs)}`,
      )
    } finally {
      if (app) app.stop()
      globalThis.URL = prevURL
      globalThis.URLSearchParams = prevUSP
    }
  },
)

const tsxProject = process.env.NSH_MP_TSX_PROJECT
test(
  'packaged TSX Mini Program project boots headless in Node and handles presses',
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
        windowHeight: 753,
        screenHeight: 844,
        screenTop: 91,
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
          height: 753,
          pixelRatio: 3,
          dark: false,
          os: 'ios',
          safeArea: [0, 0, 34, 0],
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
      const allTexts = () =>
        [...app.tree.nodes.values()]
          .filter((n) => n.t && Array.isArray(n.t.runs))
          .flatMap((n) => n.t.runs.map((r) => r[0]))
      assert.ok(allTexts().includes('Count: 0'), `expected Count: 0 in ${JSON.stringify(allTexts())}`)
      const pressable = [...app.tree.nodes.values()].find((n) => n.p)
      assert.ok(pressable, 'expected a pressable button in packaged counter-tsx')
      app.event(pressable.id, 'onPress')
      await new Promise((r) => setTimeout(r, 50))
      assert.ok(allTexts().includes('Count: 1'), `expected Count: 1 in ${JSON.stringify(allTexts())}`)

      // Simulate `wx.reLaunch`: stop session 1 and start session 2 with the
      // same cached `require(...)` modules; the entry must re-instantiate cleanly.
      app.stop()
      app = null
      const sets2 = []
      const page2 = {
        setData(data) {
          sets2.push(data)
        },
      }
      app = await startProject(page2, host)
      await new Promise((r) => setTimeout(r, 150))

      assert.equal(errors.length, 0, `unexpected runtime errors after relaunch: ${errors.join('; ')}`)
      assert.ok(app.tree.nodes.size > 1, `expected mounted UI tree after relaunch, got ${app.tree.nodes.size}`)
      assert.ok(sets2.length > 0, 'expected setData commits after relaunch')
      assert.ok(allTexts().includes('Count: 0'), `expected fresh Count: 0 after relaunch in ${JSON.stringify(allTexts())}`)
      const pressable2 = [...app.tree.nodes.values()].find((n) => n.p)
      assert.ok(pressable2, 'expected a pressable button after relaunch')
      app.event(pressable2.id, 'onPress')
      await new Promise((r) => setTimeout(r, 50))
      assert.ok(allTexts().includes('Count: 1'), `expected Count: 1 after relaunch press in ${JSON.stringify(allTexts())}`)
    } finally {
      if (app) app.stop()
      for (const t of timers) clearTimeout(t)
      if (prevWx === undefined) delete globalThis.wx
      else globalThis.wx = prevWx
    }
  },
)

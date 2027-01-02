'use strict'

const test = require('node:test')
const assert = require('node:assert/strict')
const fs = require('node:fs')
const path = require('node:path')

const { safeAreaOf, createInlineImageStore, wxHost } = require('../nsh/nsh-mp.js')

const NODE_JS = path.join(__dirname, '../components/nsh-node/index.js')
const NODE_WXML = path.join(__dirname, '../components/nsh-node/index.wxml')

test('safeAreaOf converts screen coordinates into page coordinates with a navigation bar', () => {
  // iPhone with native navigation bar (`screenTop` reported by WeChat).
  assert.deepEqual(
    safeAreaOf({
      windowWidth: 390,
      windowHeight: 753,
      screenHeight: 844,
      screenTop: 91,
      safeArea: { top: 47, bottom: 810, left: 0, right: 390 },
    }),
    [0, 0, 34, 0],
  )
  // Same device when `screenTop` is omitted (derived from `screenHeight - windowHeight`).
  assert.deepEqual(
    safeAreaOf({
      windowWidth: 390,
      windowHeight: 753,
      screenHeight: 844,
      safeArea: { top: 47, bottom: 810, left: 0, right: 390 },
    }),
    [0, 0, 34, 0],
  )
})

test('safeAreaOf keeps top and bottom insets without a navigation bar', () => {
  assert.deepEqual(
    safeAreaOf({
      windowWidth: 390,
      windowHeight: 844,
      screenHeight: 844,
      screenTop: 0,
      safeArea: { top: 47, bottom: 810, left: 0, right: 390 },
    }),
    [47, 0, 34, 0],
  )
  // Landscape with horizontal notch insets and no navigation bar.
  assert.deepEqual(
    safeAreaOf({
      windowWidth: 844,
      windowHeight: 390,
      screenHeight: 390,
      screenTop: 0,
      safeArea: { top: 0, bottom: 369, left: 47, right: 797 },
    }),
    [0, 47, 21, 47],
  )
  assert.deepEqual(safeAreaOf(null), [0, 0, 0, 0])
})

test('nsh-node drives video play, pause, and playbackRate via VideoContext', () => {
  let spec = null
  const calls = []
  const prevComponent = global.Component
  const prevWx = global.wx
  try {
    global.Component = (definition) => {
      spec = definition
    }
    global.wx = {
      createVideoContext(id, component) {
        calls.push(['create', id, component])
        return {
          play() {
            calls.push(['play', id])
          },
          pause() {
            calls.push(['pause', id])
          },
          playbackRate(rate) {
            calls.push(['rate', id, rate])
          },
        }
      },
    }
    delete require.cache[require.resolve(NODE_JS)]
    require(NODE_JS)
    assert.ok(spec, 'Component() registered nsh-node')

    const instance = {
      data: {
        node: {
          id: 7,
          k: 'video',
          vd: { src: 'https://example.com/a.mp4', autoplay: true, paused: false, rate: 1.25 },
        },
      },
    }
    for (const [name, fn] of Object.entries(spec.methods)) {
      instance[name] = fn.bind(instance)
    }

    // Observer firing before `ready` is ignored until the element is mounted.
    spec.observers['node.vd'].call(instance, instance.data.node.vd)
    assert.deepEqual(calls, [])

    // Initial mount applies non-default playbackRate while relying on autoplay for playback.
    spec.lifetimes.ready.call(instance)
    assert.equal(calls.length, 2)
    assert.equal(calls[0][0], 'create')
    assert.equal(calls[0][1], 'nsh-v-7')
    assert.equal(calls[0][2], instance)
    assert.deepEqual(calls[1], ['rate', 'nsh-v-7', 1.25])

    // Transition to paused calls pause().
    instance.data.node.vd = { src: 'https://example.com/a.mp4', autoplay: false, paused: true, rate: 1.25 }
    spec.observers['node.vd'].call(instance, instance.data.node.vd)
    assert.deepEqual(calls.slice(2), [['pause', 'nsh-v-7']])

    // Transition back to playing with a new rate calls playbackRate() and play().
    instance.data.node.vd = { src: 'https://example.com/a.mp4', autoplay: true, paused: false, rate: 2 }
    spec.observers['node.vd'].call(instance, instance.data.node.vd)
    assert.deepEqual(calls.slice(3), [
      ['rate', 'nsh-v-7', 2],
      ['play', 'nsh-v-7'],
    ])

    // Unchanged playback state (e.g. toggling muted) emits no extra context calls.
    instance.data.node.vd = { src: 'https://example.com/a.mp4', autoplay: true, paused: false, rate: 2, muted: true }
    spec.observers['node.vd'].call(instance, instance.data.node.vd)
    assert.equal(calls.length, 5)

    // Source switch while playing re-applies non-default rate and calls play().
    instance.data.node.vd = { src: 'https://example.com/b.mp4', autoplay: true, paused: false, rate: 1.5 }
    spec.observers['node.vd'].call(instance, instance.data.node.vd)
    assert.deepEqual(calls.slice(5), [
      ['rate', 'nsh-v-7', 1.5],
      ['play', 'nsh-v-7'],
    ])

    spec.lifetimes.detached.call(instance)
  } finally {
    if (prevComponent === undefined) delete global.Component
    else global.Component = prevComponent
    if (prevWx === undefined) delete global.wx
    else global.wx = prevWx
  }
})

test('nsh-node template sets stable video id and disables adjust-position on inputs', () => {
  const wxml = fs.readFileSync(NODE_WXML, 'utf8')
  assert.match(wxml, /<video[\s\S]*?id="nsh-v-\{\{node\.id\}\}"/)
  const textarea = wxml.match(/<textarea[\s\S]*?\/>/)
  const input = wxml.match(/<input[\s\S]*?\/>/)
  assert.ok(textarea && textarea[0].includes('adjust-position="{{false}}"'))
  assert.ok(input && input[0].includes('adjust-position="{{false}}"'))
})

test('inline image store tracks data URIs, host-mounted buffer/file handles, and cleanup', () => {
  const svgBytes = new TextEncoder().encode(
    '<svg xmlns="http://www.w3.org/2000/svg" width="8" height="8"/>',
  )
  const pngBytes = new Uint8Array([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a])
  const bufferUrls = new Map()
  const files = new Map()
  const revoked = []
  const unlinked = []
  let seq = 0
  const prevWx = globalThis.wx
  globalThis.wx = {
    env: { USER_DATA_PATH: '/usr' },
    createOffscreenCanvas: () => ({ getContext: () => ({ measureText: () => ({ width: 0 }) }) }),
    createBufferURL(ab) {
      const url = `wxfile://buffer-${++seq}`
      bufferUrls.set(url, new Uint8Array(ab))
      return url
    },
    revokeBufferURL(url) {
      revoked.push(url)
      bufferUrls.delete(url)
    },
    getFileSystemManager: () => ({
      mkdirSync() {},
      writeFileSync(filePath, ab) {
        files.set(filePath, new Uint8Array(ab))
      },
      unlinkSync(filePath) {
        unlinked.push(filePath)
        files.delete(filePath)
      },
    }),
  }

  try {
    const store = createInlineImageStore(wxHost())

    // Direct data URI registration (encoded in Rust) touches neither buffer URLs nor FS.
    const smallKey = 'data:image/png;nsh-key=small'
    const smallUri = 'data:image/png;base64,iVBORw0KGgo='
    store.setUri(smallKey, smallUri)
    assert.equal(store.resolve(smallKey), smallUri)
    assert.equal(bufferUrls.size, 0)
    assert.equal(files.size, 0)

    // Raster mounts use in-memory `wx.createBufferURL` and revoke on release.
    const rasterKey = 'data:image/png;nsh-key=large-png'
    assert.equal(store.mount(rasterKey, 'png', pngBytes), true)
    const rasterSrc = store.resolve(rasterKey)
    assert.equal(rasterSrc, 'wxfile://buffer-1')
    assert.equal(bufferUrls.size, 1)
    assert.equal(files.size, 0)
    // Duplicate mount of an existing key is a no-op (no leaked second buffer URL).
    assert.equal(store.mount(rasterKey, 'png', pngBytes), true)
    assert.equal(bufferUrls.size, 1)

    store.release(rasterKey)
    assert.equal(store.resolve(rasterKey), rasterKey)
    assert.deepEqual(revoked, ['wxfile://buffer-1'])
    assert.equal(bufferUrls.size, 0)

    // SVG skips `wx.createBufferURL` (untyped buffer URLs do not render SVGs in `<image>`)
    // and writes to `USER_DATA_PATH/nsh-img/*.svg`, unlinking on clear().
    const svgKey = 'data:image/svg+xml;nsh-key=large-svg'
    assert.equal(store.mount(svgKey, 'svg', svgBytes), true)
    const svgSrc = store.resolve(svgKey)
    assert.match(svgSrc, /^\/usr\/nsh-img\/.*\.svg$/)
    assert.equal(bufferUrls.size, 0)
    assert.equal(files.size, 1)

    store.clear()
    assert.equal(store.size, 0)
    assert.equal(files.size, 0)
    assert.deepEqual(unlinked, [svgSrc])

    // Without `wx.createBufferURL`, raster payloads fall back to temp files and slice subarrays cleanly.
    delete globalThis.wx.createBufferURL
    const padded = new Uint8Array(pngBytes.length + 4)
    padded.set(pngBytes, 2)
    const fallbackStore = createInlineImageStore(wxHost())
    assert.equal(fallbackStore.mount(rasterKey, 'png', padded.subarray(2, 2 + pngBytes.length)), true)
    const fallbackSrc = fallbackStore.resolve(rasterKey)
    assert.match(fallbackSrc, /^\/usr\/nsh-img\/.*\.png$/)
    assert.deepEqual(files.get(fallbackSrc), pngBytes)
    fallbackStore.release(rasterKey)
    assert.equal(files.size, 0)

    // Failed host mount returns false so Rust falls back to `image_uri`.
    const failing = createInlineImageStore({
      mountInlineImage() {
        throw new Error('ENOSPC')
      },
    })
    assert.equal(failing.mount(svgKey, 'svg', svgBytes), false)
    assert.equal(failing.resolve(svgKey), svgKey)
  } finally {
    globalThis.wx = prevWx
  }
})

test('inline image files of a launch that was killed are cleared by the next one', () => {
  const files = new Set()
  const prevWx = globalThis.wx
  globalThis.wx = {
    env: { USER_DATA_PATH: '/usr' },
    createOffscreenCanvas: () => ({ getContext: () => ({ measureText: () => ({ width: 0 }) }) }),
    getFileSystemManager: () => ({
      rmdirSync(dir, recursive) {
        assert.equal(recursive, true)
        for (const file of files) if (file.startsWith(`${dir}/`)) files.delete(file)
      },
      mkdirSync() {},
      writeFileSync: (file) => files.add(file),
      unlinkSync: (file) => files.delete(file),
    }),
  }
  try {
    files.add('/usr/the-app-s-own.txt')
    for (let launch = 0; launch < 3; launch++) {
      // No `clear()`: the process ends without `app.stop()`.
      const store = createInlineImageStore(wxHost())
      assert.equal(store.mount('data:image/svg+xml;nsh-key=a', 'svg', new Uint8Array(8)), true)
      assert.equal(store.mount('data:image/svg+xml;nsh-key=b', 'svg', new Uint8Array(8)), true)
      assert.equal(files.size, 3)
    }
  } finally {
    globalThis.wx = prevWx
  }
})

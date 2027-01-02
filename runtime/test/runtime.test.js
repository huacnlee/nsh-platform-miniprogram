'use strict'

const test = require('node:test')
const assert = require('node:assert/strict')
const fs = require('node:fs')
const path = require('node:path')

const {
  start,
  safeAreaOf,
  createMaskUriResolver,
  MASK_DATA_URI_LIMIT,
  wxHost,
} = require('../nsh/nsh-mp.js')

const NODE_JS = path.join(__dirname, '../components/nsh-node/index.js')
const NODE_WXML = path.join(__dirname, '../components/nsh-node/index.wxml')
const NODE_WXSS = path.join(__dirname, '../components/nsh-node/index.wxss')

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

test('nsh-node template and stylesheet render tinted images via inner mask view', () => {
  const wxml = fs.readFileSync(NODE_WXML, 'utf8')
  const wxss = fs.readFileSync(NODE_WXSS, 'utf8')
  const tintedBranch = wxml.match(/<view\s+wx:elif="\{\{node\.k === 'image' && node\.tm\}\}"[\s\S]*?<\/view>/)
  assert.ok(tintedBranch, 'expected tinted image branch in nsh-node/index.wxml')
  assert.ok(tintedBranch[0].includes('{{node.s}}{{node.a || \'\'}}'))
  assert.ok(tintedBranch[0].includes('<view class="mask" style="{{node.tm}}" />'))
  assert.ok(
    wxml.indexOf("node.k === 'image' && node.tm") < wxml.indexOf("wx:elif=\"{{node.k === 'image'}}\""),
    'tinted image branch must precede plain <image> branch',
  )
  assert.match(wxss, /\.mask\s*\{[\s\S]*-webkit-mask-position:\s*center;/)
  assert.match(wxss, /\.mask\s*\{[\s\S]*mask-position:\s*center;/)
  assert.match(wxss, /\.mask\s*\{[\s\S]*-webkit-mask-repeat:\s*no-repeat;/)
  assert.match(wxss, /\.mask\s*\{[\s\S]*mask-repeat:\s*no-repeat;/)
  assert.match(wxss, /\.mask\s*\{[\s\S]*border-radius:\s*inherit;/)
})

test('wxHost().readMaskDataUri and createMaskUriResolver inline local files, cache, and fall back safely', () => {
  const prevWx = globalThis.wx
  const reads = []
  const svgB64 = Buffer.from('<svg xmlns="http://www.w3.org/2000/svg"/>').toString('base64')
  const exact64kB64 = Buffer.alloc(MASK_DATA_URI_LIMIT, 1).toString('base64')
  const over64kB64 = Buffer.alloc(MASK_DATA_URI_LIMIT + 1, 1).toString('base64')
  const files = new Map([
    ['assets/icon.svg', svgB64],
    ['/assets/direct.png', 'iVBORw0KGgo='],
    ['http://usr/nsh-img/1.svg', svgB64],
    ['http://tmp/photo.jpg', '/9j/4AAQ'],
    ['wxfile://tmp_99.webp', 'UklGRg=='],
    ['/assets/exact.png', exact64kB64],
    ['/assets/huge.png', over64kB64],
  ])
  try {
    globalThis.wx = {
      createOffscreenCanvas: () => ({ getContext: () => ({ measureText: () => ({ width: 0 }) }) }),
      getFileSystemManager: () => ({
        readFileSync(filePath, encoding) {
          reads.push([filePath, encoding])
          if (encoding !== 'base64') throw new Error('expected base64 encoding')
          if (!files.has(filePath)) throw new Error(`ENOENT: ${filePath}`)
          return files.get(filePath)
        },
      }),
    }

    const host = wxHost()
    const resolver = createMaskUriResolver(host)

    // CSS-safe URLs take the fast path with zero FS reads and zero cache entries.
    assert.equal(resolver.resolve('https://cdn.example.com/a.svg'), 'https://cdn.example.com/a.svg')
    assert.equal(
      resolver.resolve('data:image/svg+xml;base64,PHN2Zy8+'),
      'data:image/svg+xml;base64,PHN2Zy8+',
    )
    assert.equal(reads.length, 0)
    assert.equal(resolver.size, 0)

    // Leading-slash fallback: `/assets/icon.svg` fails, retries `assets/icon.svg`, and caches result.
    const iconUri = resolver.resolve('/assets/icon.svg?v=2#icon')
    assert.equal(iconUri, `data:image/svg+xml;base64,${svgB64}`)
    assert.deepEqual(reads, [
      ['/assets/icon.svg', 'base64'],
      ['assets/icon.svg', 'base64'],
    ])
    // Repeated lookup hits session cache without touching FS again.
    assert.equal(resolver.resolve('/assets/icon.svg?v=2#icon'), iconUri)
    assert.equal(reads.length, 2)

    // Direct packaged path and WeChat sandbox paths (`http://usr/...`, `http://tmp/...`, `wxfile://...`) resolve once.
    assert.equal(resolver.resolve('/assets/direct.png'), 'data:image/png;base64,iVBORw0KGgo=')
    assert.equal(resolver.resolve('/assets/direct.png'), 'data:image/png;base64,iVBORw0KGgo=')
    assert.equal(resolver.resolve('http://usr/nsh-img/1.svg'), `data:image/svg+xml;base64,${svgB64}`)
    assert.equal(resolver.resolve('http://tmp/photo.jpg'), 'data:image/jpeg;base64,/9j/4AAQ')
    assert.equal(resolver.resolve('wxfile://tmp_99.webp'), 'data:image/webp;base64,UklGRg==')

    // Exact 64 KiB file succeeds; 64 KiB + 1 file is rejected and cached as null.
    assert.equal(resolver.resolve('/assets/exact.png'), `data:image/png;base64,${exact64kB64}`)
    const readsBeforeHuge = reads.length
    assert.equal(resolver.resolve('/assets/huge.png'), null)
    assert.equal(resolver.resolve('/assets/huge.png'), null)
    assert.equal(reads.length, readsBeforeHuge + 1)

    // Unknown extension (e.g. untyped `wxfile://buffer-...`) returns null without FS I/O.
    const readsBeforeBuf = reads.length
    assert.equal(resolver.resolve('wxfile://buffer-42'), null)
    assert.equal(reads.length, readsBeforeBuf)

    // Missing/unreadable local file returns null and caches the failure.
    const readsBeforeMissing = reads.length
    assert.equal(resolver.resolve('/assets/missing.svg'), null)
    assert.equal(resolver.resolve('/assets/missing.svg'), null)
    assert.equal(reads.length, readsBeforeMissing + 2)

    // Clearing the resolver empties the cache so subsequent reads hit FS again.
    assert.ok(resolver.size > 0)
    resolver.clear()
    assert.equal(resolver.size, 0)
    const readsAfterClear = reads.length
    assert.equal(resolver.resolve('/assets/direct.png'), 'data:image/png;base64,iVBORw0KGgo=')
    assert.equal(reads.length, readsAfterClear + 1)

    // When `statSync` reports a file over 64 KiB, `readFileSync` is skipped entirely.
    const statReads = []
    globalThis.wx.getFileSystemManager = () => ({
      statSync(filePath) {
        if (filePath === '/assets/oversized.jpg') return { size: MASK_DATA_URI_LIMIT + 1, isDirectory: () => false }
        throw new Error('stat unavailable')
      },
      readFileSync(filePath) {
        statReads.push(filePath)
        return svgB64
      },
    })
    assert.equal(host.readMaskDataUri('/assets/oversized.jpg'), null)
    assert.deepEqual(statReads, [])
    assert.equal(host.readMaskDataUri('/assets/icon.svg'), `data:image/svg+xml;base64,${svgB64}`)
    assert.deepEqual(statReads, ['/assets/icon.svg'])
  } finally {
    if (prevWx === undefined) delete globalThis.wx
    else globalThis.wx = prevWx
  }
})

test('start wires host mask URI resolution into Tree and clears the cache on app.stop()', async () => {
  const reads = []
  const host = {
    instantiate: async () => ({
      instance: {
        exports: {
          memory: new WebAssembly.Memory({ initial: 1 }),
          nsh_mp_start: () => 1,
          nsh_mp_stop: () => {},
        },
      },
    }),
    device: () => ({ width: 375, height: 667, pixelRatio: 2, dark: false, os: 'ios' }),
    onThemeChange: () => () => {},
    onResize: () => () => {},
    onKeyboardHeightChange: () => () => {},
    readMaskDataUri(src) {
      reads.push(src)
      return src === '/assets/check.svg' ? 'data:image/svg+xml;base64,PHN2Zy8+' : null
    },
    now: () => 0,
    setTimeout,
    clearTimeout,
    navigateTo: () => Promise.resolve(),
    navigateBack: () => Promise.resolve(),
    setTitle: () => {},
    offscreenCanvas: () => null,
    error: (msg) => assert.fail(msg),
    log: () => {},
  }
  const page = { setData() {} }
  const app = await start(page, host, null, { mode: 'rust' })

  app.apply([
    ['c', 2, 'image'],
    ['c', 3, 'image'],
    ['i', 1, 2, null],
    ['i', 1, 3, null],
    ['s', 2, '', 'rgb(255,255,255)'],
    ['im', 2, '/assets/check.svg', 'aspectFit'],
    ['s', 3, '', 'rgb(255,255,255)'],
    ['im', 3, '/assets/missing.svg', 'aspectFit'],
  ])
  assert.equal(
    app.tree.nodes.get(2).tm,
    'background-color:rgb(255,255,255);-webkit-mask-image:url("data:image/svg+xml;base64,PHN2Zy8+");-webkit-mask-size:contain;mask-image:url("data:image/svg+xml;base64,PHN2Zy8+");mask-size:contain;',
  )
  // Unreadable image falls back cleanly to plain <image> (`tm` remains unset).
  assert.equal(app.tree.nodes.get(3).tm, undefined)
  assert.deepEqual(reads, ['/assets/check.svg', '/assets/missing.svg'])

  // Recoloring reuses cached data URI without re-reading FS.
  app.apply([['s', 2, '', 'rgb(1,2,3)']])
  assert.equal(reads.length, 2)

  // Stopping clears the session cache so any subsequent resolve reads again.
  app.stop()
  app.tree.resolveMask('/assets/check.svg')
  assert.deepEqual(reads, ['/assets/check.svg', '/assets/missing.svg', '/assets/check.svg'])
})

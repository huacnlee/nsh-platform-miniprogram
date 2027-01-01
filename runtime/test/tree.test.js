'use strict'

// `node --test runtime/test/`: the tree the render layer draws and the
// runtime against a stand-in for the Mini Program's APIs.

const test = require('node:test')
const assert = require('node:assert/strict')
const { Tree, ROOT_ID, isCssMaskSafeUrl, cssUrl, tintMaskStyle } = require('../nsh/tree.js')

test('inserts build the tree and send the root children whole', () => {
  const tree = new Tree()
  const data = tree.apply([
    ['c', 2, 'view'],
    ['c', 4, 'text'],
    ['i', 2, 4, null],
    ['i', ROOT_ID, 2, null],
    ['f', 2, 0, 0, 100, 40],
    ['t', 4, { styles: [''], runs: [['Hi', 0, 0, 17, 0]] }],
  ])
  assert.deepEqual(Object.keys(data), ['root.c'])
  assert.equal(data['root.c'][0].id, 2)
  assert.deepEqual(data['root.c'][0].f, [0, 0, 100, 40])
  assert.equal(data['root.c'][0].c[0].t.runs[0][0], 'Hi')
})

test('later changes are sent by path', () => {
  const tree = new Tree()
  tree.apply([
    ['c', 2, 'view'],
    ['c', 4, 'view'],
    ['c', 6, 'text'],
    ['i', ROOT_ID, 2, null],
    ['i', 2, 4, null],
    ['i', 2, 6, null],
  ])
  const data = tree.apply([
    ['t', 6, { styles: [''], runs: [['Count 1', 0, 0, 17, 0]] }],
    ['e', 4, 1],
  ])
  assert.deepEqual(data, {
    'root.c[0].c[1].t': { styles: [''], runs: [['Count 1', 0, 0, 17, 0]] },
    'root.c[0].c[0].p': true,
    'root.c[0].c[0].io': false,
    'root.c[0].c[0].lp': false,
  })
})

test('insert below a sibling, move, remove and delete', () => {
  const tree = new Tree()
  tree.apply([
    ['c', 2, 'view'],
    ['c', 4, 'view'],
    ['c', 6, 'view'],
    ['i', ROOT_ID, 2, null],
    ['i', ROOT_ID, 4, null],
    ['i', ROOT_ID, 6, 4],
  ])
  assert.deepEqual(tree.root.c.map((n) => n.id), [2, 6, 4])
  // A move: the child leaves its place.
  tree.apply([['i', ROOT_ID, 2, null]])
  assert.deepEqual(tree.root.c.map((n) => n.id), [6, 4, 2])
  const data = tree.apply([['r', 6], ['d', 4]])
  assert.deepEqual(data['root.c'].map((n) => n.id), [2])
  assert.equal(tree.path(6), null)
  // A detached node's changes are kept for when it is inserted again.
  assert.deepEqual(tree.apply([['s', 6, 'opacity:0.5;']]), {})
  const back = tree.apply([['i', 2, 6, null]])
  assert.equal(back['root.c[0].c'][0].s, 'opacity:0.5;')
})

test('a parent sent whole covers its descendants changes', () => {
  const tree = new Tree()
  tree.apply([
    ['c', 2, 'view'],
    ['c', 4, 'view'],
    ['i', ROOT_ID, 2, null],
    ['i', 2, 4, null],
  ])
  const data = tree.apply([
    ['c', 6, 'view'],
    ['i', 2, 6, null],
    ['s', 4, 'background-color:rgb(0,0,0);'],
  ])
  assert.deepEqual(Object.keys(data), ['root.c[0].c'])
})

test('modals are drawn over the top page, not in the view that holds them', () => {
  const tree = new Tree()
  tree.apply([
    ['c', 2, 'view'],
    ['i', ROOT_ID, 2, null],
    ['c', 4, 'modal'],
    ['i', 2, 4, null],
    ['c', 6, 'text'],
    ['i', 4, 6, null],
  ])
  assert.deepEqual(tree.nodes.get(2).c, [])
  assert.deepEqual(tree.overlays().map((n) => n.id), [4])

  tree.add([['f', 6, 0, 0, 10, 10]])
  const changed = tree.take()
  assert.equal(changed.overlays, true)
  assert.equal(changed.pages.size, 0)

  tree.add([['r', 4]])
  assert.equal(tree.take().overlays, true)
  assert.deepEqual(tree.overlays(), [])
})

test('scrolling to an offset set before still scrolls', () => {
  const tree = new Tree()
  tree.apply([['c', 2, 'scroll'], ['i', ROOT_ID, 2, null], ['st', 2, 0, 100, false]])
  assert.deepEqual(tree.nodes.get(2).so, [0, 100, false])
  tree.scrolled(2, 0, 40)
  tree.apply([['st', 2, 0, 100, false]])
  assert.notDeepEqual(tree.nodes.get(2).so, [0, 100, false])
  tree.apply([['sb', 2, 0, 10]])
  assert.equal(Math.round(tree.nodes.get(2).so[1]), 110)
})

test('video props are stored on video nodes', () => {
  const tree = new Tree()
  const patch = tree.apply([
    ['c', 2, 'video'],
    ['i', ROOT_ID, 2, null],
    ['vd', 2, { src: 'https://example.com/v.mp4', autoplay: true, controls: true, fit: 'contain' }],
  ])
  assert.equal(patch['root.c'][0].k, 'video')
  assert.equal(patch['root.c'][0].vd.src, 'https://example.com/v.mp4')
})

test('isCssMaskSafeUrl allows data and remote HTTP(S) URLs and rejects local WeChat paths', () => {
  assert.equal(isCssMaskSafeUrl('data:image/svg+xml;base64,PHN2Zy8+'), true)
  assert.equal(isCssMaskSafeUrl('data:image/svg+xml,<svg/>'), true)
  assert.equal(isCssMaskSafeUrl('https://cdn.example.com/icon.svg'), true)
  assert.equal(isCssMaskSafeUrl('http://cdn.example.com/icon.png'), true)
  assert.equal(isCssMaskSafeUrl('http://usr.example.com/icon.png'), true)
  assert.equal(isCssMaskSafeUrl('http://tmp.example.com/icon.png'), true)

  // Local package paths and WeChat sandbox/pseudo-HTTP schemes must not go raw into CSS url().
  for (const local of [
    '/assets/icon.svg',
    'assets/icon.svg',
    './assets/icon.svg',
    'wxfile://usr/nsh-img/a.svg',
    'wxfile://tmp_123.png',
    'wxfile://buffer-1',
    'bdfile://tmp/a.png',
    'wxblob://abc',
    'http://usr/nsh-img/a.svg',
    'http://usr',
    'http://tmp/photo.png',
    'http://store/icon.svg',
    'http://127.0.0.1/assets/icon.svg',
    'http://127.0.0.1:8080/icon.svg',
    'http://localhost/icon.svg',
    'data:image/svg+xml;nsh-key=abc123',
    '',
    null,
  ]) {
    assert.equal(isCssMaskSafeUrl(local), false, `expected ${JSON.stringify(local)} to be rejected`)
  }
})

test('cssUrl safely escapes quotes, backslashes, and control characters', () => {
  assert.equal(
    cssUrl('data:image/svg+xml,<svg fill="currentColor">\n\\)</svg>'),
    'url("data:image/svg+xml,<svg fill=\\"currentColor\\">\\a \\\\)</svg>")',
  )
  assert.equal(
    tintMaskStyle('rgb(255,255,255)', { src: 'https://cdn.example.com/i.png', mode: 'aspectFit' }),
    'background-color:rgb(255,255,255);-webkit-mask-image:url("https://cdn.example.com/i.png");-webkit-mask-size:contain;mask-image:url("https://cdn.example.com/i.png");mask-size:contain;',
  )
  assert.equal(
    tintMaskStyle('rgb(0,0,0)', { src: 'https://cdn.example.com/i.png', mode: 'scaleToFill' }),
    'background-color:rgb(0,0,0);-webkit-mask-image:url("https://cdn.example.com/i.png");-webkit-mask-size:100% 100%;mask-image:url("https://cdn.example.com/i.png");mask-size:100% 100%;',
  )
  assert.equal(
    tintMaskStyle('rgb(0,0,0)', { src: 'https://cdn.example.com/i.png', mode: 'center' }),
    'background-color:rgb(0,0,0);-webkit-mask-image:url("https://cdn.example.com/i.png");-webkit-mask-size:auto;mask-image:url("https://cdn.example.com/i.png");mask-size:auto;',
  )
  // Without a resolver (or when a resolver returns null or an unsafe path), local paths fall back cleanly.
  assert.equal(tintMaskStyle('rgb(255,255,255)', { src: '/assets/i.png', mode: 'aspectFit' }), null)
  assert.equal(tintMaskStyle('rgb(255,255,255)', { src: 'wxfile://usr/i.svg', mode: 'aspectFit' }), null)
  assert.equal(tintMaskStyle('rgb(255,255,255)', { src: 'http://usr/nsh-img/i.svg', mode: 'aspectFit' }), null)
  assert.equal(tintMaskStyle('rgb(255,255,255)', { src: 'http://tmp/i.png', mode: 'aspectFit' }), null)
  assert.equal(
    tintMaskStyle('rgb(255,255,255)', { src: '/assets/i.png', mode: 'aspectFit' }, () => '/assets/i.png'),
    null,
  )
  assert.equal(
    tintMaskStyle(
      'rgb(255,255,255)',
      { src: '/assets/i.png', mode: 'aspectFit' },
      () => 'data:image/png;base64,AA==',
    ),
    'background-color:rgb(255,255,255);-webkit-mask-image:url("data:image/png;base64,AA==");-webkit-mask-size:contain;mask-image:url("data:image/png;base64,AA==");mask-size:contain;',
  )
  assert.equal(tintMaskStyle(null, { src: 'https://cdn.example.com/i.png', mode: 'aspectFill' }), null)
  assert.equal(tintMaskStyle('rgb(0,0,0)', null), null)
})

test('image tintColor builds, updates, resolves local masks, and falls back to plain image', () => {
  const resolvedMap = new Map([
    ['/assets/check.svg', 'data:image/svg+xml;base64,PHN2Zy8+'],
    ['/assets/logo.png', 'data:image/png;base64,iVBORw0K'],
  ])
  const tree = new Tree({
    resolveMask: (src) => (isCssMaskSafeUrl(src) ? src : resolvedMap.get(src) || null),
  })
  // Order 1: `s` with tint arrives before `im`.
  const first = tree.apply([
    ['c', 2, 'image'],
    ['i', ROOT_ID, 2, null],
    ['s', 2, 'border-radius:8px;', 'rgb(248,251,249)'],
    ['im', 2, 'data:image/svg+xml;base64,PHN2Zy8+', 'aspectFill'],
  ])
  const img = first['root.c'][0]
  assert.equal(img.s, 'border-radius:8px;')
  assert.equal(
    img.tm,
    'background-color:rgb(248,251,249);-webkit-mask-image:url("data:image/svg+xml;base64,PHN2Zy8+");-webkit-mask-size:cover;mask-image:url("data:image/svg+xml;base64,PHN2Zy8+");mask-size:cover;',
  )

  // Updating image source/mode to a packaged asset resolves it to a data: URI in `tm`.
  const srcChanged = tree.apply([['im', 2, '/assets/check.svg', 'aspectFit']])
  assert.equal(
    srcChanged['root.c[0].tm'],
    'background-color:rgb(248,251,249);-webkit-mask-image:url("data:image/svg+xml;base64,PHN2Zy8+");-webkit-mask-size:contain;mask-image:url("data:image/svg+xml;base64,PHN2Zy8+");mask-size:contain;',
  )
  assert.equal(tree.nodes.get(2).im.src, '/assets/check.svg')

  // Updating tint color updates `tm` without losing `s`.
  const recolored = tree.apply([['s', 2, 'border-radius:8px;', 'rgba(255,255,255,0.5)']])
  assert.equal(
    recolored['root.c[0].tm'],
    'background-color:rgba(255,255,255,0.5);-webkit-mask-image:url("data:image/svg+xml;base64,PHN2Zy8+");-webkit-mask-size:contain;mask-image:url("data:image/svg+xml;base64,PHN2Zy8+");mask-size:contain;',
  )

  // Switching to an unresolvable local file clears `tm` so plain `<image>` renders instead of disappearing.
  const fallback = tree.apply([['im', 2, '/assets/unreadable.svg', 'aspectFit']])
  assert.equal(fallback['root.c[0].tm'], null)
  assert.equal(tree.nodes.get(2).im.src, '/assets/unreadable.svg')

  // Switching back to a resolvable asset restores `tm`; clearing tint clears `tm`.
  tree.apply([['im', 2, '/assets/check.svg', 'aspectFit']])
  assert.ok(tree.nodes.get(2).tm)
  const cleared = tree.apply([['s', 2, 'border-radius:8px;']])
  assert.equal(cleared['root.c[0].tm'], null)
  // Subsequent untinted style updates emit no redundant `tm` field.
  const untinted = tree.apply([['s', 2, 'opacity:0.8;']])
  assert.equal('root.c[0].tm' in untinted, false)

  // Order 2: `im` arrives before `s` with tint, and clearing `im` clears `tm`.
  tree.apply([
    ['c', 3, 'image'],
    ['i', ROOT_ID, 3, null],
    ['im', 3, '/assets/logo.png', 'scaleToFill'],
  ])
  assert.equal(tree.nodes.get(3).tm, undefined)
  const applied = tree.apply([['s', 3, '', 'rgb(1,2,3)']])
  assert.equal(
    applied['root.c[1].tm'],
    'background-color:rgb(1,2,3);-webkit-mask-image:url("data:image/png;base64,iVBORw0K");-webkit-mask-size:100% 100%;mask-image:url("data:image/png;base64,iVBORw0K");mask-size:100% 100%;',
  )
  const noSrc = tree.apply([['im', 3, null, 'aspectFill']])
  assert.equal(noSrc['root.c[1].tm'], null)

  // Zero-arg Tree leaves local paths untinted (`tm` untouched) while keeping remote/data URLs tinted.
  const plainTree = new Tree()
  plainTree.apply([
    ['c', 2, 'image'],
    ['i', ROOT_ID, 2, null],
    ['s', 2, '', 'rgb(255,255,255)'],
    ['im', 2, '/assets/local.svg', 'aspectFit'],
  ])
  assert.equal(plainTree.nodes.get(2).tm, undefined)
  const remotePatch = plainTree.apply([['im', 2, 'https://cdn.example.com/icon.svg', 'aspectFit']])
  assert.match(remotePatch['root.c[0].tm'], /url\("https:\/\/cdn\.example\.com\/icon\.svg"\)/)

  // Non-image views ignore tint without creating `tm`, and `d` clears stored tints.
  tree.apply([
    ['c', 4, 'view'],
    ['i', ROOT_ID, 4, null],
    ['s', 4, '', 'rgb(9,9,9)'],
  ])
  assert.equal(tree.nodes.get(4).tm, undefined)
  tree.apply([['d', 3], ['d', 4]])
  assert.equal(tree.tints.has(3), false)
  assert.equal(tree.tints.has(4), false)
})

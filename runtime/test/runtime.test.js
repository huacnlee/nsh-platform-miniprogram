'use strict'

const test = require('node:test')
const assert = require('node:assert/strict')
const fs = require('node:fs')
const path = require('node:path')

const { safeAreaOf } = require('../nsh/nsh-mp.js')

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

    // Source switch with the same non-default rate still re-applies rate for the new source.
    instance.data.node.vd = { src: 'https://example.com/c.mp4', autoplay: true, paused: false, rate: 1.5 }
    spec.observers['node.vd'].call(instance, instance.data.node.vd)
    assert.deepEqual(calls.slice(7), [
      ['rate', 'nsh-v-7', 1.5],
      ['play', 'nsh-v-7'],
    ])

    // Source switch back to rate 1 explicitly resets playbackRate(1) so the previous speed does not stick.
    instance.data.node.vd = { src: 'https://example.com/d.mp4', autoplay: true, paused: false, rate: 1 }
    spec.observers['node.vd'].call(instance, instance.data.node.vd)
    assert.deepEqual(calls.slice(9), [
      ['rate', 'nsh-v-7', 1],
      ['play', 'nsh-v-7'],
    ])

    // Source switch while already at default rate 1 omits redundant playbackRate(1).
    instance.data.node.vd = { src: 'https://example.com/e.mp4', autoplay: true, paused: false, rate: 1 }
    spec.observers['node.vd'].call(instance, instance.data.node.vd)
    assert.deepEqual(calls.slice(11), [['play', 'nsh-v-7']])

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

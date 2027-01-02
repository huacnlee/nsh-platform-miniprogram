'use strict'

// `node --test runtime/test/`: the tree the render layer draws and the
// runtime against a stand-in for the Mini Program's APIs.

const test = require('node:test')
const assert = require('node:assert/strict')
const { Tree, ROOT_ID } = require('../nsh/tree.js')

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

test('style op carries optional border overlay at index 4 without touching plain views', () => {
  const tree = new Tree()
  tree.apply([
    ['c', 2, 'view'],
    ['i', ROOT_ID, 2, null],
  ])
  // Borderless 3-element s op emits no bd patch key and leaves node.bd unset.
  assert.deepEqual(tree.apply([['s', 2, 'opacity:0.5;']]), {
    'root.c[0].s': 'opacity:0.5;',
  })
  assert.equal(tree.nodes.get(2).bd, undefined)

  // 5-element s op sets node.s and node.bd (slot 3 reserved as null).
  const border = 'border-top:1px solid rgb(17,34,51);border-left:1px solid rgb(17,34,51);'
  assert.deepEqual(tree.apply([['s', 2, 'border-radius:8px;', null, border]]), {
    'root.c[0].s': 'border-radius:8px;',
    'root.c[0].bd': border,
  })
  assert.equal(tree.nodes.get(2).bd, border)

  // Unchanged border value emits no redundant bd patch key.
  assert.deepEqual(tree.apply([['s', 2, 'border-radius:12px;', null, border]]), {
    'root.c[0].s': 'border-radius:12px;',
  })

  // Subsequent 3-element s op clears node.bd to null atomically.
  assert.deepEqual(tree.apply([['s', 2, 'border-radius:12px;']]), {
    'root.c[0].s': 'border-radius:12px;',
    'root.c[0].bd': null,
  })
  assert.equal(tree.nodes.get(2).bd, null)

  // Subsequent borderless s op emits no redundant bd patch key.
  assert.deepEqual(tree.apply([['s', 2, '']]), {
    'root.c[0].s': '',
  })

  // 4-element s op (tint slot present, border omitted) clears an existing border.
  tree.apply([['s', 2, '', null, border]])
  assert.deepEqual(tree.apply([['s', 2, '', 'rgb(255,0,0)']]), {
    'root.c[0].s': '',
    'root.c[0].bd': null,
  })
  assert.equal(tree.nodes.get(2).bd, null)

  // Detached nodes retain border updates until re-attached.
  tree.apply([['r', 2]])
  assert.deepEqual(tree.apply([['s', 2, 'border-radius:4px;', null, border]]), {})
  const reattached = tree.apply([['i', ROOT_ID, 2, null]])
  assert.equal(reattached['root.c'][0].s, 'border-radius:4px;')
  assert.equal(reattached['root.c'][0].bd, border)
})

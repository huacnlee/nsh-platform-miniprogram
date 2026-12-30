// Adapted from NSH 0.12.0 `nsh-platform-web/web/browser/back.js` for CommonJS.

'use strict'

function createBackHandler(module, reactive, dom, hot) {
  let listeners = []
  const press = () => {
    for (const { listener } of [...listeners].reverse()) if (listener()) return
    dom.rootCommand('back')
  }
  return {
    ...module,
    on(event, listener) {
      if (event !== 'press' && event !== 'progress') {
        throw new TypeError('BackHandler.on: the event is "press" or "progress"')
      }
      if (typeof listener !== 'function') throw new TypeError('BackHandler.on: a function')
      if (event === 'progress') return () => {}
      const entry = { listener }
      listeners.push(entry)
      if (listeners.length === 1) dom.rootProp('onBackPress', press)
      const remove = () => {
        if (!listeners.includes(entry)) return
        listeners = listeners.filter((other) => other !== entry)
        if (!listeners.length) dom.rootProp('onBackPress', undefined)
        hot?.forgetUndo(remove)
      }
      if (reactive.getOwner()) reactive.cleanup(remove)
      else hot?.undoOnRerun(remove)
      return remove
    },
  }
}

module.exports = { createBackHandler }

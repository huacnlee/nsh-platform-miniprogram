// WeChat Mini Program host-JS bridge for NSH 0.12.0 TSX apps (`feature = "browser"`).
// Wires NSH's `nsh_browser_*` WASM exports to static CommonJS module facades
// without iframes, import maps, blob URLs, or `eval`.
// See `src/browser/UPSTREAM.md` for the `longbridge/nsh@v0.12.0` (`7b4d3a7`)
// origin and per-file delta of `runtime/nsh/browser/*.js`.

'use strict'

require('./polyfills.js')

const { Values } = require('./browser/values.js')
const { createReactive } = require('./browser/reactive.js')
const { createDom } = require('./browser/dom.js')
const { createModules } = require('./browser/modules.js')
const { createComponents } = require('./browser/components.js')
const { createLists } = require('./browser/list.js')
const { createAnimation } = require('./browser/animation.js')
const { createEnvironment } = require('./browser/environment.js')
const { createI18n } = require('./browser/i18n.js')
const { createGestures } = require('./browser/gesture.js')
const { createNavigation } = require('./browser/navigation.js')
const { createResource } = require('./browser/resource.js')
const { createCanvas } = require('./browser/canvas.js')
const { createKeymap } = require('./browser/keymap.js')
const { createHost } = require('./browser/host.js')
const { configureAPIs } = require('./browser/scope.js')
const { createBackHandler } = require('./browser/back.js')

/**
 * Returns a live-delegating CommonJS proxy for a built-in NSH module specifier.
 * Reads from `globalThis.__nsh_mp_modules` dynamically on each property access so
 * cached `require(...)` references stay valid across app restarts.
 */
function createFacade(specifier) {
  const resolve = () => globalThis.__nsh_mp_modules && globalThis.__nsh_mp_modules.get(specifier)
  return new Proxy(Object.create(null), {
    get(_, key) {
      if (key === '__esModule') return true
      const ns = resolve()
      return ns ? ns[key] : undefined
    },
    has(_, key) {
      if (key === '__esModule') return true
      const ns = resolve()
      return ns ? key in ns : false
    },
    ownKeys() {
      const ns = resolve()
      return ns ? Reflect.ownKeys(ns) : []
    },
    getOwnPropertyDescriptor(_, key) {
      if (key === '__esModule') return { value: true, enumerable: false, configurable: true }
      const ns = resolve()
      if (!ns) return undefined
      const desc = Object.getOwnPropertyDescriptor(ns, key)
      return desc ? { ...desc, configurable: true } : undefined
    },
  })
}

/**
 * Returns a session-scoped instantiator for `__nsh_mp_init` CJS module factories
 * emitted by `src/cli/cjs.rs`, while passing non-factory modules (such as live
 * built-in facades) through unchanged.
 */
function createModuleInstantiator() {
  const cache = new Map()
  const instantiate = (mod) => {
    if (!mod || typeof mod.__nsh_mp_init !== 'function') return mod
    const id = mod.__nsh_mp_id
    if (id != null && cache.has(id)) return cache.get(id)
    const exp = {}
    if (id != null) cache.set(id, exp)
    try {
      mod.__nsh_mp_init(exp, instantiate)
      return exp
    } catch (error) {
      if (id != null) cache.delete(id)
      throw error
    }
  }
  return instantiate
}

/**
 * Creates a host-JS session bound to one WASM instance's `nsh_browser_*` exports.
 *
 * `player` provides:
 * - `requestPump()`: schedules an engine pump on the next microtask/tick
 * - `reportError(message)`: reports uncaught JS/bridge errors to the host
 * - `afterLayout(done)`: schedules `LayoutAnimation.configureNext` completion
 */
function createBrowserHost(player) {
  let current = null

  const imports = {
    value: (...args) => {
      if (!current) throw new Error('the browser host was not initialized')
      return current.imports.value(...args)
    },
  }

  function bind(rawWasm) {
    const passthrough = new Set(['nsh_browser_trace', 'nsh_mp_alloc', 'nsh_mp_free'])
    return Object.fromEntries(
      Object.entries(rawWasm).map(([name, value]) => [
        name,
        typeof value === 'function' && !passthrough.has(name)
          ? (...args) => {
              const app = current
              return app && app.values
                ? app.values.boundary(
                    () => value(...args),
                    () => rawWasm.nsh_browser_trace(),
                    name !== 'nsh_browser_read' && name !== 'nsh_browser_write',
                  )
                : value(...args)
            }
          : value,
      ]),
    )
  }

  async function start(rawWasm, boundWasm, deviceArgs, options = {}) {
    const {
      appId = '',
      capabilities = '',
      i18nData = null,
      loadChunkLoader = null,
      loadEntry = null,
    } = options

    let running = true
    let stopping = false
    const active = () => running
    const report = (error) => {
      try {
        player.reportError(error && error.stack ? error.stack : String(error))
      } catch {
        console.error(error)
      }
    }
    const requestPump = () => {
      if (active()) player.requestPump()
    }

    const values = new Values()
    values.trace = () => rawWasm.nsh_browser_trace()
    values.attachReactive(rawWasm, values.trace)
    values.report = report

    const cleanupStages = []
    const session = {
      values,
      imports: values.imports(() => rawWasm.memory),
      namespaces: null,
      stop() {
        if (!running || stopping) return
        stopping = true
        const failures = []
        for (const stage of cleanupStages) {
          try {
            stage()
          } catch (error) {
            failures.push(error)
          }
        }
        running = false
        values.dispose()
        if (current === session) {
          current = null
          if (globalThis.__nsh_mp_modules === session.namespaces) {
            globalThis.__nsh_mp_modules = null
            globalThis.__nsh_mp_i18n_ready = null
            globalThis.__nsh_mp_import = null
            globalThis.__nsh_mp_entry = null
          }
        }
        for (const error of failures) report(error)
      },
    }
    current = session

    const call = (op, args) => {
      if (!active()) throw new Error('the app was disposed')
      return values.boundary(
        () => values.with(args, (ids) => values.result(rawWasm.nsh_browser_call(op, ...ids))),
        values.trace,
      )
    }

    try {
      boundWasm.nsh_browser_initialize()
      const reactive = createReactive(call, active, values)
      const dom = createDom(call, values, reactive, active, requestPump)
      dom.setBase('https://miniprogram.invalid/')
      const env = createEnvironment(reactive, call, dom, requestPump)
      dom.setPlatform(env.api.platform)
      const gestures = createGestures(call, values, reactive, dom, active, requestPump)
      dom.setTouches(gestures)
      dom.rt.setup = env.setup
      dom.rt.target = () => {}
      const i18n = createI18n(reactive, call, env, requestPump)
      dom.rt.i18n = i18n.setup
      dom.rt.font = (uri, family) => {
        const name = call(404, [uri, family])
        requestPump()
        return name
      }

      let modules = null
      let components = null
      let animation = null
      let lists = null
      let host = null

      cleanupStages.push(
        () => dom.dispose(),
        () => modules && modules.dispose(),
        () => host && host.dispose(),
        () => animation && animation.dispose(),
        () => boundWasm.nsh_mp_stop && boundWasm.nsh_mp_stop(),
        () => boundWasm.nsh_browser_dispose && boundWasm.nsh_browser_dispose(),
      )

      const event = (name, args) => {
        if (!active()) return
        switch (name) {
          case 'hostEvent':
            host && host.event(...args)
            break
          case 'hostReply':
            host && host.reply(...args)
            break
          case 'bindList':
            lists && lists.bind(...args)
            break
          case 'event':
            dom.event(...args)
            break
          case 'reply':
            modules && modules.reply(...args)
            break
          case 'component':
            components && components.component(...args)
            break
          case 'children':
            components && components.children(...args)
            break
          case 'typed':
            components && components.typed(...args)
            break
          case 'render':
            components && components.render(...args)
            break
          case 'unrender':
            components && components.unrender(...args)
            break
          case 'environment':
            env.update(args[0])
            break
          case 'inputModality':
            env.setInputModality(args[0])
            break
          case 'appearance':
            env.setAppearance(args[0])
            break
          case 'tokens':
            env.changedTokens()
            break
          case 'animationsFinished':
            animation && animation.finished(args[0])
            break
          case 'registry':
            modules && modules.refresh()
            break
          default:
            throw new Error(`miniprogram browser host event is not implemented: ${name}`)
        }
      }

      call(400, [event])
      call(401, [appId, capabilities])

      if (!boundWasm.nsh_browser_start(...deviceArgs)) {
        throw new Error('browser engine startup failed')
      }

      lists = createLists(call, values, reactive, dom, active, requestPump)
      dom.rt.list = lists.render
      components = createComponents(call, values, reactive, dom, requestPump)
      modules = createModules(call, values, active, requestPump, components.make)
      dom.setMeasure((node, what) => modules.measure(node, what))
      animation = createAnimation(
        call,
        active,
        requestPump,
        env,
        (done) => player.afterLayout(done),
      )

      const nsh = modules.exports.get('nsh') ?? Object.create(null)
      const canvas = createCanvas(call, reactive, dom, active, requestPump, (op, receiver, args) =>
        modules.request(op, receiver, args),
      )
      Object.assign(nsh, animation.api, canvas, { PanResponder: gestures.PanResponder })
      const resource = createResource(call, reactive, active, requestPump)
      const computed = (fn, opts) =>
        typeof fn === 'function' && fn[Symbol.toStringTag] === 'AsyncFunction'
          ? resource.tracked(fn, opts)
          : reactive.computed(fn, opts)
      Object.assign(nsh, reactive, env.api, {
        computed,
        List: lists.render,
        mount: dom.mount,
        resource,
        keymap: createKeymap(call, reactive, dom, env.api.platform, requestPump, null),
      })
      host = createHost(call, reactive, dom, env, active, nsh.host)
      nsh.host = host.host
      configureAPIs(nsh, modules, dom, active, env)

      const base = modules.exports.get('nsh/base')
      if (base) Object.assign(base, createNavigation(reactive, dom, env, animation.api))

      const namespaces = new Map(modules.exports)
      const mobile = namespaces.get('nsh/mobile') ?? Object.create(null)
      mobile.isAvailable = false
      mobile.BackHandler = createBackHandler(mobile.BackHandler, reactive, dom, null)
      namespaces.set('nsh/mobile', mobile)
      namespaces.set('nsh', nsh)
      namespaces.set('nsh:rt', dom.rt)
      for (const [specifier, namespace] of Object.entries(env.modules)) {
        namespaces.set(specifier, namespace)
      }
      namespaces.set('nsh/i18n', i18n.api)
      namespaces.set('nsh/host', { host: nsh.host })
      namespaces.set('nsh/native', {
        nativeComponent: nsh.nativeComponent,
        nativeModule: nsh.nativeModule,
      })
      namespaces.set('nsh/keymap', { keymap: nsh.keymap })
      namespaces.set('nsh/animated', animation.api)
      namespaces.set('nsh/gesture', { PanResponder: gestures.PanResponder })
      if (!namespaces.has('nsh/desktop')) {
        namespaces.set('nsh/desktop', { isAvailable: false })
      }
      if (!namespaces.has('nsh/updater')) {
        namespaces.set('nsh/updater', {})
      }

      session.namespaces = namespaces
      globalThis.__nsh_mp_modules = namespaces

      // Extracted i18n subpackage hook called by transformed `pkg-app/bundle.js`.
      globalThis.__nsh_mp_i18n_ready = (setupFn) => {
        if (i18nData == null || typeof setupFn !== 'function') return
        setupFn(typeof i18nData === 'string' ? i18nData : JSON.stringify(i18nData))
      }

      // Session-scoped module instance cache so WeChat's persistent `require()`
      // cache re-instantiates entry, chunks, and aliases cleanly on `wx.reLaunch`.
      const instantiate = createModuleInstantiator()

      // Async dynamic chunk loader (`__nsh_import` -> `globalThis.__nsh_mp_import`).
      let chunkLoaderPromise = null
      const loadedChunks = new Map()
      globalThis.__nsh_mp_import = (id, deps = []) => {
        if (!active()) return Promise.reject(new Error('the app was disposed'))
        if (loadedChunks.has(id)) return loadedChunks.get(id)
        if (!loadChunkLoader) {
          return Promise.reject(new Error(`chunk "${id}" is not packaged`))
        }
        if (!chunkLoaderPromise) chunkLoaderPromise = Promise.resolve(loadChunkLoader())
        const promise = chunkLoaderPromise.then((loadChunk) => {
          for (const dep of deps || []) {
            if (!loadedChunks.has(dep)) {
              loadedChunks.set(dep, Promise.resolve(loadChunk(dep)).then(instantiate))
            }
          }
          return Promise.resolve(loadChunk(id)).then(instantiate)
        })
        loadedChunks.set(id, promise)
        return promise
      }

      // Run app entry module (calls `setup(...)`, `__nsh_mp_i18n_ready(...)`, `mount(...)`).
      if (typeof loadEntry === 'function') {
        const entry = await loadEntry()
        if (typeof entry === 'function') await entry()
        else instantiate(entry)
      }

      // Apply initial mount ops synchronously so first render lands immediately.
      boundWasm.nsh_mp_pump()
      return session
    } catch (error) {
      session.stop()
      throw error
    }
  }

  return {
    imports,
    bind,
    start,
    stop() {
      if (current) current.stop()
    },
  }
}

module.exports = { createBrowserHost, createFacade, createModuleInstantiator }

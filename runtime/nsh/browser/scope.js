// Adapted from NSH 0.12.0 `nsh-platform-web/web/browser/scope.js` for WeChat Mini Program.
// Public wrappers run directly in the Mini Program's CommonJS logic layer.

'use strict'

function configureAPIs(nsh, modules, dom, active, env) {
  nsh.nextTick = (callback, ...args) => {
    if (typeof callback !== 'function') throw new TypeError('nextTick: callback must be a function')
    queueMicrotask(() => {
      if (active()) callback(...args)
    })
  }
  const process = modules.exports.get('process')
  if (process) {
    process.nextTick = nsh.nextTick
    if (process.default) process.default.nextTick = nsh.nextTick
  }
  const desktop = modules.exports.get('nsh/desktop')
  const windowOpen = (props) => {
    const open = props.open
    return open === undefined || open === null ? props.defaultOpen !== false : Boolean(open)
  }
  const Window = Object.assign(
    (props) => () => (windowOpen(props) ? props.children : null),
    {
      open() {
        const error = new Error('Window.open: windows open on desktop platforms (`isAvailable`)')
        error.code = 'ERR_FEATURE_UNAVAILABLE_ON_PLATFORM'
        throw error
      },
      get: () => null,
    },
  )
  if (desktop) {
    Object.assign(desktop, {
      isAvailable: false,
      titleBar: env.titleBar,
      Window,
      currentWindow() {
        const error = new Error('currentWindow(): Mini Program renders in a single surface')
        error.code = 'ERR_FEATURE_UNAVAILABLE_ON_PLATFORM'
        throw error
      },
      windows: () => [],
      focusedWindow: () => null,
      windowState: () => null,
      displays: () => [],
      Menu: {
        setApplicationMenu() {},
        setDockMenu() {},
        setMenuBar() {},
        perform() {},
        popup: () => Promise.resolve(),
      },
      Tray: { set() {} },
      GlobalShortcut: { register: () => Promise.resolve(false), unregister() {}, unregisterAll() {} },
    })
  }

  const childless = new Set(['webview', 'video', 'screeneffect', 'screentransition'])
  for (const [name, tag] of Object.entries({
    View: 'view',
    Text: 'text',
    Scroll: 'scroll',
    Overlay: 'overlay',
    Image: 'image',
    WebView: 'webview',
    Video: 'video',
    Shader: 'shader',
    ShaderEffect: 'shadereffect',
    ShaderTransition: 'shadertransition',
    ScreenEffect: 'screeneffect',
    ScreenTransition: 'screentransition',
  })) {
    const Component = (props = {}) => {
      const node = dom.rt.element(tag)
      dom.rt.spread(node, props)
      if ('children' in props && !childless.has(tag)) dom.rt.insert(node, () => props.children)
      return node
    }
    nsh[name] = Object.assign(Component, nsh[name])
  }

  // Ensure capability probes exist even before Rust registries augment them.
  if (typeof nsh.WebView.available !== 'function') nsh.WebView.available = () => Promise.resolve(false)
  if (typeof nsh.WebView.evaluateAvailable !== 'function') {
    nsh.WebView.evaluateAvailable = () => Promise.resolve(false)
  }
  if (typeof nsh.WebView.inputAvailable !== 'function') {
    nsh.WebView.inputAvailable = () => Promise.resolve(false)
  }
  if (typeof nsh.Image.prefetch !== 'function') {
    nsh.Image.prefetch = () => Promise.resolve(false)
  }
  if (!nsh.Notifications) {
    nsh.Notifications = {
      permission: () => Promise.resolve('denied'),
      requestPermission: () => Promise.resolve('denied'),
      show: () => Promise.resolve(),
      cancel: () => {},
      on: () => () => {},
    }
  }
  if (!nsh.AudioPlayer) {
    nsh.AudioPlayer = { available: () => false }
  } else if (typeof nsh.AudioPlayer.available !== 'function') {
    nsh.AudioPlayer.available = () => true
  }

  nsh.nativeComponent = (name, spec = {}) => (props = {}) => {
    const node = dom.rt.element('native')
    dom.rt.prop(node, 'component', name)
    const own = new Set(spec.props ?? [])
    const eventNames = new Set((spec.events ?? []).map((e) => 'on' + e[0].toUpperCase() + e.slice(1)))
    const forwarded = new Proxy(props, {
      ownKeys: (target) =>
        Reflect.ownKeys(target).filter((key) => key !== 'children' && !own.has(key) && !eventNames.has(key)),
      getOwnPropertyDescriptor: () => ({ configurable: true, enumerable: true }),
    })
    dom.rt.spread(node, forwarded)
    for (const key of own) dom.rt.bindProp(node, '$' + key, () => props[key])
    if (eventNames.size) {
      dom.rt.prop(node, 'onNativeEvent', (event) => {
        const handler = props['on' + event.name[0].toUpperCase() + event.name.slice(1)]
        if (typeof handler === 'function') handler(event.data)
      })
    }
    return node
  }

  nsh.gpuView = (name, spec = {}) => (props = {}) => {
    const node = dom.rt.element('gpuview')
    dom.rt.prop(node, 'component', name)
    const own = new Set(spec.props ?? [])
    const eventNames = new Set((spec.events ?? []).map((e) => 'on' + e[0].toUpperCase() + e.slice(1)))
    const forwarded = new Proxy(props, {
      ownKeys: (target) =>
        Reflect.ownKeys(target).filter((key) => key !== 'children' && !own.has(key) && !eventNames.has(key)),
      getOwnPropertyDescriptor: () => ({ configurable: true, enumerable: true }),
    })
    dom.rt.spread(node, forwarded)
    for (const key of own) dom.rt.bindProp(node, '$' + key, () => props[key])
    if (eventNames.size) {
      dom.rt.prop(node, 'onNativeEvent', (event) => {
        const handler = props['on' + event.name[0].toUpperCase() + event.name.slice(1)]
        if (typeof handler === 'function') handler(event.data)
      })
    }
    if ('children' in props) dom.rt.insert(node, () => props.children)
    return node
  }

  nsh.nativeModule = (specifier) => {
    const namespace = modules.exports.get(specifier)
    if (!namespace) throw new Error(`unknown native module ${specifier}`)
    return namespace
  }

  const mobile = modules.exports.get('nsh/mobile') ?? {}
  mobile.InputAccessoryView = () => null
  mobile.Icon = (props) => {
    const icon = {}
    for (const key of ['svg', 'symbol']) {
      const value = props?.[key]
      if (typeof value === 'string') icon[key] = value
    }
    return icon
  }
  modules.exports.set('nsh/mobile', mobile)

  const base = modules.exports.get('nsh/base')
  if (base) {
    base.Input = (props = {}) => {
      const node = dom.rt.element('input')
      dom.rt.spread(node, props)
      return node
    }
  }
}

module.exports = { configureAPIs }

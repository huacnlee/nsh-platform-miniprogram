// Minimal standards polyfills for WeChat Mini Program's JavaScript runtime.
// Installed before NSH's host-JS bridge (`browser-host.js`) initializes.
// Pure JS + WASM-backed WHATWG `URL`, idempotent, zero DOM or `eval`.

'use strict'

const EMPTY_BYTES = new Uint8Array(0)

function utf8Encode(text) {
  const str = String(text)
  const out = []
  for (let i = 0; i < str.length; i++) {
    let cp = str.charCodeAt(i)
    if (cp >= 0xd800 && cp <= 0xdbff) {
      if (i + 1 < str.length) {
        const lo = str.charCodeAt(i + 1)
        if (lo >= 0xdc00 && lo <= 0xdfff) {
          cp = 0x10000 + ((cp - 0xd800) << 10) + (lo - 0xdc00)
          i++
        } else {
          cp = 0xfffd
        }
      } else {
        cp = 0xfffd
      }
    } else if (cp >= 0xdc00 && cp <= 0xdfff) {
      cp = 0xfffd
    }
    if (cp < 0x80) out.push(cp)
    else if (cp < 0x800) out.push(0xc0 | (cp >> 6), 0x80 | (cp & 0x3f))
    else if (cp < 0x10000) out.push(0xe0 | (cp >> 12), 0x80 | ((cp >> 6) & 0x3f), 0x80 | (cp & 0x3f))
    else {
      out.push(
        0xf0 | (cp >> 18),
        0x80 | ((cp >> 12) & 0x3f),
        0x80 | ((cp >> 6) & 0x3f),
        0x80 | (cp & 0x3f),
      )
    }
  }
  return Uint8Array.from(out)
}

function utf8EncodeInto(source, dest) {
  const str = String(source)
  let read = 0
  let written = 0
  const max = dest.length
  while (read < str.length) {
    let cp = str.charCodeAt(read)
    let units = 1
    if (cp >= 0xd800 && cp <= 0xdbff) {
      if (read + 1 < str.length) {
        const lo = str.charCodeAt(read + 1)
        if (lo >= 0xdc00 && lo <= 0xdfff) {
          cp = 0x10000 + ((cp - 0xd800) << 10) + (lo - 0xdc00)
          units = 2
        } else {
          cp = 0xfffd
        }
      } else {
        cp = 0xfffd
      }
    } else if (cp >= 0xdc00 && cp <= 0xdfff) {
      cp = 0xfffd
    }
    const need = cp < 0x80 ? 1 : cp < 0x800 ? 2 : cp < 0x10000 ? 3 : 4
    if (written + need > max) break
    if (need === 1) dest[written++] = cp
    else if (need === 2) {
      dest[written++] = 0xc0 | (cp >> 6)
      dest[written++] = 0x80 | (cp & 0x3f)
    } else if (need === 3) {
      dest[written++] = 0xe0 | (cp >> 12)
      dest[written++] = 0x80 | ((cp >> 6) & 0x3f)
      dest[written++] = 0x80 | (cp & 0x3f)
    } else {
      dest[written++] = 0xf0 | (cp >> 18)
      dest[written++] = 0x80 | ((cp >> 12) & 0x3f)
      dest[written++] = 0x80 | ((cp >> 6) & 0x3f)
      dest[written++] = 0x80 | (cp & 0x3f)
    }
    read += units
  }
  return { read, written }
}

function utf8Decode(input) {
  if (!input) return ''
  const bytes =
    input instanceof Uint8Array
      ? input
      : ArrayBuffer.isView(input)
        ? new Uint8Array(input.buffer, input.byteOffset, input.byteLength)
        : new Uint8Array(input)
  let out = ''
  for (let i = 0; i < bytes.length; ) {
    const b = bytes[i++]
    if (b < 0x80) {
      out += String.fromCharCode(b)
    } else if ((b & 0xe0) === 0xc0 && i < bytes.length) {
      const b2 = bytes[i++]
      const cp = ((b & 0x1f) << 6) | (b2 & 0x3f)
      out += cp >= 0x80 ? String.fromCharCode(cp) : '\ufffd'
    } else if ((b & 0xf0) === 0xe0 && i + 1 < bytes.length) {
      const b2 = bytes[i++]
      const b3 = bytes[i++]
      const cp = ((b & 0x0f) << 12) | ((b2 & 0x3f) << 6) | (b3 & 0x3f)
      out += cp >= 0x800 && (cp < 0xd800 || cp > 0xdfff) ? String.fromCharCode(cp) : '\ufffd'
    } else if ((b & 0xf8) === 0xf0 && i + 2 < bytes.length) {
      const b2 = bytes[i++]
      const b3 = bytes[i++]
      const b4 = bytes[i++]
      const cp = ((b & 0x07) << 18) | ((b2 & 0x3f) << 12) | ((b3 & 0x3f) << 6) | (b4 & 0x3f)
      out += cp >= 0x10000 && cp <= 0x10ffff ? String.fromCodePoint(cp) : '\ufffd'
    } else {
      out += '\ufffd'
    }
  }
  return out
}

class PolyfillTextEncoder {
  get encoding() {
    return 'utf-8'
  }
  encode(input = '') {
    return utf8Encode(input)
  }
  encodeInto(source, destination) {
    return utf8EncodeInto(source, destination)
  }
}

class PolyfillTextDecoder {
  constructor(label = 'utf-8') {
    this.encoding = String(label || 'utf-8').toLowerCase()
  }
  decode(input = new Uint8Array(0)) {
    return utf8Decode(input)
  }
}

class PolyfillAbortSignal {
  constructor() {
    this.aborted = false
    this.reason = undefined
    this.onabort = null
    this._listeners = new Set()
  }
  addEventListener(type, fn) {
    if (type === 'abort' && typeof fn === 'function') this._listeners.add(fn)
  }
  removeEventListener(type, fn) {
    if (type === 'abort') this._listeners.delete(fn)
  }
  throwIfAborted() {
    if (this.aborted) throw this.reason
  }
  static abort(reason) {
    const signal = new PolyfillAbortSignal()
    signal._trigger(reason)
    return signal
  }
  _trigger(reason) {
    if (this.aborted) return
    this.aborted = true
    this.reason =
      reason !== undefined
        ? reason
        : Object.assign(new Error('The operation was aborted.'), { name: 'AbortError' })
    const event = { type: 'abort', target: this }
    if (typeof this.onabort === 'function') this.onabort(event)
    for (const fn of [...this._listeners]) fn(event)
  }
}

class PolyfillAbortController {
  constructor() {
    this.signal = new PolyfillAbortSignal()
  }
  abort(reason) {
    this.signal._trigger(reason)
  }
}

function hexValue(code) {
  if (code >= 0x30 && code <= 0x39) return code - 0x30
  if (code >= 0x41 && code <= 0x46) return code - 0x37
  if (code >= 0x61 && code <= 0x66) return code - 0x57
  return -1
}

function encodeFormComponent(input) {
  const bytes = utf8Encode(String(input))
  let out = ''
  for (let i = 0; i < bytes.length; i++) {
    const b = bytes[i]
    if (b === 0x20) {
      out += '+'
    } else if (
      b === 0x2a ||
      b === 0x2d ||
      b === 0x2e ||
      (b >= 0x30 && b <= 0x39) ||
      (b >= 0x41 && b <= 0x5a) ||
      b === 0x5f ||
      (b >= 0x61 && b <= 0x7a)
    ) {
      out += String.fromCharCode(b)
    } else {
      out += '%' + b.toString(16).toUpperCase().padStart(2, '0')
    }
  }
  return out
}

function decodeFormComponent(input) {
  const raw = utf8Encode(String(input).replace(/\+/g, ' '))
  const bytes = []
  for (let i = 0; i < raw.length; i++) {
    if (raw[i] === 0x25 && i + 2 < raw.length) {
      const hi = hexValue(raw[i + 1])
      const lo = hexValue(raw[i + 2])
      if (hi >= 0 && lo >= 0) {
        bytes.push((hi << 4) | lo)
        i += 2
        continue
      }
    }
    bytes.push(raw[i])
  }
  return utf8Decode(Uint8Array.from(bytes))
}

class PolyfillURLSearchParams {
  constructor(init = '', onChange = null) {
    this._entries = []
    this._onChange = typeof onChange === 'function' ? onChange : null
    if (init == null || init === '') return
    if (typeof init === 'string') {
      this._parseString(init)
    } else if (init instanceof PolyfillURLSearchParams) {
      for (const [k, v] of init._entries) this._entries.push([k, v])
    } else if (typeof init === 'object' && typeof init[Symbol.iterator] === 'function') {
      for (const entry of init) {
        if (entry == null || typeof entry[Symbol.iterator] !== 'function') {
          throw new TypeError('URLSearchParams sequence elements must be iterable pairs')
        }
        const pair = [...entry]
        if (pair.length !== 2) {
          throw new TypeError('URLSearchParams sequence pairs must contain exactly two items')
        }
        this._entries.push([String(pair[0]), String(pair[1])])
      }
    } else if (typeof init === 'object') {
      for (const [k, v] of Object.entries(init)) {
        this._entries.push([String(k), String(v)])
      }
    } else {
      this._parseString(String(init))
    }
  }

  _parseString(raw) {
    const query = raw.startsWith('?') ? raw.slice(1) : raw
    if (!query) return
    for (const part of query.split('&')) {
      if (!part) continue
      const eq = part.indexOf('=')
      if (eq >= 0) {
        this._entries.push([
          decodeFormComponent(part.slice(0, eq)),
          decodeFormComponent(part.slice(eq + 1)),
        ])
      } else {
        this._entries.push([decodeFormComponent(part), ''])
      }
    }
  }

  _reset(search) {
    this._entries = []
    if (search) this._parseString(String(search))
  }

  _notify() {
    if (this._onChange) this._onChange(this.toString())
  }

  get size() {
    return this._entries.length
  }

  append(name, value) {
    this._entries.push([String(name), String(value)])
    this._notify()
  }

  delete(name, value) {
    const key = String(name)
    const matchValue = value !== undefined
    const val = matchValue ? String(value) : ''
    const next = this._entries.filter(([k, v]) => k !== key || (matchValue && v !== val))
    if (next.length !== this._entries.length) {
      this._entries = next
      this._notify()
    }
  }

  get(name) {
    const key = String(name)
    for (const [k, v] of this._entries) {
      if (k === key) return v
    }
    return null
  }

  getAll(name) {
    const key = String(name)
    const out = []
    for (const [k, v] of this._entries) {
      if (k === key) out.push(v)
    }
    return out
  }

  has(name, value) {
    const key = String(name)
    const matchValue = value !== undefined
    const val = matchValue ? String(value) : ''
    return this._entries.some(([k, v]) => k === key && (!matchValue || v === val))
  }

  set(name, value) {
    const key = String(name)
    const val = String(value)
    let found = false
    const next = []
    for (const entry of this._entries) {
      if (entry[0] === key) {
        if (!found) {
          next.push([key, val])
          found = true
        }
      } else {
        next.push(entry)
      }
    }
    if (!found) next.push([key, val])
    this._entries = next
    this._notify()
  }

  sort() {
    this._entries.sort((a, b) => (a[0] < b[0] ? -1 : a[0] > b[0] ? 1 : 0))
    this._notify()
  }

  *entries() {
    for (const [k, v] of this._entries) yield [k, v]
  }

  *keys() {
    for (const [k] of this._entries) yield k
  }

  *values() {
    for (const [, v] of this._entries) yield v
  }

  [Symbol.iterator]() {
    return this.entries()
  }

  forEach(callback, thisArg) {
    for (const [k, v] of this._entries) {
      callback.call(thisArg, v, k, this)
    }
  }

  toString() {
    return this._entries.map(([k, v]) => `${encodeFormComponent(k)}=${encodeFormComponent(v)}`).join('&')
  }
}

let activeUrlParser = null
let activeUrlSetter = null
let activeUrlOwner = null

/** Registers WHATWG URL parse/mutate callbacks (tests/runtime). */
function setUrlParser(parser, setter = null) {
  activeUrlParser = typeof parser === 'function' ? parser : null
  activeUrlSetter = typeof setter === 'function' ? setter : null
  activeUrlOwner = null
}

/**
 * Binds `PolyfillURL` to the compiled `nsh_mp_url_parse` and `nsh_mp_url_set`
 * WASM exports backed by Rust's WHATWG `url::Url` crate.
 */
function bindWasmUrlParser(rawExports) {
  if (
    !rawExports ||
    typeof rawExports.nsh_mp_url_parse !== 'function' ||
    typeof rawExports.nsh_mp_url_set !== 'function' ||
    typeof rawExports.nsh_mp_alloc !== 'function' ||
    typeof rawExports.nsh_mp_free !== 'function' ||
    !rawExports.memory
  ) {
    return false
  }
  const callUrlWasm = (buffers, invoke, errFallback) => {
    const ptrs = []
    let outPtr = 0
    let outCap = Math.max(
      512,
      buffers.reduce((sum, b) => sum + b.length, 0) + 256,
    )
    try {
      for (const bytes of buffers) {
        if (bytes.length > 0) {
          const ptr = rawExports.nsh_mp_alloc(bytes.length) >>> 0
          ptrs.push([ptr, bytes.length])
          new Uint8Array(rawExports.memory.buffer, ptr, bytes.length).set(bytes)
        } else {
          ptrs.push([0, 0])
        }
      }
      outPtr = rawExports.nsh_mp_alloc(outCap) >>> 0
      let needed = invoke(ptrs, outPtr, outCap) >>> 0
      if (needed > outCap) {
        rawExports.nsh_mp_free(outPtr, outCap)
        outPtr = 0
        outCap = needed
        outPtr = rawExports.nsh_mp_alloc(outCap) >>> 0
        needed = invoke(ptrs, outPtr, outCap) >>> 0
      }
      if (needed === 0) throw new TypeError(errFallback)
      const slice = new Uint8Array(rawExports.memory.buffer, outPtr, needed)
      const status = slice[0]
      const text = utf8Decode(slice.subarray(1, needed))
      if (status !== 0) throw new TypeError(text || errFallback)
      return JSON.parse(text)
    } finally {
      if (outPtr) rawExports.nsh_mp_free(outPtr, outCap)
      for (let i = ptrs.length - 1; i >= 0; i--) {
        if (ptrs[i][0]) rawExports.nsh_mp_free(ptrs[i][0], ptrs[i][1])
      }
    }
  }
  activeUrlOwner = rawExports
  activeUrlParser = (input, base) => {
    const inBytes = utf8Encode(input)
    const hasBase = base !== undefined ? 1 : 0
    const baseBytes = hasBase ? utf8Encode(base) : EMPTY_BYTES
    return callUrlWasm(
      [inBytes, baseBytes],
      (ptrs, outPtr, outCap) =>
        rawExports.nsh_mp_url_parse(
          ptrs[0][0],
          ptrs[0][1],
          ptrs[1][0],
          ptrs[1][1],
          hasBase,
          outPtr,
          outCap,
        ),
      `Invalid URL: ${input}`,
    )
  }
  activeUrlSetter = (href, field, value) => {
    const hrefBytes = utf8Encode(href)
    const fieldBytes = utf8Encode(field)
    const valueBytes = utf8Encode(value)
    return callUrlWasm(
      [hrefBytes, fieldBytes, valueBytes],
      (ptrs, outPtr, outCap) =>
        rawExports.nsh_mp_url_set(
          ptrs[0][0],
          ptrs[0][1],
          ptrs[1][0],
          ptrs[1][1],
          ptrs[2][0],
          ptrs[2][1],
          outPtr,
          outCap,
        ),
      `Invalid URL: ${href}`,
    )
  }
  return true
}

/** Releases the bound WASM URL parser when `rawExports` stops. */
function unbindWasmUrlParser(rawExports) {
  if (!rawExports || activeUrlOwner === rawExports) {
    activeUrlParser = null
    activeUrlSetter = null
    activeUrlOwner = null
  }
}

function parseUrlParts(input, base) {
  if (!activeUrlParser) {
    throw new TypeError('URL parser requires the NSH WebAssembly runtime to be initialized')
  }
  return activeUrlParser(String(input), base === undefined ? undefined : String(base))
}

function setUrlPart(href, field, value) {
  if (!activeUrlSetter) {
    throw new TypeError('URL parser requires the NSH WebAssembly runtime to be initialized')
  }
  return activeUrlSetter(String(href), String(field), String(value))
}

class PolyfillURL {
  constructor(input, base) {
    this._parts = parseUrlParts(input, base)
    this._searchParams = new PolyfillURLSearchParams(this._parts.search, (serialized) => {
      this._parts = setUrlPart(this._parts.href, 'search', serialized)
    })
  }

  static canParse(input, base) {
    try {
      parseUrlParts(input, base)
      return true
    } catch {
      return false
    }
  }

  static parse(input, base) {
    try {
      return new PolyfillURL(input, base)
    } catch {
      return null
    }
  }

  get href() {
    return this._parts.href
  }
  set href(value) {
    this._parts = parseUrlParts(value, undefined)
    this._searchParams._reset(this._parts.search)
  }

  get origin() {
    return this._parts.origin
  }

  get protocol() {
    return this._parts.protocol
  }
  set protocol(value) {
    try {
      this._parts = setUrlPart(this._parts.href, 'protocol', value)
    } catch {}
  }

  get username() {
    return this._parts.username
  }
  set username(value) {
    try {
      this._parts = setUrlPart(this._parts.href, 'username', value)
    } catch {}
  }

  get password() {
    return this._parts.password
  }
  set password(value) {
    try {
      this._parts = setUrlPart(this._parts.href, 'password', value)
    } catch {}
  }

  get host() {
    return this._parts.host
  }
  set host(value) {
    try {
      this._parts = setUrlPart(this._parts.href, 'host', value)
    } catch {}
  }

  get hostname() {
    return this._parts.hostname
  }
  set hostname(value) {
    try {
      this._parts = setUrlPart(this._parts.href, 'hostname', value)
    } catch {}
  }

  get port() {
    return this._parts.port
  }
  set port(value) {
    try {
      this._parts = setUrlPart(this._parts.href, 'port', value)
    } catch {}
  }

  get pathname() {
    return this._parts.pathname
  }
  set pathname(value) {
    try {
      this._parts = setUrlPart(this._parts.href, 'pathname', value)
    } catch {}
  }

  get search() {
    return this._parts.search
  }
  set search(value) {
    try {
      this._parts = setUrlPart(this._parts.href, 'search', value)
      this._searchParams._reset(this._parts.search)
    } catch {}
  }

  get searchParams() {
    return this._searchParams
  }

  get hash() {
    return this._parts.hash
  }
  set hash(value) {
    try {
      this._parts = setUrlPart(this._parts.href, 'hash', value)
    } catch {}
  }

  toString() {
    return this.href
  }

  toJSON() {
    return this.href
  }
}

function polyfillFetch() {
  return Promise.reject(
    new Error(
      'fetch() is not implemented by nsh-platform-miniprogram yet; use wx.request or a custom adapter',
    ),
  )
}

class PolyfillWebSocket {
  constructor() {
    throw new Error(
      'WebSocket is not implemented by nsh-platform-miniprogram yet; use wx.connectSocket or a custom adapter',
    )
  }
}

function concatBlobParts(parts) {
  const chunks = []
  let total = 0
  for (const part of parts || []) {
    let bytes
    if (part instanceof PolyfillBlob) bytes = part._bytes
    else if (part instanceof Uint8Array) bytes = part
    else if (ArrayBuffer.isView(part)) bytes = new Uint8Array(part.buffer, part.byteOffset, part.byteLength)
    else if (part instanceof ArrayBuffer) bytes = new Uint8Array(part)
    else bytes = utf8Encode(String(part))
    chunks.push(bytes)
    total += bytes.byteLength
  }
  const merged = new Uint8Array(total)
  let offset = 0
  for (const chunk of chunks) {
    merged.set(chunk, offset)
    offset += chunk.byteLength
  }
  return merged
}

class PolyfillBlob {
  constructor(parts = [], options = {}) {
    this._bytes = concatBlobParts(parts)
    this.type = options && options.type ? String(options.type).toLowerCase() : ''
  }
  get size() {
    return this._bytes.byteLength
  }
  arrayBuffer() {
    return Promise.resolve(this._bytes.slice().buffer)
  }
  bytes() {
    return Promise.resolve(this._bytes.slice())
  }
  text() {
    return Promise.resolve(utf8Decode(this._bytes))
  }
  slice(start = 0, end = this.size, contentType = '') {
    return new PolyfillBlob([this._bytes.slice(start, end)], { type: contentType })
  }
}

class PolyfillFile extends PolyfillBlob {
  constructor(parts, name, options = {}) {
    super(parts, options)
    this.name = String(name)
    this.lastModified =
      options && options.lastModified !== undefined ? Number(options.lastModified) : Date.now()
  }
}

class PolyfillWeakRef {
  constructor(target) {
    this._target = target
  }
  deref() {
    return this._target
  }
}

class PolyfillFinalizationRegistry {
  constructor() {}
  register() {}
  unregister() {
    return false
  }
}

/** Installs missing globals on `target` (defaults to `globalThis`). */
function installPolyfills(target = globalThis) {
  if (typeof target.TextEncoder === 'undefined') target.TextEncoder = PolyfillTextEncoder
  if (typeof target.TextDecoder === 'undefined') target.TextDecoder = PolyfillTextDecoder
  if (typeof target.queueMicrotask === 'undefined') {
    target.queueMicrotask = (fn) => {
      Promise.resolve().then(fn)
    }
  }
  if (typeof target.performance === 'undefined' || typeof target.performance.now !== 'function') {
    const origin = Date.now()
    target.performance = { timeOrigin: origin, now: () => Date.now() - origin }
  }
  if (typeof target.AbortSignal === 'undefined') target.AbortSignal = PolyfillAbortSignal
  if (typeof target.AbortController === 'undefined') target.AbortController = PolyfillAbortController
  if (typeof target.URLSearchParams === 'undefined') target.URLSearchParams = PolyfillURLSearchParams
  if (typeof target.URL === 'undefined') target.URL = PolyfillURL
  if (typeof target.fetch === 'undefined') target.fetch = polyfillFetch
  if (typeof target.WebSocket === 'undefined') target.WebSocket = PolyfillWebSocket
  if (typeof target.Blob === 'undefined') target.Blob = PolyfillBlob
  if (typeof target.File === 'undefined') target.File = PolyfillFile
  if (typeof target.WeakRef === 'undefined') target.WeakRef = PolyfillWeakRef
  if (typeof target.FinalizationRegistry === 'undefined') {
    target.FinalizationRegistry = PolyfillFinalizationRegistry
  }
  if (target.Object && typeof target.Object.hasOwn !== 'function') {
    target.Object.hasOwn = (obj, prop) => Object.prototype.hasOwnProperty.call(obj, prop)
  }
  return target
}

installPolyfills(globalThis)

module.exports = {
  installPolyfills,
  setUrlParser,
  bindWasmUrlParser,
  unbindWasmUrlParser,
  utf8Encode,
  utf8EncodeInto,
  utf8Decode,
  PolyfillTextEncoder,
  PolyfillTextDecoder,
  PolyfillAbortSignal,
  PolyfillAbortController,
  PolyfillURLSearchParams,
  PolyfillURL,
  polyfillFetch,
  PolyfillWebSocket,
  PolyfillBlob,
  PolyfillFile,
}

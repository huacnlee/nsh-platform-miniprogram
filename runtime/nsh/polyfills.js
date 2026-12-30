// Minimal standards polyfills for WeChat Mini Program's JavaScript runtime.
// Installed before NSH's host-JS bridge (`browser-host.js`) initializes.
// Pure JS, idempotent, zero DOM or `eval` dependencies.

'use strict'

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
    this.reason = reason !== undefined ? reason : Object.assign(new Error('The operation was aborted.'), { name: 'AbortError' })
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
  utf8Encode,
  utf8EncodeInto,
  utf8Decode,
  PolyfillTextEncoder,
  PolyfillTextDecoder,
  PolyfillAbortSignal,
  PolyfillAbortController,
  PolyfillBlob,
  PolyfillFile,
}

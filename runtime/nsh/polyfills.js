// Minimal standards helpers for WeChat Mini Program's JavaScript runtime:
// UTF-8 encoding/decoding and a pure-JS `URL` polyfill backing `nsh_mp.parse_url`.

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

function normalizePath(path) {
  const parts = path.split('/')
  const stack = []
  for (const part of parts) {
    if (part === '' || part === '.') continue
    if (part === '..') stack.pop()
    else stack.push(part)
  }
  const trailing = path.endsWith('/') && stack.length > 0 ? '/' : ''
  return '/' + stack.join('/') + trailing
}

const URL_RE = /^([a-zA-Z][a-zA-Z0-9+.-]*):(?:\/\/([^/?#]*))?([^?#]*)(\?[^#]*)?(#.*)?$/

class PolyfillURL {
  constructor(input, base) {
    const raw = String(input)
    let match = URL_RE.exec(raw)
    if (!match) {
      if (base === undefined) throw new TypeError(`Invalid URL: ${raw}`)
      const baseUrl = base instanceof PolyfillURL ? base : new PolyfillURL(base)
      if (raw.startsWith('//')) {
        match = URL_RE.exec(`${baseUrl.protocol}${raw}`)
      } else if (raw.startsWith('/')) {
        match = URL_RE.exec(`${baseUrl.protocol}//${baseUrl.host}${raw}`)
      } else if (raw.startsWith('?')) {
        match = URL_RE.exec(`${baseUrl.protocol}//${baseUrl.host}${baseUrl.pathname}${raw}`)
      } else if (raw.startsWith('#')) {
        match = URL_RE.exec(`${baseUrl.protocol}//${baseUrl.host}${baseUrl.pathname}${baseUrl.search}${raw}`)
      } else {
        const dir = baseUrl.pathname.slice(0, baseUrl.pathname.lastIndexOf('/') + 1)
        match = URL_RE.exec(`${baseUrl.protocol}//${baseUrl.host}${dir}${raw}`)
      }
      if (!match) throw new TypeError(`Invalid URL: ${raw}`)
    }
    this.protocol = `${match[1].toLowerCase()}:`
    const authority = match[2] || ''
    const at = authority.lastIndexOf('@')
    const hostPort = at >= 0 ? authority.slice(at + 1) : authority
    const creds = at >= 0 ? authority.slice(0, at) : ''
    const colonCreds = creds.indexOf(':')
    this.username = colonCreds >= 0 ? creds.slice(0, colonCreds) : creds
    this.password = colonCreds >= 0 ? creds.slice(colonCreds + 1) : ''
    const colonHost = hostPort.lastIndexOf(':')
    if (colonHost >= 0 && !hostPort.endsWith(']')) {
      this.hostname = hostPort.slice(0, colonHost)
      this.port = hostPort.slice(colonHost + 1)
    } else {
      this.hostname = hostPort
      this.port = ''
    }
    this.host = this.port ? `${this.hostname}:${this.port}` : this.hostname
    this.origin = this.host ? `${this.protocol}//${this.host}` : 'null'
    const hasAuthority = match[2] !== undefined
    const rawPath = match[3] || (hasAuthority ? '/' : '')
    this.pathname = hasAuthority ? normalizePath(rawPath) : rawPath
    this.search = match[4] || ''
    this.hash = match[5] || ''
  }
  get href() {
    const auth = this.username ? `${this.username}${this.password ? ':' + this.password : ''}@` : ''
    const authority = this.host || this.protocol === 'file:' ? `//${auth}${this.host}` : ''
    return `${this.protocol}${authority}${this.pathname}${this.search}${this.hash}`
  }
  toString() {
    return this.href
  }
  toJSON() {
    return this.href
  }
}

function installPolyfills(target = globalThis) {
  if (typeof target.URL === 'undefined') target.URL = PolyfillURL
  return target
}

installPolyfills(globalThis)

module.exports = { installPolyfills, utf8Encode, utf8Decode, PolyfillURL }

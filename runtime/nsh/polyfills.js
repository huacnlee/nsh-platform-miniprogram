// Minimal UTF-8 helpers for WeChat Mini Program's JavaScript runtime.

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

module.exports = { utf8Encode, utf8Decode }

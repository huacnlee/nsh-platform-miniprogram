//! What a WebAssembly module imports, read from its import section, and
//! the check that the runtime (`runtime/nsh/nsh-mp.js`) provides each: a
//! module built against a newer NSH may ask its host for more, and a
//! missing import only fails when the Mini Program loads it.

use anyhow::{Context as _, bail};

/// What `nsh-mp.js` provides, by module and name.
pub(crate) const PROVIDED: &[(&str, &str)] = &[
    ("nsh", "now_ms"),
    ("nsh", "date_now_ms"),
    ("nsh", "local_offset"),
    ("nsh_mp", "submit"),
    ("nsh_mp", "request_frame"),
    ("nsh_mp", "schedule"),
    ("nsh_mp", "report_error"),
    ("nsh_mp", "measure_text"),
    ("nsh_mp", "log"),
    ("nsh_mp", "image_uri"),
    ("nsh_mp", "image_mount"),
    ("nsh_mp", "release_image"),
    // Host-JS bridge & WeChat capability imports (`feature = "browser"`).
    ("nsh_mp", "request_pump"),
    ("nsh_mp", "storage_load"),
    ("nsh_mp", "storage_set"),
    ("nsh_mp", "storage_remove"),
    ("nsh_mp", "storage_clear"),
    ("nsh_mp", "clipboard_get"),
    ("nsh_mp", "clipboard_set"),
    ("nsh_mp", "pick_media"),
    ("nsh_mp", "audio_cmd"),
    // NSH host-JS value channel (`src/browser/values.rs`).
    ("nsh_browser", "value"),
];

fn leb(bytes: &[u8], at: &mut usize) -> anyhow::Result<u32> {
    let mut value = 0u32;
    let mut shift = 0;
    loop {
        let byte = *bytes.get(*at).context("truncated module")?;
        *at += 1;
        value |= u32::from(byte & 0x7f) << shift;
        if byte & 0x80 == 0 {
            return Ok(value);
        }
        shift += 7;
        if shift > 28 {
            bail!("malformed module");
        }
    }
}

fn name(bytes: &[u8], at: &mut usize) -> anyhow::Result<String> {
    let len = leb(bytes, at)? as usize;
    let s = bytes.get(*at..*at + len).context("truncated module")?;
    *at += len;
    Ok(String::from_utf8_lossy(s).into_owned())
}

/// The functions `module` imports, as `(module, name)`.
pub(crate) fn imports(module: &[u8]) -> anyhow::Result<Vec<(String, String)>> {
    if module.get(..4) != Some(b"\0asm") {
        bail!("not a WebAssembly module");
    }
    let mut at = 8;
    while at < module.len() {
        let id = module[at];
        at += 1;
        let size = leb(module, &mut at)? as usize;
        let end = at + size;
        if id == 2 {
            let mut out = Vec::new();
            let count = leb(module, &mut at)?;
            for _ in 0..count {
                let m = name(module, &mut at)?;
                let n = name(module, &mut at)?;
                let kind = *module.get(at).context("truncated module")?;
                at += 1;
                match kind {
                    // A function: its type index.
                    0 => {
                        leb(module, &mut at)?;
                        out.push((m, n));
                    }
                    // A table: element type and limits.
                    1 => {
                        at += 1;
                        limits(module, &mut at)?;
                    }
                    2 => limits(module, &mut at)?,
                    // A global: value type and mutability.
                    3 => at += 2,
                    // A tag: attribute and type index.
                    4 => {
                        at += 1;
                        leb(module, &mut at)?;
                    }
                    _ => bail!("unknown import kind {kind}"),
                }
            }
            return Ok(out);
        }
        at = end;
    }
    Ok(Vec::new())
}

fn limits(bytes: &[u8], at: &mut usize) -> anyhow::Result<()> {
    let flags = *bytes.get(*at).context("truncated module")?;
    *at += 1;
    leb(bytes, at)?;
    if flags & 1 != 0 {
        leb(bytes, at)?;
    }
    Ok(())
}

/// Returns all exported symbol names from `module`.
pub(crate) fn exports(module: &[u8]) -> anyhow::Result<Vec<String>> {
    if module.get(..4) != Some(b"\0asm") {
        bail!("not a WebAssembly module");
    }
    let mut at = 8;
    while at < module.len() {
        let id = module[at];
        at += 1;
        let size = leb(module, &mut at)? as usize;
        let end = at + size;
        if id == 7 {
            let mut out = Vec::new();
            let count = leb(module, &mut at)?;
            for _ in 0..count {
                let export = name(module, &mut at)?;
                let _kind = *module.get(at).context("truncated module")?;
                at += 1;
                leb(module, &mut at)?;
                out.push(export);
            }
            return Ok(out);
        }
        at = end;
    }
    Ok(Vec::new())
}

/// Fails on imports the runtime does not provide.
pub(crate) fn check(imports: &[(String, String)]) -> anyhow::Result<()> {
    let missing: Vec<String> = imports
        .iter()
        .filter(|(m, n)| !PROVIDED.contains(&(m.as_str(), n.as_str())))
        .map(|(m, n)| format!("{m}.{n}"))
        .collect();
    if !missing.is_empty() {
        bail!(
            "the module imports what this platform's runtime does not provide: {} \
             (an NSH newer than this platform asks its host for more: add them to \
             runtime/nsh/nsh-mp.js and wasm.rs's PROVIDED)",
            missing.join(", ")
        );
    }
    Ok(())
}

/// Verifies that a TSX runner module exports the required `nsh_browser_*`
/// and `nsh_mp_*` entry points.
pub(crate) fn check_tsx_exports(exported: &[String]) -> anyhow::Result<()> {
    const REQUIRED: &[&str] = &[
        "memory",
        "nsh_mp_alloc",
        "nsh_mp_free",
        "nsh_mp_init",
        "nsh_mp_stop",
        "nsh_mp_pump",
        "nsh_mp_frame",
        "nsh_mp_url_parse",
        "nsh_mp_url_set",
        "nsh_browser_initialize",
        "nsh_browser_dispose",
        "nsh_browser_trace",
        "nsh_browser_call",
        "nsh_browser_read",
        "nsh_browser_write",
        "nsh_browser_start",
    ];
    let missing: Vec<&str> = REQUIRED
        .iter()
        .copied()
        .filter(|sym| !exported.iter().any(|e| e == sym))
        .collect();
    if !missing.is_empty() {
        bail!(
            "the TSX WebAssembly module is missing required exports: {}",
            missing.join(", ")
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A module importing `nsh.now_ms: () -> f64`, `nsh_browser.value`, and a memory.
    const MODULE: &[u8] = &[
        0, b'a', b's', b'm', 1, 0, 0, 0, // header
        1, 5, 1, 0x60, 0, 1, 0x7c, // type section: () -> f64
        2, 45, 3, // import section, three imports
        3, b'n', b's', b'h', 6, b'n', b'o', b'w', b'_', b'm', b's', 0, 0, // func 0
        11, b'n', b's', b'h', b'_', b'b', b'r', b'o', b'w', b's', b'e', b'r', 5, b'v', b'a', b'l',
        b'u', b'e', 0, 0, // func 1
        3, b'e', b'n', b'v', 3, b'm', b'e', b'm', 2, 0, 1, // memory, min 1
        7, 10, 1, // export section: 1 export
        6, b'm', b'e', b'm', b'o', b'r', b'y', 2, 0, // memory 0
    ];

    #[test]
    fn reads_the_imported_functions() {
        let imports = imports(MODULE).unwrap();
        assert_eq!(
            imports,
            [
                ("nsh".to_owned(), "now_ms".to_owned()),
                ("nsh_browser".to_owned(), "value".to_owned()),
            ]
        );
        check(&imports).unwrap();
        let unknown = [("nsh".to_owned(), "vibrate".to_owned())];
        assert!(
            check(&unknown)
                .unwrap_err()
                .to_string()
                .contains("nsh.vibrate")
        );
        assert_eq!(exports(MODULE).unwrap(), ["memory"]);
    }
}

//! WHATWG URL parsing and component mutation backed by Rust's `url` crate for
//! Mini Program TSX apps where `globalThis.URL` is absent.

use serde_json::json;
use url::Url;

fn serialize_url(parsed: &Url) -> String {
    let protocol = format!("{}:", parsed.scheme());
    let hostname = parsed.host_str().unwrap_or("");
    let port = parsed
        .port()
        .map_or_else(String::new, |port| port.to_string());
    let host = if port.is_empty() {
        hostname.to_owned()
    } else {
        format!("{hostname}:{port}")
    };
    let search = match parsed.query() {
        Some(q) if !q.is_empty() => format!("?{q}"),
        _ => String::new(),
    };
    let hash = match parsed.fragment() {
        Some(f) if !f.is_empty() => format!("#{f}"),
        _ => String::new(),
    };
    json!({
        "href": parsed.as_str(),
        "origin": parsed.origin().ascii_serialization(),
        "protocol": protocol,
        "username": parsed.username(),
        "password": parsed.password().unwrap_or(""),
        "host": host,
        "hostname": hostname,
        "port": port,
        "pathname": parsed.path(),
        "search": search,
        "hash": hash,
    })
    .to_string()
}

fn split_host_port(value: &str) -> (&str, Option<&str>) {
    if value.starts_with('[') {
        if let Some(end) = value.find(']') {
            let rest = &value[end + 1..];
            if let Some(port) = rest.strip_prefix(':') {
                return (&value[..=end], Some(port));
            }
        }
        return (value, None);
    }
    if let Some((host, port)) = value.rsplit_once(':')
        && !host.contains(':')
    {
        return (host, Some(port));
    }
    (value, None)
}

/// Parses `input` (optionally resolved against `base`) according to the WHATWG
/// URL standard and returns its normalized components as JSON.
pub(crate) fn parse_url_json(input: &str, base: Option<&str>) -> Result<String, String> {
    let parsed = match base {
        Some(base_str) => {
            let base_url = Url::parse(base_str).map_err(|e| format!("Invalid base URL: {e}"))?;
            base_url
                .join(input)
                .map_err(|e| format!("Invalid URL: {e}"))?
        }
        None => Url::parse(input).map_err(|e| format!("Invalid URL: {e}"))?,
    };
    Ok(serialize_url(&parsed))
}

/// Mutates one WHATWG URL component (`protocol`, `username`, `password`,
/// `host`, `hostname`, `port`, `pathname`, `search`, `hash`) on `href` using
/// `url::Url`'s typed setters so delimiters are percent-encoded or rejected
/// instead of hijacking adjacent components.
pub(crate) fn set_url_part_json(href: &str, field: &str, value: &str) -> Result<String, String> {
    let mut parsed = Url::parse(href).map_err(|e| format!("Invalid URL: {e}"))?;
    match field {
        "protocol" => {
            let scheme = value.split(':').next().unwrap_or("");
            let _ = parsed.set_scheme(scheme);
        }
        "username" => {
            let _ = parsed.set_username(value);
        }
        "password" => {
            let _ = parsed.set_password(if value.is_empty() { None } else { Some(value) });
        }
        "host" => {
            if !value.is_empty() && !value.contains(['/', '\\', '?', '#', '@']) {
                let (host_part, port_part) = split_host_port(value);
                let mut candidate = parsed.clone();
                if candidate.set_host(Some(host_part)).is_ok() {
                    let port_ok = match port_part {
                        None => true,
                        Some("") => candidate.set_port(None).is_ok(),
                        Some(p) => p
                            .parse::<u16>()
                            .ok()
                            .is_some_and(|n| candidate.set_port(Some(n)).is_ok()),
                    };
                    if port_ok {
                        parsed = candidate;
                    }
                }
            }
        }
        "hostname" => {
            if !value.is_empty()
                && !value.contains(['/', '\\', '?', '#', '@'])
                && split_host_port(value).1.is_none()
            {
                let _ = parsed.set_host(Some(value));
            }
        }
        "port" => {
            if value.is_empty() {
                let _ = parsed.set_port(None);
            } else if let Ok(port) = value.parse::<u16>() {
                let _ = parsed.set_port(Some(port));
            }
        }
        "pathname" => {
            if !parsed.cannot_be_a_base() {
                parsed.set_path(value);
            }
        }
        "search" => {
            let query = value.strip_prefix('?').unwrap_or(value);
            parsed.set_query(if query.is_empty() { None } else { Some(query) });
        }
        "hash" => {
            let frag = value.strip_prefix('#').unwrap_or(value);
            parsed.set_fragment(if frag.is_empty() { None } else { Some(frag) });
        }
        _ => return Err(format!("unknown URL field: {field}")),
    }
    Ok(serialize_url(&parsed))
}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::*;

    fn parse(input: &str, base: Option<&str>) -> Value {
        serde_json::from_str(&parse_url_json(input, base).unwrap()).unwrap()
    }

    fn set_part(href: &str, field: &str, value: &str) -> Value {
        serde_json::from_str(&set_url_part_json(href, field, value).unwrap()).unwrap()
    }

    #[test]
    fn whatwg_normalization_and_security_cases() {
        // 1. Percent-encoded dot segments collapse per WHATWG URL.
        let dot = parse("https://e.com/a/%2e%2e/secret", None);
        assert_eq!(dot["href"], "https://e.com/secret");
        assert_eq!(dot["pathname"], "/secret");

        // 2. Embedded scheme/double-slash in path is preserved verbatim.
        let proxy = parse("https://proxy.example/https://img.example/a.png", None);
        assert_eq!(
            proxy["href"],
            "https://proxy.example/https://img.example/a.png"
        );
        assert_eq!(proxy["pathname"], "/https://img.example/a.png");

        // 3. Backslash terminates authority for special schemes (cannot hijack host).
        let backslash = parse(r"https://good.example\@evil.example/x", None);
        assert_eq!(backslash["hostname"], "good.example");
        assert_eq!(backslash["host"], "good.example");
        assert_eq!(backslash["origin"], "https://good.example");
        assert_eq!(backslash["pathname"], "/@evil.example/x");

        // 4. Uppercase host is lowercased and default port 443 is stripped.
        let upper = parse("https://EXAMPLE.com:443/a", None);
        assert_eq!(upper["href"], "https://example.com/a");
        assert_eq!(upper["hostname"], "example.com");
        assert_eq!(upper["port"], "");
        assert_eq!(upper["origin"], "https://example.com");

        // 5. Invalid port and whitespace in host are rejected.
        assert!(parse_url_json("https://e.com:abc/", None).is_err());
        assert!(parse_url_json("https://a b/", None).is_err());

        // 6. Empty relative reference preserves base path and query.
        let empty_rel = parse("", Some("https://e.com/a?b"));
        assert_eq!(empty_rel["href"], "https://e.com/a?b");
        assert_eq!(empty_rel["pathname"], "/a");
        assert_eq!(empty_rel["search"], "?b");

        // Empty base string fails.
        assert!(parse_url_json("/a", Some("")).is_err());

        // Empty `?` / `#` leave `search` and `hash` empty per WHATWG spec.
        let bare = parse("https://e.com/?#", None);
        assert_eq!(bare["search"], "");
        assert_eq!(bare["hash"], "");
    }

    #[test]
    fn url_component_setters_prevent_injection_and_encode_delimiters() {
        let base = "https://example.com/a?x=1#top";

        // pathname percent-encodes `?` and `#`, preserving search and hash.
        let p = set_part(base, "pathname", "b?c=2#d");
        assert_eq!(p["href"], "https://example.com/b%3Fc=2%23d?x=1#top");
        assert_eq!(p["pathname"], "/b%3Fc=2%23d");
        assert_eq!(p["search"], "?x=1");
        assert_eq!(p["hash"], "#top");

        // username percent-encodes `/` instead of hijacking hostname.
        let u = set_part(base, "username", "u/evil");
        assert_eq!(u["href"], "https://u%2Fevil@example.com/a?x=1#top");
        assert_eq!(u["hostname"], "example.com");
        assert_eq!(u["username"], "u%2Fevil");

        // protocol parses only up to `:` and never hijacks hostname.
        let proto = set_part(base, "protocol", "http://evil.com");
        assert_eq!(proto["href"], "http://example.com/a?x=1#top");
        assert_eq!(proto["protocol"], "http:");
        assert_eq!(proto["hostname"], "example.com");

        // hostname rejects `:port` and `/path` injections.
        let hn_port = set_part(base, "hostname", "evil.com:9999");
        assert_eq!(hn_port["href"], base);
        let hn_path = set_part(base, "hostname", "evil.com/p");
        assert_eq!(hn_path["pathname"], "/a");
        assert_eq!(hn_path["hostname"], "example.com");

        // host accepts `hostname:port` and rejects `/path`.
        let h_ok = set_part(base, "host", "other.com:8080");
        assert_eq!(h_ok["href"], "https://other.com:8080/a?x=1#top");
        let h_bad = set_part(base, "host", "other.com/p");
        assert_eq!(h_bad["href"], base);

        // port accepts digits, strips default port, and rejects `/path`.
        let port_bad = set_part(base, "port", "8080/p");
        assert_eq!(port_bad["href"], base);
        let port_ok = set_part(base, "port", "8443");
        assert_eq!(port_ok["href"], "https://example.com:8443/a?x=1#top");
        let port_default = set_part("https://example.com:8443/a", "port", "443");
        assert_eq!(port_default["href"], "https://example.com/a");
        assert_eq!(port_default["port"], "");

        // search percent-encodes `#`, preserving hash.
        let s = set_part(base, "search", "?k=2#evil");
        assert_eq!(s["href"], "https://example.com/a?k=2%23evil#top");
        assert_eq!(s["search"], "?k=2%23evil");
        assert_eq!(s["hash"], "#top");

        // Empty search clears query.
        let s_empty = set_part(base, "search", "");
        assert_eq!(s_empty["href"], "https://example.com/a#top");
        assert_eq!(s_empty["search"], "");
    }
}

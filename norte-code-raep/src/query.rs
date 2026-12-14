//! Reading a URL query string without losing repeated keys.

/// Splits `raw` into its decoded `key=value` pairs, in order.
///
/// A key with no `=` is kept with an empty value. A form decoder is used
/// rather than a typed extractor because a repeated key (`?filter=a&filter=b`)
/// is a sequence a typed struct cannot express.
pub(crate) fn pairs(raw: &str) -> Vec<(String, String)> {
    raw.split('&')
        .filter(|pair| !pair.is_empty())
        .map(|pair| match pair.split_once('=') {
            Some((key, value)) => (decode(key), decode(value)),
            None => (decode(pair), String::new()),
        })
        .collect()
}

/// Decodes `%xx` escapes and `+` as a space.
fn decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut remaining = bytes;
    while let Some((&byte, tail)) = remaining.split_first() {
        remaining = tail;
        if let (b'%', [a, b, rest @ ..]) = (byte, tail) {
            let pair = [*a, *b];
            if let Some(decoded) = std::str::from_utf8(&pair)
                .ok()
                .and_then(|hex| u8::from_str_radix(hex, 16).ok())
            {
                out.push(decoded);
                remaining = rest;
                continue;
            }
        }
        out.push(if byte == b'+' { b' ' } else { byte });
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
#[path = "../tests/unit/query.rs"]
mod tests;

//! Conversion entre chemins et URI `file://`.

use std::path::{Path, PathBuf};

pub fn from_path(path: &Path) -> String {
    encode(path.as_os_str().as_encoded_bytes(), cfg!(windows))
}

pub fn to_path(uri: &str) -> Option<PathBuf> {
    decode(uri, cfg!(windows)).map(PathBuf::from)
}

/// Sous Windows, `C:\a\b` s'écrit `file:///C:/a/b`.
fn encode(path: &[u8], windows: bool) -> String {
    let mut uri = String::from("file://");
    let path = if windows {
        if path.get(1) == Some(&b':') {
            uri.push('/');
        }
        path
    } else {
        path
    };
    for &byte in path {
        let byte = if windows && byte == b'\\' { b'/' } else { byte };
        if byte.is_ascii_alphanumeric() || b"/-._~".contains(&byte) || (windows && byte == b':') {
            uri.push(byte as char);
        } else {
            uri.push_str(&format!("%{byte:02X}"));
        }
    }
    uri
}

fn decode(uri: &str, windows: bool) -> Option<String> {
    let encoded = uri.strip_prefix("file://")?.as_bytes();
    let mut bytes = Vec::with_capacity(encoded.len());
    let mut i = 0;
    while i < encoded.len() {
        let escaped = (encoded[i] == b'%')
            .then(|| std::str::from_utf8(encoded.get(i + 1..i + 3)?).ok())
            .flatten()
            .and_then(|hex| u8::from_str_radix(hex, 16).ok());
        bytes.push(escaped.unwrap_or(encoded[i]));
        i += if escaped.is_some() { 3 } else { 1 };
    }
    let path = String::from_utf8(bytes).ok()?;
    if !windows {
        return Some(path);
    }
    let mut path = path.replace('/', "\\");
    // `\C:\…` perd sa barre ; la lettre du lecteur est mise en majuscule, comme Windows la donne.
    if path.starts_with('\\') && path.as_bytes().get(2) == Some(&b':') {
        path.remove(0);
        path[..1].make_ascii_uppercase();
    }
    Some(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_with_spaces_and_accents_round_trip() {
        let path = Path::new("/a b/été#.rs");
        assert_eq!(from_path(path), "file:///a%20b/%C3%A9t%C3%A9%23.rs");
        assert_eq!(to_path(&from_path(path)).unwrap(), path);
        assert_eq!(to_path("https://x"), None);
    }

    #[test]
    fn windows_drives_and_separators_round_trip() {
        let uri = encode(br"C:\mes projets\a.rs", true);
        assert_eq!(uri, "file:///C:/mes%20projets/a.rs");
        assert_eq!(decode(&uri, true).unwrap(), r"C:\mes projets\a.rs");
        // rust-analyzer répond avec la lettre en minuscule et le deux-points encodé.
        assert_eq!(
            decode("file:///c%3A/src/main.rs", true).unwrap(),
            r"C:\src\main.rs"
        );
    }
}

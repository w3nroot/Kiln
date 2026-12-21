//! Les fichiers `.http` : des requêtes écrites en clair, envoyées par `curl`.
//!
//! ```text
//! @base = http://localhost:3000
//!
//! ### Créer
//! POST {{base}}/items
//! Content-Type: application/json
//!
//! {"nom": "essai"}
//! ```

use std::collections::HashMap;

use crate::task::Task;

const METHODS: [&str; 7] = ["GET", "POST", "PUT", "PATCH", "DELETE", "HEAD", "OPTIONS"];

#[derive(Debug, PartialEq, Eq)]
pub struct Request {
    pub method: String,
    pub url: String,
    pub headers: Vec<String>,
    pub body: String,
}

fn expand(text: &str, variables: &HashMap<&str, String>) -> Result<String, String> {
    let mut result = String::new();
    let mut rest = text;
    while let Some((before, after)) = rest.split_once("{{") {
        let Some((name, after)) = after.split_once("}}") else {
            break;
        };
        let value = variables
            .get(name.trim())
            .ok_or_else(|| format!("Variable inconnue : {}", name.trim()))?;
        result.push_str(before);
        result.push_str(value);
        rest = after;
    }
    result.push_str(rest);
    Ok(result)
}

/// La requête du bloc où se trouve la ligne `line` (à partir de 0).
pub fn request_at(text: &str, line: usize) -> Result<Request, String> {
    let lines: Vec<&str> = text.lines().collect();
    let separator = |l: &&str| l.starts_with("###");
    // Jusqu'à la ligne du curseur incluse, sans dépasser un fichier plus court.
    let above = &lines[..lines.len().min(line + 1)];
    let start = above.iter().rposition(separator).map_or(0, |i| i + 1);
    let end = lines[start..]
        .iter()
        .position(separator)
        .map_or(lines.len(), |i| start + i);

    // Les variables valent pour tout le fichier, et peuvent reprendre les précédentes.
    let mut variables = HashMap::new();
    for declared in &lines {
        if let Some((name, value)) = declared.strip_prefix('@').and_then(|d| d.split_once('=')) {
            let value = expand(value.trim(), &variables)?;
            variables.insert(name.trim(), value);
        }
    }

    let mut block = lines
        .get(start..end)
        .unwrap_or_default()
        .iter()
        .skip_while(|l| {
            let l = l.trim();
            l.is_empty() || l.starts_with('#') || l.starts_with("//") || l.starts_with('@')
        });
    let first = block.next().ok_or("Aucune requête à cet endroit")?;
    let mut words = first.split_whitespace();
    let (method, url) = match (words.next(), words.next()) {
        (Some(word), Some(url)) if METHODS.contains(&word) => (word, url),
        (Some(url), _) if url.starts_with("http") || url.starts_with("{{") => ("GET", url),
        _ => return Err(format!("Requête illisible : {first}")),
    };
    let mut headers = Vec::new();
    for header in block.by_ref() {
        if header.trim().is_empty() {
            break;
        }
        if header.starts_with('#') || header.starts_with("//") {
            continue;
        }
        let header = expand(header.trim(), &variables)?;
        // `curl` lit un fichier pour un en-tête qui commence par « @ ».
        if !header.contains(':') || header.starts_with('@') {
            return Err(format!("En-tête illisible : {header}"));
        }
        headers.push(header);
    }
    let body = block.copied().collect::<Vec<_>>().join("\n");
    Ok(Request {
        method: method.to_owned(),
        url: expand(url, &variables)?,
        headers,
        body: expand(body.trim_end(), &variables)?,
    })
}

impl Request {
    /// La commande qui l'envoie. Son libellé tait les en-têtes, qui portent souvent un jeton.
    pub fn task(&self) -> Task {
        let mut args: Vec<String> = [
            "--silent",
            "--show-error",
            "--include",
            "--globoff",
            "--proto",
            "=http,https",
            "--max-time",
            "60",
            "--write-out",
            "\n\n%{http_code} · %{time_total} s · %{size_download} octets\n",
        ]
        .map(String::from)
        .into();
        match self.method.as_str() {
            "HEAD" => args.push("--head".into()),
            method => args.extend(["--request".into(), method.into()]),
        }
        for header in &self.headers {
            args.extend(["--header".into(), header.clone()]);
        }
        if !self.body.is_empty() {
            // `--data-raw` : un corps qui commence par « @ » ne désigne pas un fichier.
            args.extend(["--data-raw".into(), self.body.clone()]);
        }
        args.extend(["--url".into(), self.url.clone()]);
        Task {
            dir: None,
            label: format!("{} {}", self.method, self.url),
            program: "curl".into(),
            args,
        }
    }
}

/// Un corps JSON tenant sur une ligne, réindenté ligne par ligne ; `None` sinon.
pub fn pretty(line: &str) -> Option<Vec<String>> {
    let line = line.trim();
    if !line.starts_with(['{', '[']) {
        return None;
    }
    // La réindentation ne relit que les signes : l'ordre des clés et les nombres restent ceux du serveur.
    serde_json::from_str::<serde::de::IgnoredAny>(line).ok()?;
    let mut lines = Vec::new();
    let mut current = String::new();
    let (mut depth, mut quoted, mut escaped) = (0usize, false, false);
    let mut chars = line.chars().peekable();
    let break_line = |current: &mut String, depth: usize, lines: &mut Vec<String>| {
        lines.push(std::mem::replace(current, "  ".repeat(depth)));
    };
    while let Some(c) = chars.next() {
        if quoted {
            current.push(c);
            quoted = escaped || c != '"';
            escaped = !escaped && c == '\\';
            continue;
        }
        match c {
            '{' | '[' => {
                current.push(c);
                let close = if c == '{' { '}' } else { ']' };
                while chars.peek().is_some_and(|c| c.is_whitespace()) {
                    chars.next();
                }
                if chars.peek() == Some(&close) {
                    current.extend(chars.next());
                } else {
                    depth += 1;
                    break_line(&mut current, depth, &mut lines);
                }
            }
            '}' | ']' => {
                depth = depth.saturating_sub(1);
                break_line(&mut current, depth, &mut lines);
                current.push(c);
            }
            ',' => {
                current.push(c);
                break_line(&mut current, depth, &mut lines);
            }
            ':' => current.push_str(": "),
            c if c.is_whitespace() => {}
            c => {
                quoted = c == '"';
                current.push(c);
            }
        }
    }
    lines.push(current);
    Some(lines)
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILE: &str = "@host = localhost:3000\n@base = http://{{host}}\n\n### Liste\n{{base}}/items\n\n###\n# créer\nPOST {{base}}/items\nAuthorization: Bearer secret\n\n@{\"a\": 1}\n";

    #[test]
    fn the_block_under_the_cursor_is_sent() {
        let get = request_at(FILE, 4).unwrap();
        assert_eq!(
            (get.method.as_str(), get.url.as_str()),
            ("GET", "http://localhost:3000/items")
        );
        let post = request_at(FILE, 11).unwrap();
        assert_eq!(post.headers, ["Authorization: Bearer secret"]);
        assert_eq!(post.body, "@{\"a\": 1}");
        let task = post.task();
        assert!(!task.label.contains("secret"));
        assert!(task.args.contains(&"--data-raw".to_owned()));
    }

    #[test]
    fn mistakes_are_reported_not_sent() {
        assert!(
            request_at("GET http://{{nulle}}/", 0)
                .unwrap_err()
                .contains("nulle")
        );
        assert!(request_at("GET http://a\n@/etc/passwd\n", 0).is_err());
        assert!(request_at("", 0).is_err());
    }

    #[test]
    fn indents_json_without_reordering_it() {
        let lines = pretty(r#"{"z":1.50,"a":["x,{\"y",[]],"v":{}}"#).unwrap();
        assert_eq!(
            lines,
            [
                "{",
                "  \"z\": 1.50,",
                "  \"a\": [",
                "    \"x,{\\\"y\",",
                "    []",
                "  ],",
                "  \"v\": {}",
                "}"
            ]
        );
        assert_eq!(pretty("[1,"), None);
        assert_eq!(pretty("texte"), None);
    }
}

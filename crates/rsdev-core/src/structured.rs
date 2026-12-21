//! Les fichiers de données (JSON, YAML, TOML) : erreurs de syntaxe, et validation par un schéma JSON.
//!
//! Le schéma d'un fichier vient, dans cet ordre : de son `$schema` (JSON), d'un commentaire
//! `# yaml-language-server: $schema=…` (YAML) ou `#:schema …` (TOML) dans ses premières lignes, puis de
//! `.kiln/schemas.json` qui associe des motifs de chemin à un schéma : `{"config/*.json": "schemas/config.json"}`.
//! Un schéma est un chemin (relatif au projet, ou au fichier pour un `$schema`) ou une adresse `https://` : celle-ci
//! est lue une fois puis gardée sept jours à côté de l'état de Kiln, et rien d'autre que son adresse n'est envoyé.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use regex::Regex;
use serde_json::Value;

use crate::quality::Issue;

/// Les fichiers que ce module sait lire.
pub fn is_structured(path: &Path) -> bool {
    kind(path).is_some()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Json,
    /// JSON qui accepte commentaires et virgules finales (`tsconfig.json`, `.vscode/*.json`…).
    Jsonc,
    Yaml,
    Toml,
}

fn kind(path: &Path) -> Option<Kind> {
    let name = path.file_name()?.to_str()?.to_ascii_lowercase();
    let extension = path.extension()?.to_str()?.to_ascii_lowercase();
    match extension.as_str() {
        "json" => {
            let lenient = name.starts_with("tsconfig")
                || name.starts_with("jsconfig")
                || name == "devcontainer.json"
                || name.starts_with(".eslintrc")
                || name.starts_with(".babelrc")
                || path.components().any(|c| c.as_os_str() == ".vscode");
            Some(if lenient { Kind::Jsonc } else { Kind::Json })
        }
        "jsonc" | "json5" => Some(Kind::Jsonc),
        "yaml" | "yml" => Some(Kind::Yaml),
        "toml" => Some(Kind::Toml),
        _ => None,
    }
}

/// Retire commentaires puis virgules finales en gardant chaque octet à sa place (remplacés par des espaces), pour que
/// les positions d'erreur restent celles du texte d'origine.
fn strip_jsonc(text: &str) -> String {
    let mut out = text.as_bytes().to_vec();
    let blank = |out: &mut Vec<u8>, at: usize| {
        if out[at] != b'\n' {
            out[at] = b' ';
        }
    };
    // 1. Les commentaires, hors des chaînes.
    let (mut i, mut in_string) = (0, false);
    while i < out.len() {
        let c = out[i];
        if in_string {
            if c == b'\\' {
                i += 1;
            } else if c == b'"' {
                in_string = false;
            }
        } else if c == b'"' {
            in_string = true;
        } else if c == b'/' && out.get(i + 1) == Some(&b'/') {
            while i < out.len() && out[i] != b'\n' {
                blank(&mut out, i);
                i += 1;
            }
            continue;
        } else if c == b'/' && out.get(i + 1) == Some(&b'*') {
            while i < out.len() && !(out[i] == b'*' && out.get(i + 1) == Some(&b'/')) {
                blank(&mut out, i);
                i += 1;
            }
            for j in [i, i + 1] {
                if j < out.len() {
                    blank(&mut out, j);
                }
            }
            i += 2;
            continue;
        }
        i += 1;
    }
    // 2. Les virgules qui précèdent une fermeture (une fois les commentaires effacés).
    let (mut i, mut in_string) = (0, false);
    while i < out.len() {
        let c = out[i];
        if in_string {
            if c == b'\\' {
                i += 1;
            } else if c == b'"' {
                in_string = false;
            }
        } else if c == b'"' {
            in_string = true;
        } else if c == b',' {
            let next = out[i + 1..].iter().find(|b| !b.is_ascii_whitespace());
            if matches!(next, Some(b'}' | b']')) {
                out[i] = b' ';
            }
        }
        i += 1;
    }
    String::from_utf8(out).unwrap_or_else(|_| text.to_owned())
}

fn position(text: &str, offset: usize) -> (u32, u32) {
    let offset = offset.min(text.len());
    let before = &text[..offset];
    let line = before.matches('\n').count() as u32 + 1;
    let column = before.rsplit('\n').next().map_or(0, |l| l.chars().count()) as u32 + 1;
    (line, column)
}

fn issue(
    line: u32,
    column: u32,
    end_column: u32,
    error: bool,
    message: String,
    rule: &str,
) -> Issue {
    Issue {
        line,
        column,
        end_line: line,
        end_column,
        error,
        message,
        rule: Some(rule.to_owned()),
    }
}

/// Lit le texte : la valeur (pour le schéma) ou l'erreur de syntaxe.
fn parse(kind: Kind, text: &str) -> Result<Value, Issue> {
    match kind {
        Kind::Json | Kind::Jsonc => {
            let source = if kind == Kind::Jsonc {
                strip_jsonc(text)
            } else {
                text.to_owned()
            };
            serde_json::from_str::<Value>(&source).map_err(|e| {
                let (line, column) = (e.line().max(1) as u32, e.column().max(1) as u32);
                issue(line, column, column + 1, true, e.to_string(), "json")
            })
        }
        Kind::Toml => toml::from_str::<toml::Value>(text)
            .map_err(|e| {
                let (line, column, end) = match e.span() {
                    Some(span) => {
                        let (line, column) = position(text, span.start);
                        (line, column, column + span.len().max(1) as u32)
                    }
                    None => (1, 1, 2),
                };
                issue(line, column, end, true, e.message().to_owned(), "toml")
            })
            .and_then(|v| {
                serde_json::to_value(v).map_err(|e| issue(1, 1, 2, true, e.to_string(), "toml"))
            }),
        Kind::Yaml => {
            use serde::Deserialize;
            // Plusieurs documents (`---`) : tous sont lus pour la syntaxe, le premier sert au schéma.
            let mut first = None;
            for document in serde_yaml_ng::Deserializer::from_str(text) {
                let value = serde_yaml_ng::Value::deserialize(document).map_err(|e| {
                    let (line, column) = e
                        .location()
                        .map_or((1, 1), |l| (l.line() as u32, l.column() as u32));
                    issue(
                        line.max(1),
                        column.max(1),
                        column.max(1) + 1,
                        true,
                        e.to_string(),
                        "yaml",
                    )
                })?;
                if first.is_none() {
                    first = Some(value);
                }
            }
            Ok(first
                .and_then(|v| serde_json::to_value(v).ok())
                .unwrap_or(Value::Null))
        }
    }
}

fn cache_dir() -> Option<PathBuf> {
    crate::state::default_path().map(|state| state.with_file_name("schemas"))
}

/// Lit un schéma : un fichier, ou une adresse `https://` gardée en cache sept jours (un cache périmé sert encore si le
/// réseau manque).
fn load_schema(reference: &str, base: &Path) -> Option<Value> {
    let reference = reference.trim();
    if let Some(rest) = reference.strip_prefix("https://") {
        // Les méta-schémas (`json-schema.org/draft-…`) décrivent le format, pas le fichier.
        if rest.starts_with("json-schema.org/") {
            return None;
        }
        let cache = cache_dir().map(|dir| {
            use std::hash::{DefaultHasher, Hash, Hasher};
            let mut hasher = DefaultHasher::new();
            reference.hash(&mut hasher);
            dir.join(format!("{:016x}.json", hasher.finish()))
        });
        let fresh = cache.as_ref().filter(|file| {
            std::fs::metadata(file)
                .and_then(|m| m.modified())
                .ok()
                .and_then(|t| SystemTime::now().duration_since(t).ok())
                .is_some_and(|age| age < Duration::from_secs(7 * 24 * 3600))
        });
        if let Some(value) = fresh
            .and_then(|file| std::fs::read_to_string(file).ok())
            .and_then(|t| serde_json::from_str(&t).ok())
        {
            return Some(value);
        }
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(8)))
            .build()
            .into();
        let fetched = agent
            .get(reference)
            .call()
            .ok()
            .and_then(|mut r| r.body_mut().read_to_string().ok())
            .and_then(|t| serde_json::from_str::<Value>(&t).ok().map(|v| (t, v)));
        if let Some((text, value)) = fetched {
            if let Some(file) = &cache {
                if let Some(dir) = file.parent() {
                    let _ = std::fs::create_dir_all(dir);
                }
                let _ = std::fs::write(file, text);
            }
            return Some(value);
        }
        // Hors ligne : un cache périmé vaut mieux que rien.
        return cache
            .and_then(|f| std::fs::read_to_string(f).ok())
            .and_then(|t| serde_json::from_str(&t).ok());
    }
    if reference.starts_with("http://") {
        return None;
    }
    let path = if Path::new(reference).is_absolute() {
        PathBuf::from(reference)
    } else {
        base.join(reference)
    };
    serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok()
}

/// Un motif de chemin (`*` ne franchit pas un dossier, `**` si) contre un chemin relatif au projet ; un motif sans `/`
/// ne regarde que le nom du fichier.
fn matches(pattern: &str, relative: &str) -> bool {
    let target = if pattern.contains('/') {
        relative
    } else {
        relative.rsplit('/').next().unwrap_or(relative)
    };
    let mut regex = String::from("^");
    let mut chars = pattern.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '*' if chars.peek() == Some(&'*') => {
                chars.next();
                if chars.peek() == Some(&'/') {
                    chars.next();
                    regex.push_str("(?:.*/)?");
                } else {
                    regex.push_str(".*");
                }
            }
            '*' => regex.push_str("[^/]*"),
            '?' => regex.push_str("[^/]"),
            c => regex.push_str(&regex::escape(&c.to_string())),
        }
    }
    regex.push('$');
    Regex::new(&regex).is_ok_and(|r| r.is_match(target))
}

/// Où est le schéma de ce fichier : sa référence, et le dossier qui sert aux chemins relatifs.
fn schema_reference(
    root: &Path,
    path: &Path,
    kind: Kind,
    text: &str,
    value: &Value,
) -> Option<(String, PathBuf)> {
    let file_dir = path.parent().unwrap_or(root).to_path_buf();
    let declared = match kind {
        Kind::Json | Kind::Jsonc => value
            .get("$schema")
            .and_then(Value::as_str)
            .map(str::to_owned),
        Kind::Yaml => text.lines().take(8).find_map(|l| {
            let l = l.trim_start_matches('#').trim();
            l.strip_prefix("yaml-language-server:")
                .and_then(|r| r.trim().strip_prefix("$schema="))
                .map(|s| s.trim().to_owned())
        }),
        Kind::Toml => text
            .lines()
            .take(8)
            .find_map(|l| l.strip_prefix("#:schema ").map(|s| s.trim().to_owned())),
    };
    if let Some(reference) = declared {
        return Some((reference, file_dir));
    }
    let mapping = std::fs::read_to_string(root.join(".kiln/schemas.json")).ok()?;
    let mapping: Value = serde_json::from_str(&mapping).ok()?;
    let relative = path
        .strip_prefix(root)
        .ok()?
        .to_string_lossy()
        .replace('\\', "/");
    mapping
        .as_object()?
        .iter()
        .find(|(pattern, _)| matches(pattern, &relative))
        .and_then(|(_, schema)| schema.as_str())
        .map(|schema| (schema.to_owned(), root.to_path_buf()))
}

/// Cherche, dans le texte, la clé désignée par le chemin d'une erreur de schéma : on avance de clé en clé. Renvoie la
/// ligne, la colonne et la fin de la dernière clé trouvée (la position de départ si aucune ne l'est).
fn locate(text: &str, path: &[String]) -> (u32, u32, u32) {
    let mut from = 0;
    let mut found: Option<(usize, usize)> = None;
    for segment in path {
        // Un indice de tableau n'a pas de clé : on reste où l'on est.
        if segment.parse::<usize>().is_ok() {
            continue;
        }
        let key = regex::escape(segment);
        let pattern = format!(r#"(?m)(?:^|[\s,{{\[-])["']?{key}["']?\s*[:=]"#);
        let Ok(re) = Regex::new(&pattern) else {
            continue;
        };
        let Some(m) = re.find_at(text, from) else {
            continue;
        };
        let token = &text[m.start()..m.end()];
        let lead = token.len()
            - token
                .trim_start_matches(|c: char| c.is_whitespace() || ",{[-".contains(c))
                .len();
        let start = m.start() + lead;
        let end = start
            + token[lead..]
                .trim_end_matches(|c: char| c.is_whitespace() || ":=".contains(c))
                .len();
        found = Some((start, end));
        from = end;
    }
    match found {
        Some((start, end)) => {
            let (line, column) = position(text, start);
            let (_, end_column) = position(text, end);
            (line, column, end_column.max(column + 1))
        }
        None => (1, 1, 2),
    }
}

fn schema_issues(schema: &Value, value: &Value, text: &str) -> Vec<Issue> {
    let Ok(validator) = jsonschema::validator_for(schema) else {
        return Vec::new();
    };
    let mut issues: Vec<Issue> = validator
        .iter_errors(value)
        .take(50)
        .map(|error| {
            let location = error.instance_path().to_string();
            let segments: Vec<String> = location
                .split('/')
                .filter(|s| !s.is_empty())
                .map(|s| s.replace("~1", "/").replace("~0", "~"))
                .collect();
            let (line, column, end) = locate(text, &segments);
            issue(
                line,
                column,
                end,
                false,
                if location.is_empty() {
                    format!("Schéma : {error}")
                } else {
                    format!("Schéma : {error} ({location})")
                },
                "schema",
            )
        })
        .collect();
    issues.sort_by_key(|i| (i.line, i.column));
    issues
}

/// Les problèmes du fichier : une erreur de syntaxe (et rien d'autre), ou les écarts au schéma.
pub fn check(root: &Path, path: &Path, text: &str) -> Vec<Issue> {
    let Some(kind) = kind(path) else {
        return Vec::new();
    };
    if text.trim().is_empty() {
        return Vec::new();
    }
    let value = match parse(kind, text) {
        Ok(value) => value,
        Err(error) => return vec![error],
    };
    let Some((reference, base)) = schema_reference(root, path, kind, text, &value) else {
        return Vec::new();
    };
    load_schema(&reference, &base)
        .map(|schema| schema_issues(&schema, &value, text))
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn project(files: &[(&str, &str)]) -> PathBuf {
        static COUNT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "kiln-structured-{}-{}",
            std::process::id(),
            COUNT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        for (name, content) in files {
            let file = dir.join(name);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, content).unwrap();
        }
        dir
    }

    const SCHEMA: &str = r#"{
        "type": "object",
        "required": ["name"],
        "properties": {
            "name": {"type": "string"},
            "port": {"type": "integer"},
            "server": {"type": "object", "properties": {"debug": {"type": "boolean"}}}
        }
    }"#;

    #[test]
    fn syntax_errors_are_located_in_json_toml_and_yaml() {
        let dir = project(&[]);
        let json = check(&dir, &dir.join("a.json"), "{\n  \"a\": 1,\n  \"b\": ,\n}");
        assert_eq!(json.len(), 1);
        assert!(json[0].error);
        assert_eq!(json[0].line, 3);
        let toml = check(&dir, &dir.join("a.toml"), "a = 1\nb = = 2\n");
        assert_eq!(toml.len(), 1);
        assert_eq!(toml[0].line, 2);
        let yaml = check(&dir, &dir.join("a.yml"), "a: 1\nb: [1, 2\nc: 3\n");
        assert_eq!(yaml.len(), 1);
        assert!(yaml[0].error);
        // Des fichiers corrects, et le vide, ne disent rien.
        assert!(check(&dir, &dir.join("a.json"), "{\"a\": [1, 2]}").is_empty());
        assert!(check(&dir, &dir.join("a.json"), "  ").is_empty());
        assert!(check(&dir, &dir.join("a.toml"), "a = 1\n[t]\nb = \"x\"").is_empty());
        assert!(check(&dir, &dir.join("a.yaml"), "---\na: 1\n---\nb: 2\n").is_empty());
        // Un autre type de fichier n'est pas regardé.
        assert!(check(&dir, &dir.join("a.txt"), "{").is_empty());
        assert!(!is_structured(&dir.join("a.txt")));
    }

    #[test]
    fn jsonc_files_accept_comments_and_trailing_commas_at_the_right_offsets() {
        let dir = project(&[]);
        let ok = "{\n  // le compilateur\n  \"compilerOptions\": {\n    \"strict\": true, /* oui */\n  },\n}\n";
        assert!(check(&dir, &dir.join("tsconfig.json"), ok).is_empty());
        assert!(check(&dir, &dir.join(".vscode/settings.json"), ok).is_empty());
        // La même chose est une erreur dans un JSON strict.
        assert!(!check(&dir, &dir.join("package.json"), ok).is_empty());
        // Et une vraie erreur garde sa ligne d'origine malgré les commentaires effacés.
        let bad = "{\n  // note\n  \"a\": 1\n  \"b\": 2\n}\n";
        let issues = check(&dir, &dir.join("tsconfig.json"), bad);
        assert_eq!(issues.len(), 1);
        assert_eq!(issues[0].line, 4);
    }

    #[test]
    fn a_json_schema_flags_wrong_types_and_missing_keys_where_they_are() {
        let dir = project(&[("schema.json", SCHEMA)]);
        let text = "{\n  \"$schema\": \"schema.json\",\n  \"port\": \"80\",\n  \"server\": {\n    \"debug\": \"oui\"\n  }\n}\n";
        let issues = check(&dir, &dir.join("conf.json"), text);
        // name manquant (au document), port mal typé, debug mal typé.
        assert_eq!(issues.len(), 3, "{issues:?}");
        assert!(
            issues
                .iter()
                .all(|i| !i.error && i.rule.as_deref() == Some("schema"))
        );
        let port = issues.iter().find(|i| i.message.contains("/port")).unwrap();
        assert_eq!(port.line, 3);
        let debug = issues.iter().find(|i| i.message.contains("debug")).unwrap();
        assert_eq!(debug.line, 5);
        let missing = issues.iter().find(|i| i.message.contains("name")).unwrap();
        assert_eq!(missing.line, 1);
        // Un fichier conforme est muet.
        let good = "{\"$schema\": \"schema.json\", \"name\": \"x\", \"port\": 1}";
        assert!(check(&dir, &dir.join("conf.json"), good).is_empty());
    }

    #[test]
    fn yaml_and_toml_use_a_schema_from_a_comment_or_the_project_mapping() {
        let dir = project(&[
            ("schemas/app.json", SCHEMA),
            ("config/.gardé", ""),
            (
                ".kiln/schemas.json",
                r#"{"config/*.toml": "schemas/app.json", "**/app.yml": "schemas/app.json"}"#,
            ),
        ]);
        // YAML : un commentaire désigne le schéma (chemin relatif au fichier).
        let yaml = "# yaml-language-server: $schema=../schemas/app.json\nname: x\nport: abc\n";
        let issues = check(&dir, &dir.join("config/a.yaml"), yaml);
        assert_eq!(issues.len(), 1, "{issues:?}");
        assert_eq!(issues[0].line, 3);
        // TOML : le motif du projet suffit.
        let toml = "port = \"80\"\nname = \"x\"\n";
        let issues = check(&dir, &dir.join("config/a.toml"), toml);
        assert_eq!(issues.len(), 1, "{issues:?}");
        assert_eq!(issues[0].line, 1);
        // `**/` couvre aussi la racine, et un autre fichier n'est pas concerné.
        assert_eq!(check(&dir, &dir.join("app.yml"), "name: 1\n").len(), 1);
        assert!(check(&dir, &dir.join("autre.toml"), toml).is_empty());
    }

    #[test]
    fn patterns_and_meta_schemas_are_understood() {
        assert!(matches("*.json", "a/b/c.json"));
        assert!(matches("config/*.json", "config/a.json"));
        assert!(!matches("config/*.json", "config/sous/a.json"));
        assert!(matches("config/**/*.json", "config/sous/a.json"));
        assert!(matches("**/x.yml", "x.yml"));
        // Un méta-schéma n'est pas un schéma de fichier, et du http n'est pas lu.
        assert!(load_schema("https://json-schema.org/draft-07/schema#", Path::new(".")).is_none());
        assert!(load_schema("http://exemple.test/s.json", Path::new(".")).is_none());
        let dir = project(&[]);
        assert!(
            check(
                &dir,
                &dir.join("a.json"),
                r#"{"$schema": "http://json-schema.org/draft-07/schema#"}"#
            )
            .is_empty()
        );
    }
}

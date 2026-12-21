//! Les constats que l'équipe a jugés acceptables (faux positifs, risques assumés).
//!
//! La liste est un petit fichier JSON dans le projet, `.kiln/security-ignore.json`, à versionner : elle voyage avec le
//! code et chacun voit ce qui a été écarté. Un constat se reconnaît à sa règle, son fichier et son extrait (pas à sa
//! ligne : il reste ignoré quand le code se déplace).

use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
};

use serde_json::{Value, json};

use super::{Finding, osv::Vulnerability};

const FILE: &str = ".kiln/security-ignore.json";

/// L'ensemble des clés ignorées.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Ignored {
    keys: BTreeSet<String>,
}

pub fn path(root: &Path) -> PathBuf {
    root.join(FILE)
}

/// La clé d'un constat du code ou de l'infrastructure.
pub fn finding_key(finding: &Finding) -> String {
    format!(
        "{}|{}|{}",
        finding.rule,
        finding.path.display(),
        finding.snippet.trim()
    )
}

/// La clé d'une faille : la même faille sur le même paquet, quelle que soit sa version.
pub fn vulnerability_key(vulnerability: &Vulnerability) -> String {
    format!(
        "{}|{}|{}",
        vulnerability.id,
        vulnerability.dependency.ecosystem.osv(),
        vulnerability.dependency.name
    )
}

impl Ignored {
    /// Lit la liste du projet ; absente ou illisible, elle est vide.
    pub fn load(root: &Path) -> Self {
        let keys = fs::read_to_string(path(root))
            .ok()
            .and_then(|text| serde_json::from_str::<Value>(&text).ok())
            .and_then(|json| {
                json.get("ignored").and_then(Value::as_array).map(|list| {
                    list.iter()
                        .filter_map(|k| k.as_str().map(str::to_owned))
                        .collect()
                })
            })
            .unwrap_or_default();
        Self { keys }
    }

    /// Écrit la liste, triée pour que Git n'y voie que de vraies différences. Une liste vide supprime le fichier.
    pub fn save(&self, root: &Path) -> Result<(), String> {
        let file = path(root);
        if self.keys.is_empty() {
            return match fs::remove_file(&file) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.to_string()),
                _ => Ok(()),
            };
        }
        if let Some(dir) = file.parent() {
            fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        }
        let text = serde_json::to_string_pretty(&json!({ "ignored": self.keys }))
            .map_err(|e| e.to_string())?;
        fs::write(file, text + "\n").map_err(|e| e.to_string())
    }

    pub fn contains(&self, key: &str) -> bool {
        self.keys.contains(key)
    }

    pub fn add(&mut self, key: String) {
        self.keys.insert(key);
    }

    pub fn remove(&mut self, key: &str) {
        self.keys.remove(key);
    }

    pub fn len(&self) -> usize {
        self.keys.len()
    }

    pub fn is_empty(&self) -> bool {
        self.keys.is_empty()
    }

    pub fn clear(&mut self) {
        self.keys.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::security::{Category, Severity, deps::Dependency, deps::Ecosystem};

    fn finding(line: usize) -> Finding {
        Finding {
            rule: "JS-EVAL",
            severity: Severity::High,
            category: Category::Code,
            title: "eval()".into(),
            advice: String::new(),
            path: PathBuf::from("src/a.js"),
            line,
            snippet: "  eval(x);  ".into(),
        }
    }

    #[test]
    fn a_finding_stays_ignored_when_it_moves_but_not_when_its_code_changes() {
        assert_eq!(finding_key(&finding(3)), finding_key(&finding(40)));
        let mut changed = finding(3);
        changed.snippet = "eval(y);".into();
        assert_ne!(finding_key(&finding(3)), finding_key(&changed));
        let mut elsewhere = finding(3);
        elsewhere.path = PathBuf::from("src/b.js");
        assert_ne!(finding_key(&finding(3)), finding_key(&elsewhere));
    }

    #[test]
    fn the_list_round_trips_sorted_and_an_empty_list_removes_the_file() {
        let dir = tempfile::tempdir().unwrap();
        assert!(Ignored::load(dir.path()).is_empty());
        let mut ignored = Ignored::default();
        ignored.add("b".into());
        ignored.add("a".into());
        ignored.save(dir.path()).unwrap();
        let text = fs::read_to_string(path(dir.path())).unwrap();
        assert!(
            text.find("\"a\"").unwrap() < text.find("\"b\"").unwrap(),
            "{text}"
        );
        let loaded = Ignored::load(dir.path());
        assert!(loaded.contains("a") && loaded.contains("b") && loaded.len() == 2);
        let mut loaded = loaded;
        loaded.remove("a");
        loaded.save(dir.path()).unwrap();
        assert_eq!(Ignored::load(dir.path()).len(), 1);
        loaded.clear();
        loaded.save(dir.path()).unwrap();
        assert!(!path(dir.path()).exists());
        // Un fichier abîmé ne bloque rien.
        fs::create_dir_all(dir.path().join(".kiln")).unwrap();
        fs::write(path(dir.path()), "pas du json").unwrap();
        assert!(Ignored::load(dir.path()).is_empty());
    }

    #[test]
    fn a_vulnerability_is_ignored_for_the_package_whatever_its_version() {
        let vulnerability = |version: &str| Vulnerability {
            id: "GHSA-1".into(),
            aliases: vec![],
            summary: String::new(),
            severity: Severity::High,
            score: None,
            dependency: Dependency {
                ecosystem: Ecosystem::Npm,
                name: "lodash".into(),
                version: version.into(),
                direct: true,
                dev: false,
                source: PathBuf::new(),
            },
            fixed: None,
            url: String::new(),
        };
        assert_eq!(
            vulnerability_key(&vulnerability("4.17.15")),
            vulnerability_key(&vulnerability("4.17.20"))
        );
    }
}

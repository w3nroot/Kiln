//! Les licences des dépendances : lues là où elles sont disponibles sans réseau (le verrou et `node_modules` pour npm,
//! le cache des sources de Cargo pour les crates), puis classées d'après leur expression SPDX.
//!
//! Un copyleft fort (GPL, AGPL…) dans un projet fermé impose de publier le code qui l'utilise : Kiln le signale comme un
//! constat, à écarter quand le projet est lui-même sous cette licence. Les écosystèmes que Kiln ne sait pas lire
//! (Go, Python, Maven) n'ont simplement pas de licence : rien n'y est signalé.

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

use serde_json::Value;

use super::{
    Category, Finding, Severity,
    deps::{Dependency, Ecosystem},
};

/// Le poids d'une licence pour qui la réutilise.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kind {
    Permissive,
    /// Non reconnue ou propre à l'éditeur : à lire à la main.
    Other,
    /// Copyleft limité au fichier ou à la bibliothèque (LGPL, MPL, EPL…).
    Weak,
    /// Copyleft qui s'étend au code qui l'utilise (GPL, AGPL, SSPL…).
    Strong,
}

impl Kind {
    pub fn label(self) -> &'static str {
        match self {
            Kind::Permissive => "permissive",
            Kind::Other => "à vérifier",
            Kind::Weak => "copyleft faible",
            Kind::Strong => "copyleft fort",
        }
    }
}

/// Les licences trouvées, par dépendance : (écosystème, nom, version) → expression.
pub type Licenses = BTreeMap<(Ecosystem, String, String), String>;

pub fn key(dep: &Dependency) -> (Ecosystem, String, String) {
    (dep.ecosystem, dep.name.clone(), dep.version.clone())
}

fn kind_of_token(token: &str) -> Kind {
    let token = token.trim().trim_end_matches('+').to_uppercase();
    let starts = |prefixes: &[&str]| prefixes.iter().any(|p| token.starts_with(p));
    // « Unlicense » est le domaine public SPDX ; « UNLICENSED » (npm) dit au contraire qu'aucune licence n'est donnée.
    if token == "UNLICENSE" {
        Kind::Permissive
    } else if starts(&["AGPL", "GPL", "SSPL", "EUPL", "OSL", "CPAL", "RPL"]) {
        Kind::Strong
    } else if starts(&[
        "LGPL", "MPL", "EPL", "CDDL", "CPL", "CECILL-C", "MS-RL", "ERLPL",
    ]) {
        Kind::Weak
    } else if starts(&[
        "MIT", "APACHE", "BSD", "ISC", "0BSD", "CC0", "ZLIB", "BLUEOAK", "PSF", "PYTHON", "WTFPL",
        "UNICODE", "BSL-1.0", "CC-BY", "ARTISTIC", "X11", "HPND", "NCSA", "OPENSSL", "LIBPNG",
        "OFL", "MIT-0",
    ]) {
        Kind::Permissive
    } else {
        Kind::Other
    }
}

/// Classe une expression SPDX : `OR` laisse choisir (la plus permissive compte), `AND` cumule (la plus stricte compte),
/// `WITH exception` adoucit la licence qui la porte.
pub fn classify(expression: &str) -> Kind {
    let normalized = expression.replace(['(', ')'], " ").replace('/', " OR ");
    let upper = normalized.to_uppercase();
    upper
        .split(" OR ")
        .map(|alternative| {
            alternative
                .split(" AND ")
                .map(|term| {
                    let (license, exception) = match term.split_once(" WITH ") {
                        Some((license, _)) => (license, true),
                        None => (term, false),
                    };
                    match kind_of_token(license) {
                        Kind::Strong if exception => Kind::Weak,
                        kind => kind,
                    }
                })
                .max()
                .unwrap_or(Kind::Other)
        })
        .min()
        .unwrap_or(Kind::Other)
}

/// La licence que déclare un champ `license` de npm : un texte, `{ "type": … }` ou une liste de ces deux formes.
fn declared(value: &Value) -> Option<String> {
    match value {
        Value::String(text) => Some(text.trim().to_owned()).filter(|t| !t.is_empty()),
        Value::Object(map) => declared(map.get("type")?),
        Value::Array(list) => {
            let all: Vec<String> = list.iter().filter_map(declared).collect();
            (!all.is_empty()).then(|| all.join(" OR "))
        }
        _ => None,
    }
}

/// Le nom du paquet d'une clé `node_modules/a/node_modules/@s/b` du verrou : le dernier segment.
fn lock_name(key: &str) -> Option<&str> {
    key.rsplit_once("node_modules/").map(|(_, name)| name)
}

fn npm_licenses(root: &Path, source: &Path, wanted: &[&Dependency], out: &mut Licenses) {
    let lock: Option<Value> = std::fs::read_to_string(root.join(source))
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok());
    let mut from_lock: BTreeMap<(String, String), String> = BTreeMap::new();
    if let Some(packages) = lock
        .as_ref()
        .and_then(|l| l.get("packages"))
        .and_then(Value::as_object)
    {
        for (path, package) in packages {
            if let (Some(name), Some(version), Some(license)) = (
                lock_name(path),
                package.get("version").and_then(Value::as_str),
                package.get("license").and_then(declared),
            ) {
                from_lock.insert((name.to_owned(), version.to_owned()), license);
            }
        }
    }
    let dir = root.join(source.parent().unwrap_or(Path::new("")));
    for dep in wanted {
        let license = from_lock
            .get(&(dep.name.clone(), dep.version.clone()))
            .cloned()
            .or_else(|| {
                // Sans licence dans le verrou (v1, ou paquet sans champ) : le `package.json` installé, s'il y en a un.
                let text = std::fs::read_to_string(
                    dir.join("node_modules")
                        .join(&dep.name)
                        .join("package.json"),
                )
                .ok()?;
                let manifest: Value = serde_json::from_str(&text).ok()?;
                manifest
                    .get("license")
                    .and_then(declared)
                    .or_else(|| manifest.get("licenses").and_then(declared))
            });
        if let Some(license) = license {
            out.insert(key(dep), license);
        }
    }
}

/// Les licences des crates, lues dans les `Cargo.toml` des sources téléchargées (`registry/src/<index>/<nom>-<version>`).
fn crate_licenses(registry_src: &Path, wanted: &[&Dependency], out: &mut Licenses) {
    let Ok(indexes) = std::fs::read_dir(registry_src) else {
        return;
    };
    let indexes: Vec<PathBuf> = indexes.flatten().map(|e| e.path()).collect();
    for dep in wanted {
        for index in &indexes {
            let manifest = index
                .join(format!("{}-{}", dep.name, dep.version))
                .join("Cargo.toml");
            let Ok(text) = std::fs::read_to_string(manifest) else {
                continue;
            };
            let Ok(table) = text.parse::<toml::Table>() else {
                continue;
            };
            if let Some(package) = table.get("package") {
                let license = package
                    .get("license")
                    .and_then(toml::Value::as_str)
                    .map(str::to_owned)
                    .or_else(|| {
                        package
                            .get("license-file")
                            .map(|_| "SEE LICENSE FILE".to_owned())
                    });
                if let Some(license) = license {
                    out.insert(key(dep), license);
                    break;
                }
            }
        }
    }
}

fn cargo_registry_src() -> Option<PathBuf> {
    let home = std::env::var_os("CARGO_HOME")
        .map(PathBuf::from)
        .or_else(|| crate::platform::home().map(|h| h.join(".cargo")))?;
    Some(home.join("registry").join("src"))
}

/// Les licences qu'on sait lire pour ces dépendances.
pub fn scan(root: &Path, dependencies: &[Dependency]) -> Licenses {
    let mut out = Licenses::new();
    let mut by_lock: BTreeMap<&Path, Vec<&Dependency>> = BTreeMap::new();
    let mut crates = Vec::new();
    for dep in dependencies {
        match dep.ecosystem {
            Ecosystem::Npm
                if dep
                    .source
                    .file_name()
                    .is_some_and(|n| n == "package-lock.json") =>
            {
                by_lock.entry(dep.source.as_path()).or_default().push(dep);
            }
            Ecosystem::Crates => crates.push(dep),
            _ => {}
        }
    }
    for (source, wanted) in by_lock {
        npm_licenses(root, source, &wanted, &mut out);
    }
    if !crates.is_empty()
        && let Some(src) = cargo_registry_src()
    {
        crate_licenses(&src, &crates, &mut out);
    }
    out
}

/// Les constats : un par dépendance sous copyleft fort. Une dépendance de développement n'est pas livrée : moins grave.
pub fn findings(dependencies: &[Dependency], licenses: &Licenses) -> Vec<Finding> {
    let mut seen = std::collections::BTreeSet::new();
    dependencies
        .iter()
        .filter_map(|dep| {
            let license = licenses.get(&key(dep))?;
            (classify(license) == Kind::Strong && seen.insert(key(dep))).then(|| Finding {
                rule: "LICENSE-COPYLEFT",
                severity: if dep.dev { Severity::Low } else { Severity::Medium },
                category: Category::License,
                title: format!("Licence à copyleft fort : {} ({license})", dep.name),
                advice: "Cette licence impose de publier sous la même licence le code qui l'utilise. Vérifiez qu'elle \
                         convient à votre projet (livraison fermée, SaaS…), remplacez la dépendance, ou écartez ce \
                         constat si le projet est lui-même sous cette licence."
                    .to_owned(),
                path: dep.source.clone(),
                line: 0,
                snippet: format!("{} {} — {license}", dep.name, dep.version),
            })
        })
        .collect()
}

/// Le fichier des licences tierces (`THIRD_PARTY_LICENSES.md`) : chaque composant livré avec sa licence, regroupé par
/// licence. Les dépendances de développement n'y figurent pas, puisqu'elles ne sont pas livrées.
pub fn notices(project: &str, dependencies: &[Dependency], licenses: &Licenses) -> String {
    use std::fmt::Write as _;
    let mut by_license: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut unknown = Vec::new();
    let mut seen = std::collections::BTreeSet::new();
    for dep in dependencies.iter().filter(|d| !d.dev) {
        if !seen.insert(key(dep)) {
            continue;
        }
        let entry = format!("{} {} ({})", dep.name, dep.version, dep.ecosystem.label());
        match licenses.get(&key(dep)) {
            Some(license) => by_license.entry(license.clone()).or_default().push(entry),
            None => unknown.push(entry),
        }
    }
    let total: usize = by_license.values().map(Vec::len).sum::<usize>() + unknown.len();
    let mut out = format!(
        "# Licences tierces — {project}\n\n{total} composants livrés avec {project}. Fichier généré par Kiln d'après les déclarations des paquets : il ne remplace pas la lecture des textes de licence eux-mêmes.\n\n"
    );
    for (license, mut names) in by_license {
        names.sort();
        let _ = writeln!(out, "## {license} ({})\n", names.len());
        for name in names {
            let _ = writeln!(out, "- {name}");
        }
        out.push('\n');
    }
    if !unknown.is_empty() {
        unknown.sort();
        let _ = writeln!(out, "## Licence non lue ({})\n", unknown.len());
        for name in unknown {
            let _ = writeln!(out, "- {name}");
        }
        out.push('\n');
    }
    out
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    fn dep(ecosystem: Ecosystem, name: &str, version: &str, source: &str, dev: bool) -> Dependency {
        Dependency {
            ecosystem,
            name: name.into(),
            version: version.into(),
            direct: true,
            dev,
            source: PathBuf::from(source),
        }
    }

    #[test]
    fn expressions_are_classified_with_or_choosing_and_and_cumulating() {
        assert_eq!(classify("MIT"), Kind::Permissive);
        assert_eq!(classify("Apache-2.0"), Kind::Permissive);
        assert_eq!(classify("MIT OR Apache-2.0"), Kind::Permissive);
        assert_eq!(classify("(MIT OR GPL-3.0-only)"), Kind::Permissive);
        assert_eq!(classify("MIT AND GPL-3.0-or-later"), Kind::Strong);
        assert_eq!(classify("GPL-2.0"), Kind::Strong);
        assert_eq!(classify("AGPL-3.0-only"), Kind::Strong);
        assert_eq!(classify("LGPL-2.1-or-later"), Kind::Weak);
        assert_eq!(classify("MPL-2.0"), Kind::Weak);
        assert_eq!(
            classify("GPL-2.0-only WITH Classpath-exception-2.0"),
            Kind::Weak
        );
        assert_eq!(classify("MIT/Apache-2.0"), Kind::Permissive);
        assert_eq!(classify("SEE LICENSE IN LICENSE.md"), Kind::Other);
        assert_eq!(classify("UNLICENSED"), Kind::Other);
        assert_eq!(classify(""), Kind::Other);
    }

    #[test]
    fn npm_licenses_come_from_the_lock_then_from_the_installed_manifest() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::write(
            root.join("package-lock.json"),
            r#"{"lockfileVersion":3,"packages":{
                "":{"name":"demo"},
                "node_modules/lodash":{"version":"4.17.21","license":"MIT"},
                "node_modules/a/node_modules/@scope/gpl":{"version":"1.0.0","license":"GPL-3.0"},
                "node_modules/sans-champ":{"version":"2.0.0"}
            }}"#,
        )
        .unwrap();
        fs::create_dir_all(root.join("node_modules/sans-champ")).unwrap();
        fs::write(
            root.join("node_modules/sans-champ/package.json"),
            r#"{"name":"sans-champ","licenses":[{"type":"MIT"},{"type":"Apache-2.0"}]}"#,
        )
        .unwrap();
        let deps = vec![
            dep(
                Ecosystem::Npm,
                "lodash",
                "4.17.21",
                "package-lock.json",
                false,
            ),
            dep(
                Ecosystem::Npm,
                "@scope/gpl",
                "1.0.0",
                "package-lock.json",
                true,
            ),
            dep(
                Ecosystem::Npm,
                "sans-champ",
                "2.0.0",
                "package-lock.json",
                false,
            ),
            dep(
                Ecosystem::Npm,
                "inconnu",
                "1.0.0",
                "package-lock.json",
                false,
            ),
            dep(Ecosystem::Go, "x/y", "v1.0.0", "go.mod", false),
        ];
        let licenses = scan(root, &deps);
        assert_eq!(
            licenses.get(&key(&deps[0])).map(String::as_str),
            Some("MIT")
        );
        assert_eq!(
            licenses.get(&key(&deps[1])).map(String::as_str),
            Some("GPL-3.0")
        );
        assert_eq!(
            licenses.get(&key(&deps[2])).map(String::as_str),
            Some("MIT OR Apache-2.0")
        );
        assert!(
            !licenses.contains_key(&key(&deps[3])),
            "une licence introuvable reste absente"
        );
        assert!(!licenses.contains_key(&key(&deps[4])), "Go n'est pas lu");
        let found = findings(&deps, &licenses);
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].rule, "LICENSE-COPYLEFT");
        assert_eq!(
            found[0].severity,
            Severity::Low,
            "une dépendance de développement n'est pas livrée"
        );
        assert!(found[0].snippet.starts_with("@scope/gpl 1.0.0 "));
    }

    #[test]
    fn crate_licenses_come_from_the_downloaded_sources() {
        let dir = tempfile::tempdir().unwrap();
        let registry = dir.path().join("index.crates.io-abc");
        fs::create_dir_all(registry.join("serde-1.0.1")).unwrap();
        fs::write(
            registry.join("serde-1.0.1/Cargo.toml"),
            "[package]\nname = \"serde\"\nversion = \"1.0.1\"\nlicense = \"MIT OR Apache-2.0\"\n",
        )
        .unwrap();
        fs::create_dir_all(registry.join("vieux-0.1.0")).unwrap();
        fs::write(
            registry.join("vieux-0.1.0/Cargo.toml"),
            "[package]\nname = \"vieux\"\nversion = \"0.1.0\"\nlicense-file = \"LICENSE\"\n",
        )
        .unwrap();
        let deps = [
            dep(Ecosystem::Crates, "serde", "1.0.1", "Cargo.lock", false),
            dep(Ecosystem::Crates, "vieux", "0.1.0", "Cargo.lock", false),
            dep(Ecosystem::Crates, "absente", "1.0.0", "Cargo.lock", false),
        ];
        let wanted: Vec<&Dependency> = deps.iter().collect();
        let mut out = Licenses::new();
        crate_licenses(dir.path(), &wanted, &mut out);
        assert_eq!(
            out.get(&key(&deps[0])).map(String::as_str),
            Some("MIT OR Apache-2.0")
        );
        assert_eq!(
            out.get(&key(&deps[1])).map(String::as_str),
            Some("SEE LICENSE FILE")
        );
        assert_eq!(out.len(), 2);
    }

    #[test]
    fn the_notices_list_shipped_components_by_license_and_skip_development_ones() {
        let deps = vec![
            dep(
                Ecosystem::Npm,
                "lodash",
                "4.17.21",
                "package-lock.json",
                false,
            ),
            dep(
                Ecosystem::Npm,
                "express",
                "4.0.0",
                "package-lock.json",
                false,
            ),
            dep(Ecosystem::Npm, "jest", "29.0.0", "package-lock.json", true),
            dep(Ecosystem::Go, "x/y", "v1.0.0", "go.mod", false),
        ];
        let mut found = Licenses::new();
        found.insert(key(&deps[0]), "MIT".to_owned());
        found.insert(key(&deps[1]), "MIT".to_owned());
        found.insert(key(&deps[2]), "MIT".to_owned());
        let text = notices("demo", &deps, &found);
        assert!(
            text.starts_with("# Licences tierces — demo\n\n3 composants"),
            "{text}"
        );
        assert!(
            text.contains("## MIT (2)\n\n- express 4.0.0 (npm)\n- lodash 4.17.21 (npm)\n"),
            "{text}"
        );
        assert!(
            text.contains("## Licence non lue (1)\n\n- x/y v1.0.0 (Go)\n"),
            "{text}"
        );
        assert!(
            !text.contains("jest"),
            "une dépendance de développement n'est pas livrée"
        );
    }
}

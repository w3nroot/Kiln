//! L'inventaire des dépendances d'un projet, lu dans ses fichiers de verrouillage et de déclaration.
//!
//! Cargo (`Cargo.lock`), npm (`package-lock.json`, sinon `package.json`), Yarn classique (`yarn.lock`), Go (`go.mod`),
//! Python (`requirements.txt`, `poetry.lock`) et Maven (`pom.xml`, versions écrites en toutes lettres ou en propriété).

use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
};

use serde_json::Value;

/// L'écosystème d'un paquet, avec le nom que lui donne OSV.dev.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Ecosystem {
    Crates,
    Npm,
    Go,
    PyPi,
    Maven,
}

impl Ecosystem {
    /// Le nom attendu par l'API d'OSV.dev.
    pub fn osv(self) -> &'static str {
        match self {
            Ecosystem::Crates => "crates.io",
            Ecosystem::Npm => "npm",
            Ecosystem::Go => "Go",
            Ecosystem::PyPi => "PyPI",
            Ecosystem::Maven => "Maven",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Ecosystem::Crates => "Cargo",
            Ecosystem::Npm => "npm",
            Ecosystem::Go => "Go",
            Ecosystem::PyPi => "Python",
            Ecosystem::Maven => "Maven",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Dependency {
    pub ecosystem: Ecosystem,
    pub name: String,
    pub version: String,
    /// Déclarée par le projet lui-même (sinon tirée par une autre dépendance).
    pub direct: bool,
    /// Utile seulement au développement ou aux tests.
    pub dev: bool,
    /// Le fichier d'où elle vient, relatif à la racine.
    pub source: PathBuf,
}

/// Toutes les dépendances du projet, triées, sans doublon (même paquet, même version, même fichier).
pub fn scan(root: &Path) -> Vec<Dependency> {
    let mut found: BTreeSet<Dependency> = BTreeSet::new();
    let files: Vec<PathBuf> = super::walk(root).collect();
    // Un `package.json` sans verrou est lu seul ; avec un verrou, c'est lui qui décide des versions.
    let locked: BTreeSet<PathBuf> = files
        .iter()
        .filter(|p| name_of(p) == "package-lock.json" || name_of(p) == "yarn.lock")
        .filter_map(|p| p.parent().map(Path::to_path_buf))
        .collect();
    let cargo_direct = cargo_declared(&files);
    for file in &files {
        let Ok(text) = fs::read_to_string(file) else {
            continue;
        };
        let source = std::path::PathBuf::from(crate::platform::slashed(
            file.strip_prefix(root).unwrap_or(file),
        ));
        let dir = file.parent().unwrap_or(root);
        let list = match name_of(file) {
            "Cargo.lock" => cargo_lock(&text, &cargo_direct),
            "package-lock.json" => npm_lock(&text, &npm_declared(dir)),
            "yarn.lock" => yarn_lock(&text, &npm_declared(dir)),
            "package.json" if !locked.contains(dir) => npm_manifest(&text),
            "go.mod" => go_mod(&text),
            "requirements.txt" => requirements(&text),
            "poetry.lock" => poetry_lock(&text),
            "pom.xml" => pom(&text),
            _ => continue,
        };
        found.extend(list.into_iter().map(|mut d| {
            d.source = source.clone();
            d
        }));
    }
    found.into_iter().collect()
}

fn name_of(path: &Path) -> &str {
    path.file_name()
        .and_then(|n| n.to_str())
        .unwrap_or_default()
}

fn dep(ecosystem: Ecosystem, name: &str, version: &str, direct: bool, dev: bool) -> Dependency {
    Dependency {
        ecosystem,
        name: name.to_owned(),
        version: version.to_owned(),
        direct,
        dev,
        source: PathBuf::new(),
    }
}

// — Cargo —

/// Les noms déclarés dans les `Cargo.toml` du projet : (normaux, seulement en développement).
fn cargo_declared(files: &[PathBuf]) -> (BTreeSet<String>, BTreeSet<String>) {
    let (mut normal, mut dev) = (BTreeSet::new(), BTreeSet::new());
    for file in files.iter().filter(|p| name_of(p) == "Cargo.toml") {
        let Ok(manifest) = fs::read_to_string(file)
            .unwrap_or_default()
            .parse::<toml::Table>()
        else {
            continue;
        };
        let mut tables: Vec<(&toml::Table, bool)> = Vec::new();
        dependency_tables(&manifest, &mut tables);
        if let Some(t) = manifest
            .get("workspace")
            .and_then(toml::Value::as_table)
            .and_then(|w| w.get("dependencies"))
            .and_then(toml::Value::as_table)
        {
            tables.push((t, false));
        }
        if let Some(targets) = manifest.get("target").and_then(toml::Value::as_table) {
            for target in targets.values().filter_map(toml::Value::as_table) {
                dependency_tables(target, &mut tables);
            }
        }
        for (table, is_dev) in tables {
            for (key, value) in table {
                let name = value
                    .as_table()
                    .and_then(|t| t.get("package"))
                    .and_then(toml::Value::as_str)
                    .unwrap_or(key);
                if is_dev {
                    dev.insert(name.to_owned());
                } else {
                    normal.insert(name.to_owned());
                }
            }
        }
    }
    (normal, dev)
}

/// Les tables de dépendances d'un manifeste, chacune avec « seulement en développement ».
fn dependency_tables<'a>(manifest: &'a toml::Table, out: &mut Vec<(&'a toml::Table, bool)>) {
    for (key, dev) in [
        ("dependencies", false),
        ("build-dependencies", false),
        ("dev-dependencies", true),
    ] {
        if let Some(t) = manifest.get(key).and_then(toml::Value::as_table) {
            out.push((t, dev));
        }
    }
}

fn cargo_lock(text: &str, declared: &(BTreeSet<String>, BTreeSet<String>)) -> Vec<Dependency> {
    let Ok(lock) = text.parse::<toml::Table>() else {
        return Vec::new();
    };
    lock.get("package")
        .and_then(toml::Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(toml::Value::as_table)
        // Les membres du projet n'ont pas de source : ce ne sont pas des dépendances.
        .filter(|p| p.contains_key("source"))
        .filter_map(|p| {
            let name = p.get("name")?.as_str()?;
            let version = p.get("version")?.as_str()?;
            let direct = declared.0.contains(name) || declared.1.contains(name);
            let dev = declared.1.contains(name) && !declared.0.contains(name);
            Some(dep(Ecosystem::Crates, name, version, direct, dev))
        })
        .collect()
}

// — npm et Yarn —

/// Les noms déclarés dans le `package.json` d'un dossier : (normaux, seulement en développement).
fn npm_declared(dir: &Path) -> (BTreeSet<String>, BTreeSet<String>) {
    let json: Value = fs::read_to_string(dir.join("package.json"))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or(Value::Null);
    let names = |key: &str| -> BTreeSet<String> {
        json.get(key)
            .and_then(Value::as_object)
            .map(|o| o.keys().cloned().collect())
            .unwrap_or_default()
    };
    let mut normal = names("dependencies");
    normal.extend(names("optionalDependencies"));
    normal.extend(names("peerDependencies"));
    (normal, names("devDependencies"))
}

fn npm_manifest(text: &str) -> Vec<Dependency> {
    let Ok(json) = serde_json::from_str::<Value>(text) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for (key, dev) in [
        ("dependencies", false),
        ("optionalDependencies", false),
        ("devDependencies", true),
    ] {
        for (name, range) in json
            .get(key)
            .and_then(Value::as_object)
            .into_iter()
            .flatten()
        {
            // Sans verrou, la version exacte n'est pas connue : on prend la plus basse que le registre accepte.
            if let Some(version) = range.as_str().and_then(clean_range) {
                out.push(dep(Ecosystem::Npm, name, &version, true, dev));
            }
        }
    }
    out
}

/// `^1.2.3`, `~1.2`, `>=1.0.0 <2` → la première version écrite ; rien pour `latest`, un dépôt Git ou un chemin.
fn clean_range(range: &str) -> Option<String> {
    let range = range
        .trim()
        .trim_start_matches(['^', '~', '=', 'v', '>', '<', ' ']);
    let version: String = range
        .chars()
        .take_while(|c| c.is_ascii_digit() || *c == '.')
        .collect();
    let version = version.trim_end_matches('.');
    (version.starts_with(|c: char| c.is_ascii_digit())).then(|| {
        let mut parts: Vec<&str> = version.split('.').collect();
        while parts.len() < 3 {
            parts.push("0");
        }
        parts.join(".")
    })
}

fn npm_lock(text: &str, declared: &(BTreeSet<String>, BTreeSet<String>)) -> Vec<Dependency> {
    let Ok(json) = serde_json::from_str::<Value>(text) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    // Versions 2 et 3 : `packages`, clés `node_modules/a/node_modules/b`.
    if let Some(packages) = json.get("packages").and_then(Value::as_object) {
        for (key, info) in packages {
            let Some(name) = key.rsplit_once("node_modules/").map(|(_, n)| n) else {
                continue;
            };
            let Some(version) = info.get("version").and_then(Value::as_str) else {
                continue;
            };
            let nested = key.matches("node_modules/").count() > 1;
            let dev = info.get("dev").and_then(Value::as_bool).unwrap_or(false);
            let direct = !nested && (declared.0.contains(name) || declared.1.contains(name));
            out.push(dep(Ecosystem::Npm, name, version, direct, dev));
        }
    } else if let Some(dependencies) = json.get("dependencies").and_then(Value::as_object) {
        // Version 1 : arbre `dependencies` imbriqué.
        fn walk(
            map: &serde_json::Map<String, Value>,
            top: bool,
            declared: &(BTreeSet<String>, BTreeSet<String>),
            out: &mut Vec<Dependency>,
        ) {
            for (name, info) in map {
                if let Some(version) = info.get("version").and_then(Value::as_str) {
                    let dev = info.get("dev").and_then(Value::as_bool).unwrap_or(false);
                    let direct = top && (declared.0.contains(name) || declared.1.contains(name));
                    out.push(dep(Ecosystem::Npm, name, version, direct, dev));
                }
                if let Some(inner) = info.get("dependencies").and_then(Value::as_object) {
                    walk(inner, false, declared, out);
                }
            }
        }
        walk(dependencies, true, declared, &mut out);
    }
    out
}

/// `yarn.lock` classique : des blocs `"nom@plage", nom@plage:` suivis d'une ligne `  version "x"`.
fn yarn_lock(text: &str, declared: &(BTreeSet<String>, BTreeSet<String>)) -> Vec<Dependency> {
    let mut out = Vec::new();
    let mut names: Vec<String> = Vec::new();
    for line in text.lines() {
        if line.starts_with('#') || line.trim().is_empty() {
            continue;
        }
        if !line.starts_with(' ') && line.ends_with(':') {
            names = line
                .trim_end_matches(':')
                .split(", ")
                .filter_map(|spec| {
                    let spec = spec.trim().trim_matches('"');
                    // `@scope/nom@^1` : le nom s'arrête au dernier `@` qui n'est pas le premier caractère.
                    spec.rfind('@')
                        .filter(|i| *i > 0)
                        .map(|i| spec[..i].to_owned())
                })
                .collect();
        } else if let Some(version) = line.trim().strip_prefix("version ") {
            let version = version.trim().trim_matches('"');
            if let Some(name) = names.first() {
                let direct = declared.0.contains(name) || declared.1.contains(name);
                let dev = declared.1.contains(name) && !declared.0.contains(name);
                out.push(dep(Ecosystem::Npm, name, version, direct, dev));
            }
        }
    }
    out
}

// — Go —

fn go_mod(text: &str) -> Vec<Dependency> {
    let mut out = Vec::new();
    let mut in_block = false;
    for line in text.lines() {
        let line = line.trim();
        let spec = if in_block {
            if line == ")" {
                in_block = false;
                continue;
            }
            line
        } else if let Some(rest) = line.strip_prefix("require") {
            let rest = rest.trim();
            if rest == "(" {
                in_block = true;
                continue;
            }
            rest
        } else {
            continue;
        };
        let indirect = spec.contains("// indirect");
        let spec = spec.split("//").next().unwrap_or_default();
        let mut parts = spec.split_whitespace();
        if let (Some(name), Some(version)) = (parts.next(), parts.next()) {
            out.push(dep(Ecosystem::Go, name, version, !indirect, false));
        }
    }
    out
}

// — Python —

fn requirements(text: &str) -> Vec<Dependency> {
    text.lines()
        .filter_map(|line| {
            let line = line.split('#').next()?.trim();
            // Seules les versions épinglées (`==`) donnent une version précise.
            let (name, version) = line.split_once("==")?;
            let name = name.split('[').next()?.trim();
            let version = version.split([';', ' ', ',']).next()?.trim();
            (!name.is_empty() && !version.is_empty() && !name.starts_with('-'))
                .then(|| dep(Ecosystem::PyPi, name, version, true, false))
        })
        .collect()
}

fn poetry_lock(text: &str) -> Vec<Dependency> {
    let Ok(lock) = text.parse::<toml::Table>() else {
        return Vec::new();
    };
    lock.get("package")
        .and_then(toml::Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(toml::Value::as_table)
        .filter_map(|p| {
            let name = p.get("name")?.as_str()?;
            let version = p.get("version")?.as_str()?;
            let dev = p.get("category").and_then(toml::Value::as_str) == Some("dev");
            Some(dep(Ecosystem::PyPi, name, version, false, dev))
        })
        .collect()
}

// — Maven —

fn pom(text: &str) -> Vec<Dependency> {
    let mut properties: BTreeMap<String, String> = BTreeMap::new();
    if let Some(block) = tag(text, "properties") {
        let pattern = regex::Regex::new(r"<([\w.\-]+)>([^<]*)</[\w.\-]+>").expect("regex valide");
        for caps in pattern.captures_iter(block) {
            properties.insert(caps[1].to_owned(), caps[2].trim().to_owned());
        }
    }
    let resolve = |version: &str| -> Option<String> {
        let version = version.trim();
        match version.strip_prefix("${").and_then(|v| v.strip_suffix('}')) {
            Some(name) => properties.get(name).cloned(),
            None => Some(version.to_owned()),
        }
    };
    // `dependencyManagement` ne déclare que des versions : on ne lit que `dependencies`.
    let text = match text.find("<dependencyManagement>") {
        Some(start) => {
            let end = text[start..]
                .find("</dependencyManagement>")
                .map_or(text.len(), |e| start + e + 23);
            format!("{}{}", &text[..start], &text[end..])
        }
        None => text.to_owned(),
    };
    let blocks = regex::Regex::new(r"(?s)<dependency>(.*?)</dependency>").expect("regex valide");
    blocks
        .captures_iter(&text)
        .filter_map(|caps| {
            let block = &caps[1];
            let group = tag(block, "groupId")?;
            let artifact = tag(block, "artifactId")?;
            let version = resolve(tag(block, "version")?)?;
            let dev = tag(block, "scope").is_some_and(|s| s.trim() == "test");
            Some(dep(
                Ecosystem::Maven,
                &format!("{}:{}", group.trim(), artifact.trim()),
                &version,
                true,
                dev,
            ))
        })
        .collect()
}

/// Le texte entre `<nom>` et `</nom>`, au premier niveau trouvé.
fn tag<'a>(text: &'a str, name: &str) -> Option<&'a str> {
    let start = text.find(&format!("<{name}>"))? + name.len() + 2;
    let end = text[start..].find(&format!("</{name}>"))?;
    Some(&text[start..start + end])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(root: &Path, name: &str, text: &str) {
        let path = root.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    fn find<'a>(list: &'a [Dependency], name: &str) -> &'a Dependency {
        list.iter()
            .find(|d| d.name == name)
            .unwrap_or_else(|| panic!("{name} absent de {list:?}"))
    }

    #[test]
    fn cargo_lock_skips_workspace_members_and_marks_direct_and_dev() {
        let dir = tempfile::tempdir().unwrap();
        write(
            dir.path(),
            "Cargo.toml",
            "[package]\nname=\"moi\"\nversion=\"0.1.0\"\n[dependencies]\nserde=\"1\"\nrenomme = { package = \"vrai\", version = \"1\" }\n[dev-dependencies]\ntempfile=\"3\"\n",
        );
        write(
            dir.path(),
            "Cargo.lock",
            "[[package]]\nname=\"moi\"\nversion=\"0.1.0\"\n[[package]]\nname=\"serde\"\nversion=\"1.0.1\"\nsource=\"registry+https://github.com/rust-lang/crates.io-index\"\n[[package]]\nname=\"tempfile\"\nversion=\"3.2.0\"\nsource=\"registry+x\"\n[[package]]\nname=\"vrai\"\nversion=\"1.0.0\"\nsource=\"registry+x\"\n[[package]]\nname=\"profonde\"\nversion=\"0.3.0\"\nsource=\"registry+x\"\n",
        );
        let list = scan(dir.path());
        assert_eq!(list.len(), 4);
        assert!(find(&list, "serde").direct && !find(&list, "serde").dev);
        assert!(find(&list, "tempfile").direct && find(&list, "tempfile").dev);
        assert!(find(&list, "vrai").direct);
        assert!(!find(&list, "profonde").direct);
        assert_eq!(find(&list, "serde").ecosystem.osv(), "crates.io");
    }

    #[test]
    fn npm_lock_v3_marks_nested_packages_as_transitive() {
        let dir = tempfile::tempdir().unwrap();
        write(
            dir.path(),
            "package.json",
            r#"{"dependencies":{"lodash":"^4.17.0"},"devDependencies":{"jest":"^29"}}"#,
        );
        write(
            dir.path(),
            "package-lock.json",
            r#"{"lockfileVersion":3,"packages":{"":{"name":"x"},
              "node_modules/lodash":{"version":"4.17.15"},
              "node_modules/jest":{"version":"29.0.0","dev":true},
              "node_modules/jest/node_modules/@babel/core":{"version":"7.1.0","dev":true},
              "node_modules/ms":{"version":"2.0.0"}}}"#,
        );
        let list = scan(dir.path());
        assert_eq!(list.len(), 4, "{list:?}");
        assert!(find(&list, "lodash").direct);
        assert!(find(&list, "jest").dev);
        assert!(!find(&list, "@babel/core").direct);
        assert!(!find(&list, "ms").direct);
    }

    #[test]
    fn a_package_json_without_a_lock_gives_its_lowest_versions() {
        let dir = tempfile::tempdir().unwrap();
        write(
            dir.path(),
            "package.json",
            r#"{"dependencies":{"a":"^1.2.3","b":"~2.1","c":"latest","d":"git+https://x"},"devDependencies":{"e":">=3.0.0 <4"}}"#,
        );
        let list = scan(dir.path());
        assert_eq!(find(&list, "a").version, "1.2.3");
        assert_eq!(find(&list, "b").version, "2.1.0");
        assert_eq!(find(&list, "e").version, "3.0.0");
        assert!(find(&list, "e").dev);
        assert!(!list.iter().any(|d| d.name == "c" || d.name == "d"));
    }

    #[test]
    fn yarn_go_python_and_maven_are_read() {
        let dir = tempfile::tempdir().unwrap();
        write(
            dir.path(),
            "web/package.json",
            r#"{"dependencies":{"left-pad":"^1.0.0"}}"#,
        );
        write(
            dir.path(),
            "web/yarn.lock",
            "# yarn lockfile v1\n\n\"@scope/pkg@^1.0.0\", \"@scope/pkg@^1.1.0\":\n  version \"1.1.2\"\n  resolved \"x\"\n\nleft-pad@^1.0.0:\n  version \"1.3.0\"\n",
        );
        write(
            dir.path(),
            "go.mod",
            "module x\n\ngo 1.21\n\nrequire (\n\tgithub.com/gin-gonic/gin v1.9.0\n\tgolang.org/x/text v0.3.0 // indirect\n)\nrequire github.com/a/b v1.0.0\n",
        );
        write(
            dir.path(),
            "requirements.txt",
            "# commentaire\nDjango==3.0.0\nrequests[security]==2.19.0 ; python_version > '3'\nflask>=2\n-r autre.txt\n",
        );
        write(
            dir.path(),
            "pom.xml",
            "<project><properties><log4j.version>2.14.1</log4j.version></properties>\
             <dependencyManagement><dependencies><dependency><groupId>g</groupId><artifactId>gere</artifactId><version>9</version></dependency></dependencies></dependencyManagement>\
             <dependencies><dependency><groupId>org.apache.logging.log4j</groupId><artifactId>log4j-core</artifactId><version>${log4j.version}</version></dependency>\
             <dependency><groupId>junit</groupId><artifactId>junit</artifactId><version>4.13</version><scope>test</scope></dependency></dependencies></project>",
        );
        let list = scan(dir.path());
        let pkg = find(&list, "@scope/pkg");
        assert_eq!((pkg.version.as_str(), pkg.direct), ("1.1.2", false));
        assert!(find(&list, "left-pad").direct);
        assert!(find(&list, "github.com/gin-gonic/gin").direct);
        assert!(!find(&list, "golang.org/x/text").direct);
        assert!(list.iter().any(|d| d.name == "github.com/a/b"));
        assert_eq!(find(&list, "Django").version, "3.0.0");
        assert_eq!(find(&list, "requests").version, "2.19.0");
        assert!(!list.iter().any(|d| d.name == "flask"));
        assert_eq!(
            find(&list, "org.apache.logging.log4j:log4j-core").version,
            "2.14.1"
        );
        assert!(find(&list, "junit:junit").dev);
        assert!(!list.iter().any(|d| d.name == "g:gere"));
        assert_eq!(
            find(&list, "Django").source,
            PathBuf::from("requirements.txt")
        );
    }

    #[test]
    fn installed_packages_are_never_scanned() {
        let dir = tempfile::tempdir().unwrap();
        write(
            dir.path(),
            "node_modules/x/package.json",
            r#"{"dependencies":{"y":"1.0.0"}}"#,
        );
        write(
            dir.path(),
            "target/Cargo.lock",
            "[[package]]\nname=\"z\"\nversion=\"1.0.0\"\nsource=\"r\"\n",
        );
        assert!(scan(dir.path()).is_empty());
    }
}

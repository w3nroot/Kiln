//! Les mises à jour : la dernière version publiée de chaque dépendance directe, comparée à celle du projet.
//!
//! Registres interrogés : l'index creux de crates.io, le registre npm, PyPI, le proxy des modules Go et Maven Central.
//! Chaque requête envoie le nom d'un paquet, rien d'autre.

use std::{cmp::Ordering, thread, time::Duration};

use serde_json::Value;

use super::deps::{Dependency, Ecosystem};
use crate::task::Task;

/// De combien la dernière version dépasse celle du projet.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Bump {
    Major,
    Minor,
    Patch,
    Other,
}

impl Bump {
    pub fn label(self) -> &'static str {
        match self {
            Bump::Major => "majeure",
            Bump::Minor => "mineure",
            Bump::Patch => "correctif",
            Bump::Other => "autre",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Update {
    pub dependency: Dependency,
    pub latest: String,
    pub bump: Bump,
}

/// Les composantes numériques d'une version (`1.2.3-beta.1` → `[1, 2, 3, 1]`) et si elle est une préversion.
fn parts(version: &str) -> (Vec<u64>, bool) {
    let version = version.trim().trim_start_matches(['v', 'V']);
    let prerelease = version.contains(['-', '+']) && {
        let tail = version.split_once(['-', '+']).map_or("", |(_, t)| t);
        version.contains('-') && !tail.is_empty()
    };
    let core = version.split(['-', '+']).next().unwrap_or(version);
    let numbers = core
        .split('.')
        .map(|p| {
            p.chars()
                .take_while(char::is_ascii_digit)
                .collect::<String>()
        })
        .map(|p| p.parse().unwrap_or(0))
        .collect();
    (numbers, prerelease)
}

/// Compare deux versions « à la semver », sans exiger qu'elles le soient : `1.10` > `1.9`, `1.0.0-rc` < `1.0.0`.
pub fn compare(a: &str, b: &str) -> Ordering {
    let ((pa, rc_a), (pb, rc_b)) = (parts(a), parts(b));
    for i in 0..pa.len().max(pb.len()) {
        let order = pa.get(i).unwrap_or(&0).cmp(pb.get(i).unwrap_or(&0));
        if order != Ordering::Equal {
            return order;
        }
    }
    rc_b.cmp(&rc_a)
}

pub fn bump(current: &str, latest: &str) -> Bump {
    let (c, _) = parts(current);
    let (l, _) = parts(latest);
    let at = |v: &[u64], i: usize| v.get(i).copied().unwrap_or(0);
    if at(&l, 0) != at(&c, 0) {
        Bump::Major
    } else if at(&l, 1) != at(&c, 1) {
        // En 0.x, une version mineure peut casser : elle compte comme majeure.
        if at(&c, 0) == 0 {
            Bump::Major
        } else {
            Bump::Minor
        }
    } else if at(&l, 2) != at(&c, 2) {
        Bump::Patch
    } else {
        Bump::Other
    }
}

fn agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(15)))
        .user_agent("Kiln-security-panel")
        .build()
        .into()
}

fn get(agent: &ureq::Agent, url: &str) -> Result<String, String> {
    agent
        .get(url)
        .call()
        .map_err(|e| e.to_string())?
        .body_mut()
        .read_to_string()
        .map_err(|e| e.to_string())
}

/// Le chemin d'un paquet dans l'index creux de crates.io.
pub fn crates_index_path(name: &str) -> String {
    let name = name.to_ascii_lowercase();
    match name.len() {
        1 => format!("1/{name}"),
        2 => format!("2/{name}"),
        3 => format!("3/{}/{name}", &name[..1]),
        _ => format!("{}/{}/{name}", &name[..2], &name[2..4]),
    }
}

/// La plus haute version stable d'un index creux (une version JSON par ligne), sans les retirées.
pub fn crates_latest(index: &str) -> Option<String> {
    index
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .filter(|v| v.get("yanked").and_then(Value::as_bool) != Some(true))
        .filter_map(|v| v.get("vers")?.as_str().map(str::to_owned))
        .filter(|v| !parts(v).1)
        .max_by(|a, b| compare(a, b))
}

/// L'adresse d'un module dans le proxy Go : les majuscules s'écrivent `!minuscule`.
fn go_escape(module: &str) -> String {
    module
        .chars()
        .flat_map(|c| {
            if c.is_ascii_uppercase() {
                vec!['!', c.to_ascii_lowercase()]
            } else {
                vec![c]
            }
        })
        .collect()
}

/// La dernière version publiée d'une dépendance, `None` si le registre n'en connaît pas.
pub fn latest(dep: &Dependency) -> Result<Option<String>, String> {
    let agent = agent();
    let name = &dep.name;
    Ok(match dep.ecosystem {
        Ecosystem::Crates => crates_latest(&get(
            &agent,
            &format!("https://index.crates.io/{}", crates_index_path(name)),
        )?),
        Ecosystem::Npm => {
            let json: Value = serde_json::from_str(&get(
                &agent,
                &format!(
                    "https://registry.npmjs.org/{}/latest",
                    name.replace('/', "%2F")
                ),
            )?)
            .map_err(|e| e.to_string())?;
            json.get("version")
                .and_then(Value::as_str)
                .map(str::to_owned)
        }
        Ecosystem::PyPi => {
            let json: Value =
                serde_json::from_str(&get(&agent, &format!("https://pypi.org/pypi/{name}/json"))?)
                    .map_err(|e| e.to_string())?;
            json.pointer("/info/version")
                .and_then(Value::as_str)
                .map(str::to_owned)
        }
        Ecosystem::Go => {
            let json: Value = serde_json::from_str(&get(
                &agent,
                &format!("https://proxy.golang.org/{}/@latest", go_escape(name)),
            )?)
            .map_err(|e| e.to_string())?;
            json.get("Version")
                .and_then(Value::as_str)
                .map(str::to_owned)
        }
        Ecosystem::Maven => {
            let (group, artifact) = name.split_once(':').ok_or("nom Maven illisible")?;
            let xml = get(
                &agent,
                &format!(
                    "https://repo1.maven.org/maven2/{}/{artifact}/maven-metadata.xml",
                    group.replace('.', "/")
                ),
            )?;
            let tag = |t: &str| {
                let start = xml.find(&format!("<{t}>"))? + t.len() + 2;
                let end = xml[start..].find(&format!("</{t}>"))?;
                Some(xml[start..start + end].trim().to_owned())
            };
            tag("release").or_else(|| tag("latest"))
        }
    })
}

/// Les mises à jour des dépendances directes (ou de toutes), la plus lourde d'abord. Les paquets que le registre ne
/// connaît pas (dépôts privés) sont ignorés. Interroge huit registres à la fois.
pub fn check(dependencies: &[Dependency], all: bool) -> Vec<Update> {
    let wanted: Vec<&Dependency> = dependencies.iter().filter(|d| all || d.direct).collect();
    let results = std::sync::Mutex::new(Vec::new());
    let next = std::sync::atomic::AtomicUsize::new(0);
    thread::scope(|scope| {
        for _ in 0..8.min(wanted.len()) {
            scope.spawn(|| {
                loop {
                    let ix = next.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    let Some(dep) = wanted.get(ix) else { break };
                    if let Ok(Some(latest)) = latest(dep)
                        && compare(&latest, &dep.version) == Ordering::Greater
                    {
                        let bump = bump(&dep.version, &latest);
                        results.lock().expect("verrou").push(Update {
                            dependency: (*dep).clone(),
                            latest,
                            bump,
                        });
                    }
                }
            });
        }
    });
    let mut updates = results.into_inner().expect("verrou");
    updates.sort_by(|a, b| (a.bump, &a.dependency.name).cmp(&(b.bump, &b.dependency.name)));
    updates
}

/// La commande qui met à jour une dépendance, exécutée depuis la racine du projet ; `None` quand elle ne s'écrit pas
/// (Maven, ou une montée majeure de crate qui demande de changer `Cargo.toml`).
pub fn command(update: &Update) -> Option<Task> {
    let dep = &update.dependency;
    let dir = dep.source.parent().filter(|p| !p.as_os_str().is_empty());
    let dir_text = dir.map(|d| d.to_string_lossy().into_owned());
    let (program, args): (&str, Vec<String>) = match dep.ecosystem {
        Ecosystem::Crates => {
            if update.bump == Bump::Major {
                return None;
            }
            let mut args = vec!["update".to_owned(), "-p".into(), dep.name.clone()];
            if let Some(dir) = &dir_text {
                args.extend(["--manifest-path".into(), format!("{dir}/Cargo.toml")]);
            }
            ("cargo", args)
        }
        Ecosystem::Npm => {
            let mut args = Vec::new();
            if let Some(dir) = &dir_text {
                args.extend(["--prefix".to_owned(), dir.clone()]);
            }
            args.extend(["install".into(), format!("{}@{}", dep.name, update.latest)]);
            ("npm", args)
        }
        Ecosystem::Go => (
            "go",
            vec!["get".into(), format!("{}@{}", dep.name, update.latest)],
        ),
        Ecosystem::PyPi => (
            crate::platform::PYTHON,
            vec![
                "-m".into(),
                "pip".into(),
                "install".into(),
                format!("{}=={}", dep.name, update.latest),
            ],
        ),
        Ecosystem::Maven => return None,
    };
    Some(Task {
        dir: None,
        label: format!("{program} {}", args.join(" ")),
        program: program.into(),
        args,
    })
}

/// Vrai quand `package.json` déclare ce paquet avec une version exacte (« 4.17.15 », pas « ^4.17.15 ») : la mise à jour
/// doit alors garder l'épinglage, sans quoi npm écrit `^` et desserre silencieusement la contrainte.
fn npm_pinned(root: &std::path::Path, source: &std::path::Path, name: &str) -> bool {
    let manifest = root
        .join(source.parent().unwrap_or(std::path::Path::new("")))
        .join("package.json");
    let Ok(text) = std::fs::read_to_string(manifest) else {
        return false;
    };
    let Ok(json) = serde_json::from_str::<serde_json::Value>(&text) else {
        return false;
    };
    ["dependencies", "devDependencies", "optionalDependencies"]
        .iter()
        .filter_map(|section| json.get(section)?.get(name)?.as_str())
        .any(|spec| {
            spec.starts_with(|c: char| c.is_ascii_digit())
                && spec
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '+'))
        })
}

/// Comme [`command`], en gardant l'épinglage exact d'un paquet npm que le projet épingle.
pub fn command_in(root: &std::path::Path, update: &Update) -> Option<Task> {
    let mut task = command(update)?;
    let dep = &update.dependency;
    if dep.ecosystem == Ecosystem::Npm && npm_pinned(root, &dep.source, &dep.name) {
        task.args.push("--save-exact".into());
        task.label.push_str(" --save-exact");
    }
    Some(task)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dep(ecosystem: Ecosystem, name: &str, version: &str, source: &str) -> Dependency {
        Dependency {
            ecosystem,
            name: name.into(),
            version: version.into(),
            direct: true,
            dev: false,
            source: source.into(),
        }
    }

    #[test]
    fn versions_compare_numerically_and_prereleases_come_first() {
        assert_eq!(compare("1.10.0", "1.9.9"), Ordering::Greater);
        assert_eq!(compare("1.0.0-rc.1", "1.0.0"), Ordering::Less);
        assert_eq!(compare("v2.0", "2.0.0"), Ordering::Equal);
        assert_eq!(compare("0.9.0", "1.0.0"), Ordering::Less);
        assert_eq!(compare("1.2.3+build", "1.2.3"), Ordering::Equal);
    }

    #[test]
    fn bumps_are_classified_and_zero_dot_minor_counts_as_major() {
        assert_eq!(bump("1.2.3", "2.0.0"), Bump::Major);
        assert_eq!(bump("1.2.3", "1.3.0"), Bump::Minor);
        assert_eq!(bump("1.2.3", "1.2.9"), Bump::Patch);
        assert_eq!(bump("0.3.1", "0.4.0"), Bump::Major);
        assert_eq!(bump("0.3.1", "0.3.2"), Bump::Patch);
    }

    #[test]
    fn crates_index_paths_and_latest_version() {
        assert_eq!(crates_index_path("a"), "1/a");
        assert_eq!(crates_index_path("ab"), "2/ab");
        assert_eq!(crates_index_path("syn"), "3/s/syn");
        assert_eq!(crates_index_path("Serde"), "se/rd/serde");
        let index = "{\"vers\":\"1.0.0\",\"yanked\":false}\n{\"vers\":\"1.10.0\",\"yanked\":false}\n{\"vers\":\"1.11.0\",\"yanked\":true}\n{\"vers\":\"2.0.0-beta.1\",\"yanked\":false}\n";
        assert_eq!(crates_latest(index).as_deref(), Some("1.10.0"));
        assert_eq!(go_escape("github.com/Azure/x"), "github.com/!azure/x");
    }

    #[test]
    fn update_commands_follow_the_ecosystem_and_the_manifest_folder() {
        let up = |dependency, latest: &str| {
            let bump = bump(&dependency_version(&dependency), latest);
            Update {
                dependency,
                latest: latest.into(),
                bump,
            }
        };
        fn dependency_version(d: &Dependency) -> String {
            d.version.clone()
        }
        let cargo = command(&up(
            dep(Ecosystem::Crates, "serde", "1.0.1", "Cargo.lock"),
            "1.0.9",
        ))
        .unwrap();
        assert_eq!(cargo.label, "cargo update -p serde");
        let nested = command(&up(
            dep(Ecosystem::Crates, "serde", "1.0.1", "app/Cargo.lock"),
            "1.0.9",
        ))
        .unwrap();
        assert_eq!(
            nested.label,
            "cargo update -p serde --manifest-path app/Cargo.toml"
        );
        assert!(
            command(&up(
                dep(Ecosystem::Crates, "serde", "1.0.1", "Cargo.lock"),
                "2.0.0"
            ))
            .is_none()
        );
        let npm = command(&up(
            dep(Ecosystem::Npm, "lodash", "4.17.15", "web/package-lock.json"),
            "4.17.21",
        ))
        .unwrap();
        assert_eq!(npm.label, "npm --prefix web install lodash@4.17.21");
        let go = command(&up(
            dep(Ecosystem::Go, "github.com/a/b", "v1.0.0", "go.mod"),
            "v1.2.0",
        ))
        .unwrap();
        assert_eq!(go.label, "go get github.com/a/b@v1.2.0");
        assert!(command(&up(dep(Ecosystem::Maven, "g:a", "1.0", "pom.xml"), "1.1")).is_none());
    }

    /// Contre les vrais registres : `RSDEV_TEST_NET=1` (n'envoie que des noms de paquets publics).
    #[test]
    fn registries_answer_when_the_network_is_allowed() {
        if std::env::var("RSDEV_TEST_NET").is_err() {
            return;
        }
        for (ecosystem, name) in [
            (Ecosystem::Crates, "serde"),
            (Ecosystem::Npm, "lodash"),
            (Ecosystem::Npm, "@babel/core"),
            (Ecosystem::PyPi, "requests"),
            (Ecosystem::Go, "github.com/gin-gonic/gin"),
            (Ecosystem::Maven, "org.apache.logging.log4j:log4j-core"),
        ] {
            let version = latest(&dep(ecosystem, name, "0.0.1", "x")).unwrap();
            assert!(
                version
                    .as_deref()
                    .is_some_and(|v| compare(v, "0.0.1") == Ordering::Greater),
                "{name} : {version:?}"
            );
        }
    }

    #[test]
    fn an_exactly_pinned_npm_package_keeps_its_pin_and_a_range_is_left_alone() {
        let up = |dependency: Dependency, latest: &str| Update {
            dependency,
            latest: latest.into(),
            bump: Bump::Major,
        };
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("web")).unwrap();
        std::fs::write(
            dir.path().join("web/package.json"),
            r#"{"dependencies":{"lodash":"4.17.15","axios":"^1.0.0"},"devDependencies":{"jest":"29.0.0"}}"#,
        )
        .unwrap();
        let task = |name: &str| {
            command_in(
                dir.path(),
                &up(
                    dep(Ecosystem::Npm, name, "1.0.0", "web/package-lock.json"),
                    "2.0.0",
                ),
            )
            .unwrap()
        };
        assert!(
            task("lodash").args.contains(&"--save-exact".to_owned()),
            "{:?}",
            task("lodash")
        );
        assert!(task("lodash").label.ends_with("--save-exact"));
        assert!(task("jest").args.contains(&"--save-exact".to_owned()));
        assert!(!task("axios").args.contains(&"--save-exact".to_owned()));
        // Sans package.json lisible, ou pour un autre écosystème, rien ne change.
        let elsewhere = command_in(
            dir.path(),
            &up(
                dep(Ecosystem::Npm, "lodash", "1.0.0", "autre/package-lock.json"),
                "2.0.0",
            ),
        )
        .unwrap();
        assert!(!elsewhere.args.contains(&"--save-exact".to_owned()));
        let go = command_in(
            dir.path(),
            &up(dep(Ecosystem::Go, "x/y", "v1.0.0", "go.mod"), "v1.1.0"),
        )
        .unwrap();
        assert!(!go.args.contains(&"--save-exact".to_owned()));
    }
}

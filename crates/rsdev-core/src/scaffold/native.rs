//! Rust, Go et Python.

use std::{fs, path::Path};

use super::{Context, Kind, Plan};

/// Ajoute `mod nom;` après les déclarations de modules, à sa place alphabétique.
fn declare_module(text: &str, name: &str) -> String {
    let declared = |line: &str| {
        let line = line
            .trim_start_matches("pub ")
            .trim_start_matches("pub(crate) ");
        line.strip_prefix("mod ")?
            .strip_suffix(';')
            .map(str::to_owned)
    };
    let lines: Vec<&str> = text.lines().collect();
    let modules: Vec<usize> = (0..lines.len())
        .filter(|&i| !lines[i].starts_with(' ') && declared(lines[i]).is_some())
        .collect();
    // Public comme ses voisins.
    let public = modules
        .iter()
        .filter(|&&i| lines[i].starts_with("pub mod "))
        .count()
        * 2
        > modules.len();
    let line = if public {
        format!("pub mod {name};")
    } else {
        format!("mod {name};")
    };
    let at = modules
        .iter()
        .find(|&&i| declared(lines[i]).is_some_and(|m| m.as_str() > name))
        .copied()
        .or_else(|| modules.last().map(|i| i + 1))
        .unwrap_or_else(|| {
            // Sans module : après la documentation du fichier.
            let docs = lines.iter().take_while(|l| l.starts_with("//!")).count();
            if docs > 0 && lines.get(docs).is_some_and(|l| l.is_empty()) {
                docs + 1
            } else {
                docs
            }
        });
    let mut out: Vec<String> = lines.iter().map(|l| (*l).to_owned()).collect();
    out.insert(at.min(out.len()), line);
    out.join("\n") + "\n"
}

fn rust(context: &Context) -> Plan {
    let name = context.name().snake();
    // À la racine d'un crate, les modules vivent dans `src/`.
    let dir = if context.dir == context.module && context.module.join("src").is_dir() {
        context.module.join("src")
    } else {
        context.dir.clone()
    };
    let mut plan = Plan::default();
    // Des tests écrits à côté du code : le nouveau module commence avec le sien.
    let inline = context
        .samples(|p| p.ends_with(".rs"))
        .iter()
        .any(|(_, text)| text.contains("#[cfg(test)]"));
    let content = if inline {
        plan.tested = Some("cargo test".to_owned());
        "#[cfg(test)]\nmod tests {\n    #[test]\n    fn works() {}\n}\n".to_owned()
    } else {
        String::new()
    };
    plan.file(dir.join(format!("{name}.rs")), content);
    let beside = dir
        .file_name()
        .and_then(|d| Some(dir.parent()?.join(format!("{}.rs", d.to_string_lossy()))));
    let parent = ["mod.rs", "lib.rs", "main.rs"]
        .iter()
        .map(|f| dir.join(f))
        .chain(beside)
        .find(|p| p.is_file());
    if let Some(parent) = parent
        && let Ok(text) = fs::read_to_string(&parent)
        && !text.lines().any(|l| l.ends_with(&format!("mod {name};")))
    {
        plan.edit.push((parent, declare_module(&text, &name)));
    }
    plan
}

/// Le paquet Go d'un dossier : celui de ses fichiers, sinon son nom.
fn go_package(context: &Context, dir: &Path) -> String {
    context
        .paths()
        .filter(|p| p.parent() == Some(dir) && p.extension().is_some_and(|e| e == "go"))
        .filter(|p| !p.to_string_lossy().ends_with("_test.go"))
        .filter_map(|p| fs::read_to_string(p).ok())
        .find_map(|text| {
            text.lines()
                .find_map(|l| l.strip_prefix("package ").map(|p| p.trim().to_owned()))
        })
        .unwrap_or_else(|| {
            if dir == context.module {
                "main".to_owned()
            } else {
                dir.file_name().map_or_else(
                    || "main".to_owned(),
                    |n| {
                        n.to_string_lossy()
                            .chars()
                            .filter(char::is_ascii_alphanumeric)
                            .collect::<String>()
                            .to_lowercase()
                    },
                )
            }
        })
}

fn go(context: &Context) -> Plan {
    let name = context.name();
    let file = name.snake();
    let package = go_package(context, &context.dir);
    let kind = name.pascal();
    let mut plan = Plan::default();
    plan.file(
        context.dir.join(format!("{file}.go")),
        format!("package {package}\n\ntype {kind} struct {{\n}}\n"),
    );
    plan.test(
        context.dir.join(format!("{file}_test.go")),
        format!(
            "package {package}\n\nimport \"testing\"\n\nfunc Test{kind}(t *testing.T) {{\n}}\n"
        ),
        "go test",
    );
    plan
}

/// Le test d'un module Python : pytest ou unittest selon le projet, dans `tests/` s'il y range les siens.
fn python_test(context: &Context, file: &str, class: Option<&str>, plan: &mut Plan) {
    let written = context.samples(|p| {
        let name = p.rsplit('/').next().unwrap_or(p);
        name.ends_with(".py") && (name.starts_with("test_") || name.ends_with("_test.py"))
    });
    let declared = [
        "pyproject.toml",
        "requirements.txt",
        "requirements-dev.txt",
        "setup.cfg",
    ]
    .iter()
    .any(|f| fs::read_to_string(context.module.join(f)).is_ok_and(|t| t.contains("pytest")));
    let unittest = written.iter().any(|(_, t)| t.contains("unittest.TestCase"));
    let pytest = !unittest
        && (declared
            || !written.is_empty()
            || context.module.join("conftest.py").is_file()
            || context.module.join("pytest.ini").is_file());
    if !pytest && !unittest {
        return;
    }
    let apart = context.module.join("tests");
    let dir = if written.iter().any(|(p, _)| p.starts_with(&apart)) {
        apart
    } else {
        context.dir.clone()
    };
    // Le chemin d'import, depuis la racine du module (sans le dossier `src`).
    let inside = context
        .dir
        .strip_prefix(&context.module)
        .unwrap_or(Path::new(""));
    let package = inside
        .components()
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .filter(|c| c != "src")
        .collect::<Vec<_>>()
        .join(".");
    let (import, subject) = match (class, package.is_empty()) {
        (Some(class), true) => (format!("from {file} import {class}"), format!("{class}()")),
        (Some(class), false) => (
            format!("from {package}.{file} import {class}"),
            format!("{class}()"),
        ),
        (None, true) => (format!("import {file}"), file.to_owned()),
        (None, false) => (format!("from {package} import {file}"), file.to_owned()),
    };
    let content = if pytest {
        format!("{import}\n\n\ndef test_{file}():\n    assert {subject} is not None\n")
    } else {
        let name = class.map_or_else(|| super::Name::new(file).pascal(), str::to_owned);
        format!(
            "import unittest\n\n{import}\n\n\nclass {name}Test(unittest.TestCase):\n    def test_{file}(self):\n        self.assertIsNotNone({subject})\n"
        )
    };
    let framework = if pytest { "pytest" } else { "unittest" };
    plan.test(dir.join(format!("test_{file}.py")), content, framework);
}

/// Le test d'un module Python déjà écrit : un cas par classe ou fonction publique.
pub(super) fn python_existing(
    context: &Context,
    source: &str,
    file: &str,
) -> Option<(std::path::PathBuf, String, &'static str)> {
    let found = regex::Regex::new(r"(?m)^(?:async\s+)?(?:def|class)\s+([A-Za-z]\w*)")
        .ok()?
        .captures_iter(source)
        .map(|c| c[1].to_owned())
        .take(20)
        .collect::<Vec<_>>();
    let mut plan = Plan::default();
    python_test(context, file, None, &mut plan);
    let (path, content) = plan.create.pop()?;
    let framework = if plan.tested.as_deref() == Some("unittest") {
        "unittest"
    } else {
        "pytest"
    };
    if found.is_empty() {
        return Some((path, content, framework));
    }
    let import = content
        .lines()
        .find(|l| l.contains("import ") && l.contains(file))?;
    let cases: String = if framework == "pytest" {
        found
            .iter()
            .map(|n| format!("\n\ndef test_{n}():\n    assert {file}.{n} is not None\n"))
            .collect()
    } else {
        found
            .iter()
            .map(|n| {
                format!("\n    def test_{n}(self):\n        self.assertIsNotNone({file}.{n})\n")
            })
            .collect()
    };
    let content = if framework == "pytest" {
        format!("{import}\n{cases}")
    } else {
        let name = super::Name::new(file).pascal();
        format!("import unittest\n\n{import}\n\n\nclass {name}Test(unittest.TestCase):{cases}")
    };
    Some((path, content, framework))
}

fn python(context: &Context, class: bool) -> Plan {
    let name = context.name();
    let content = if class {
        format!("class {}:\n    pass\n", name.pascal())
    } else {
        String::new()
    };
    let mut plan = Plan::default();
    let file = name.snake();
    plan.file(context.dir.join(format!("{file}.py")), content);
    let subject = class.then(|| name.pascal());
    python_test(context, &file, subject.as_deref(), &mut plan);
    // Un paquet, comme ses voisins : `__init__.py` s'il manque et que le projet en a.
    let init = context.dir.join("__init__.py");
    if context.dir != context.module
        && !init.exists()
        && context
            .paths()
            .any(|p| p.file_name().is_some_and(|f| f == "__init__.py"))
    {
        plan.file(init, String::new());
    }
    plan
}

pub(super) fn plan(context: &Context, kind: Kind) -> Result<Plan, String> {
    Ok(match kind {
        Kind::RustModule => rust(context),
        Kind::GoFile => go(context),
        Kind::PythonModule => python(context, false),
        Kind::PythonClass => python(context, true),
        _ => return Err("Modèle inconnu".to_owned()),
    })
}

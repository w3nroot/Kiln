//! Avec quoi le projet teste : la cible `test` d'`angular.json` ou de Nx, les tests déjà écrits, les fichiers de
//! configuration, puis les dépendances. Et comment il les range (`.spec` ou `.test`, dossier `__tests__`).

use std::{
    fs,
    path::{Path, PathBuf},
};

use serde_json::Value;

use super::Context;
use crate::stack::package_dependencies;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Runner {
    /// Jasmine, lancé par Karma.
    Jasmine,
    Jest,
    Vitest,
    Mocha,
    /// `node --test`.
    Node,
}

#[derive(Clone, Debug)]
pub(super) struct Js {
    pub(super) runner: Runner,
    /// `describe`, `it`… doivent être importés : le projet ne les rend pas globaux.
    explicit: bool,
}

impl Js {
    pub(super) fn new(runner: Runner, explicit: bool) -> Js {
        Js { runner, explicit }
    }

    pub(super) fn label(&self) -> &'static str {
        match self.runner {
            Runner::Jasmine => "Jasmine (Karma)",
            Runner::Jest => "Jest",
            Runner::Vitest => "Vitest",
            Runner::Mocha => "Mocha",
            Runner::Node => "node --test",
        }
    }

    /// Les imports en tête d'un test qui emploie `names` (`describe`, `it`, `expect`, `beforeEach`).
    pub(super) fn header(&self, names: &[&str]) -> String {
        let without_expect: Vec<&str> = names.iter().copied().filter(|n| *n != "expect").collect();
        let list = |names: &[&str]| names.join(", ");
        match self.runner {
            Runner::Vitest if self.explicit => {
                format!("import {{ {} }} from 'vitest';\n", list(names))
            }
            Runner::Jest if self.explicit => {
                format!("import {{ {} }} from '@jest/globals';\n", list(names))
            }
            Runner::Node => format!(
                "import assert from 'node:assert';\nimport {{ {} }} from 'node:test';\n",
                list(&without_expect)
            ),
            Runner::Mocha => "import assert from 'node:assert';\n".to_owned(),
            _ => String::new(),
        }
    }

    /// Vérifie que `value` existe, dans l'écriture de l'outil.
    pub(super) fn truthy(&self, value: &str) -> String {
        match self.runner {
            Runner::Mocha | Runner::Node => format!("assert.ok({value})"),
            _ => format!("expect({value}).toBeTruthy()"),
        }
    }
}

/// Le dossier visé et ses parents, jusqu'à la racine du projet.
fn ancestors<'a>(context: &'a Context) -> impl Iterator<Item = &'a Path> {
    context
        .dir
        .ancestors()
        .take_while(|d| d.starts_with(&context.stack.root))
}

fn read_json(path: &Path) -> Option<Value> {
    serde_json::from_str(&fs::read_to_string(path).ok()?).ok()
}

/// La cible `test` qui vaut pour le dossier : son outil, et si c'est le constructeur d'Angular (globales activées).
fn from_target(context: &Context) -> Option<(Runner, bool)> {
    let classify = |target: &Value| {
        let builder = target["builder"]
            .as_str()
            .or_else(|| target["executor"].as_str())?;
        let official = builder.ends_with(":unit-test");
        let runner = if builder.contains("jest") {
            Runner::Jest
        } else if builder.contains("vitest") || builder.contains("vite:test") {
            Runner::Vitest
        } else if builder.contains("karma") {
            Runner::Jasmine
        } else if official {
            match target["options"]["runner"].as_str() {
                Some("karma") => Runner::Jasmine,
                _ => Runner::Vitest,
            }
        } else {
            return None;
        };
        Some((runner, official))
    };
    let target_of = |project: &Value| {
        ["architect", "targets"]
            .iter()
            .find_map(|key| classify(&project[*key]["test"]))
    };
    ancestors(context).find_map(|dir| {
        if let Some(json) = read_json(&dir.join("project.json"))
            && let Some(found) = target_of(&json)
        {
            return Some(found);
        }
        let json = read_json(&dir.join("angular.json"))?;
        let projects = json["projects"].as_object()?;
        let root_of = |p: &Value| p["root"].as_str().unwrap_or("").to_owned();
        projects
            .values()
            .filter(|p| context.dir.starts_with(dir.join(root_of(p))))
            .max_by_key(|p| root_of(p).len())
            // Depuis la racine de l'espace de travail, l'unique projet (ou le premier) fait foi.
            .or_else(|| projects.values().next())
            .and_then(target_of)
    })
}

fn specs(context: &Context) -> Vec<String> {
    context
        .samples(|p| {
            [".spec.", ".test."].iter().any(|s| p.contains(s))
                && [".ts", ".tsx", ".js", ".jsx"]
                    .iter()
                    .any(|e| p.ends_with(e))
        })
        .into_iter()
        .map(|(_, text)| text)
        .collect()
}

fn imports(text: &str, module: &str) -> bool {
    text.contains(&format!("from '{module}'")) || text.contains(&format!("from \"{module}\""))
}

fn from_specs(specs: &[String]) -> Option<Runner> {
    specs.iter().find_map(|text| {
        if imports(text, "vitest") || text.contains("vi.fn(") || text.contains("vi.mock(") {
            Some(Runner::Vitest)
        } else if imports(text, "@jest/globals")
            || text.contains("jest.fn(")
            || text.contains("jest.mock(")
        {
            Some(Runner::Jest)
        } else if text.contains("jasmine.") {
            Some(Runner::Jasmine)
        } else if imports(text, "node:test") {
            Some(Runner::Node)
        } else if imports(text, "chai") {
            Some(Runner::Mocha)
        } else {
            None
        }
    })
}

fn has_file(context: &Context, stems: &[&str]) -> bool {
    ancestors(context).any(|dir| {
        stems.iter().any(|stem| {
            ["js", "ts", "mjs", "cjs", "mts", "json"]
                .iter()
                .any(|ext| dir.join(format!("{stem}.{ext}")).is_file())
        })
    })
}

fn from_files_and_packages(context: &Context) -> Option<Runner> {
    for (stems, runner) in [
        (["vitest.config", "vitest.workspace"], Runner::Vitest),
        (["jest.config", "jest.preset"], Runner::Jest),
        (["karma.conf", "karma.conf"], Runner::Jasmine),
    ] {
        if has_file(context, &stems) {
            return Some(runner);
        }
    }
    let packages: Vec<Value> = ancestors(context)
        .filter_map(|d| read_json(&d.join("package.json")))
        .collect();
    let by_dependency = packages.iter().find_map(|json| {
        let dependencies = package_dependencies(json);
        let has = |name: &str| dependencies.contains_key(name);
        if has("vitest") {
            Some(Runner::Vitest)
        } else if has("jest") || has("jest-preset-angular") {
            Some(Runner::Jest)
        } else if has("karma") || has("jasmine-core") {
            Some(Runner::Jasmine)
        } else if has("mocha") {
            Some(Runner::Mocha)
        } else {
            None
        }
    });
    by_dependency.or_else(|| {
        packages.iter().find_map(|json| {
            let script = json["scripts"]["test"].as_str()?;
            [
                ("vitest", Runner::Vitest),
                ("jest", Runner::Jest),
                ("node --test", Runner::Node),
                ("mocha", Runner::Mocha),
            ]
            .into_iter()
            .find(|(needle, _)| script.contains(needle))
            .map(|(_, runner)| runner)
        })
    })
}

/// `describe` et `it` sont-ils fournis sans import ?
fn globals(context: &Context, specs: &[String]) -> bool {
    let configured = ancestors(context).any(|dir| {
        ["tsconfig.json", "tsconfig.spec.json", "tsconfig.app.json"]
            .iter()
            .any(|f| fs::read_to_string(dir.join(f)).is_ok_and(|t| t.contains("vitest/globals")))
            || ["vitest.config", "vite.config"].iter().any(|stem| {
                ["ts", "js", "mts", "mjs"].iter().any(|ext| {
                    fs::read_to_string(dir.join(format!("{stem}.{ext}")))
                        .is_ok_and(|t| t.contains("globals: true"))
                })
            })
    });
    // Des tests qui écrivent `describe(` sans rien importer le prouvent aussi.
    configured
        || specs.iter().any(|t| {
            t.contains("describe(") && !imports(t, "vitest") && !imports(t, "@jest/globals")
        })
}

/// L'outil de test JavaScript du dossier ; `None` si rien n'en annonce.
pub(super) fn javascript(context: &Context) -> Option<Js> {
    let target = from_target(context);
    let specs = specs(context);
    let runner = target
        .map(|(runner, _)| runner)
        .or_else(|| from_specs(&specs))
        .or_else(|| from_files_and_packages(context))?;
    let explicit = match runner {
        Runner::Vitest => {
            specs.iter().any(|t| imports(t, "vitest"))
                || !(target.is_some_and(|(_, official)| official) || globals(context, &specs))
        }
        Runner::Jest => specs.iter().any(|t| imports(t, "@jest/globals")),
        _ => false,
    };
    Some(Js::new(runner, explicit))
}

/// Où écrire le test de `file` rangé dans `dir`, et le chemin pour l'importer : à côté, ou dans `__tests__` si les
/// voisins y sont ; `.spec` ou `.test` selon eux.
pub(super) fn place(
    context: &Context,
    dir: &Path,
    file: &str,
    extension: &str,
    default: &str,
) -> (PathBuf, String) {
    let existing: Vec<String> = context
        .paths()
        .map(|p| p.to_string_lossy().into_owned())
        .filter(|p| {
            (p.contains(".spec.") || p.contains(".test."))
                && [".ts", ".tsx", ".js", ".jsx"]
                    .iter()
                    .any(|e| p.ends_with(e))
        })
        .collect();
    let specs = existing.iter().filter(|p| p.contains(".spec.")).count();
    let suffix = if existing.is_empty() {
        default
    } else if specs * 2 > existing.len() {
        "spec"
    } else {
        "test"
    };
    let apart = !existing.is_empty()
        && existing
            .iter()
            .filter(|p| p.contains("/__tests__/"))
            .count()
            * 2
            > existing.len();
    let name = format!("{file}.{suffix}.{extension}");
    if apart {
        (dir.join("__tests__").join(name), format!("../{file}"))
    } else {
        (dir.join(name), format!("./{file}"))
    }
}

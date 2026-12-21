//! La couverture de code : lancer les tests du projet avec l'outil de couverture de son langage, lire le résultat (lcov
//! ou profil Go) et dire, ligne par ligne, ce que les tests ont exécuté.
//!
//! Rust passe par `cargo llvm-cov`, JavaScript et TypeScript par Vitest, Jest ou le `node --test` intégré, Python par
//! `coverage.py`, Go par `go test -coverprofile`. Un outil absent donne le message de son installation.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;

/// Ce que les tests ont exécuté dans un fichier : numéro de ligne (à partir de 1) → nombre de passages.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FileCoverage {
    pub lines: BTreeMap<u32, u64>,
}

impl FileCoverage {
    /// Les lignes exécutées au moins une fois, puis celles qui ne l'ont jamais été.
    pub fn split(&self) -> (Vec<u32>, Vec<u32>) {
        let covered = self
            .lines
            .iter()
            .filter(|&(_, &n)| n > 0)
            .map(|(&l, _)| l)
            .collect();
        let missed = self
            .lines
            .iter()
            .filter(|&(_, &n)| n == 0)
            .map(|(&l, _)| l)
            .collect();
        (covered, missed)
    }
}

pub type Coverage = BTreeMap<PathBuf, FileCoverage>;

/// Lignes couvertes et lignes qui comptent, tous fichiers confondus.
pub fn totals(coverage: &Coverage) -> (usize, usize) {
    coverage.values().fold((0, 0), |(covered, total), file| {
        let (hit, missed) = file.split();
        (covered + hit.len(), total + hit.len() + missed.len())
    })
}

pub fn percent(covered: usize, total: usize) -> f32 {
    if total == 0 {
        0.
    } else {
        covered as f32 * 100. / total as f32
    }
}

fn absolute(root: &Path, file: &str) -> PathBuf {
    let path = Path::new(file);
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        root.join(path)
    }
}

/// Lit un rapport lcov (`SF:` le fichier, `DA:ligne,passages`). Plusieurs blocs d'un même fichier s'additionnent.
pub fn parse_lcov(text: &str, root: &Path) -> Coverage {
    let mut out = Coverage::new();
    let mut current: Option<PathBuf> = None;
    for line in text.lines() {
        if let Some(file) = line.strip_prefix("SF:") {
            current = Some(absolute(root, file.trim()));
        } else if let Some(data) = line.strip_prefix("DA:") {
            let Some(file) = &current else {
                continue;
            };
            let mut parts = data.split(',');
            let (Some(number), Some(hits)) = (parts.next(), parts.next()) else {
                continue;
            };
            if let (Ok(number), Ok(hits)) = (number.parse::<u32>(), hits.trim().parse::<f64>()) {
                *out.entry(file.clone())
                    .or_default()
                    .lines
                    .entry(number)
                    .or_insert(0) += hits as u64;
            }
        } else if line == "end_of_record" {
            current = None;
        }
    }
    out
}

/// Lit un profil `go test -coverprofile` : `fichier:début.col,fin.col instructions passages`. Les chemins sont ceux des
/// paquets (`module/dossier/fichier.go`) : le nom du module, lu dans `go.mod`, est retiré pour retrouver le fichier.
pub fn parse_go(text: &str, root: &Path) -> Coverage {
    let module = std::fs::read_to_string(root.join("go.mod"))
        .ok()
        .and_then(|m| {
            m.lines()
                .find_map(|l| l.strip_prefix("module ").map(|n| n.trim().to_owned()))
        })
        .unwrap_or_default();
    let mut out = Coverage::new();
    for line in text.lines().skip_while(|l| l.starts_with("mode:")) {
        let Some((file, rest)) = line.rsplit_once(':') else {
            continue;
        };
        let mut parts = rest.split_whitespace();
        let (Some(range), Some(_statements), Some(hits)) =
            (parts.next(), parts.next(), parts.next())
        else {
            continue;
        };
        let Some((start, end)) = range.split_once(',') else {
            continue;
        };
        let line_of = |position: &str| {
            position
                .split('.')
                .next()
                .and_then(|l| l.parse::<u32>().ok())
        };
        let (Some(first), Some(last), Ok(hits)) =
            (line_of(start), line_of(end), hits.parse::<u64>())
        else {
            continue;
        };
        let relative = file
            .strip_prefix(module.as_str())
            .map(|r| r.trim_start_matches('/'))
            .unwrap_or(file);
        let entry = out.entry(root.join(relative)).or_default();
        for number in first..=last {
            // Un bloc couvert l'emporte sur un bloc manqué qui partage la ligne.
            let slot = entry.lines.entry(number).or_insert(0);
            *slot = (*slot).max(hits);
        }
    }
    out
}

/// Ce qu'il faut lancer pour mesurer la couverture, et où lire le résultat.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plan {
    /// Les commandes à la suite : la couverture se lit après la dernière, même si elle échoue (des tests rouges ne
    /// l'empêchent pas).
    pub steps: Vec<(String, Vec<String>)>,
    /// Le fichier produit, et son format.
    pub output: PathBuf,
    pub go: bool,
    pub label: String,
    /// Ce qu'on dit quand le premier programme manque.
    pub hint: String,
}

fn temp_name(name: &str) -> PathBuf {
    static COUNT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    std::env::temp_dir().join(format!(
        "kiln-coverage-{}-{}-{name}",
        std::process::id(),
        COUNT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ))
}

fn step(program: &str, args: &[&str]) -> (String, Vec<String>) {
    (
        program.to_owned(),
        args.iter().map(|a| (*a).to_owned()).collect(),
    )
}

const FROM_KILN: &str = "Installez-le depuis « Outils des langages » (⇧⌘A)";

/// La façon de mesurer la couverture de ce projet, d'après ses fichiers ; `None` si aucun test n'est reconnu.
pub fn plan(root: &Path) -> Option<Plan> {
    let (has, dependencies) = (
        |name: &str| root.join(name).is_file(),
        crate::task::node_dependencies(root),
    );
    let dep = |name: &str| dependencies.iter().any(|d| d == name);
    if has("Cargo.toml") {
        let output = temp_name("lcov.info");
        return Some(Plan {
            steps: vec![(
                "cargo".into(),
                vec![
                    "llvm-cov".into(),
                    // Sans cela, un seul test en échec et il n'y a pas de rapport.
                    "--ignore-run-fail".into(),
                    "--lcov".into(),
                    "--output-path".into(),
                    output.to_string_lossy().into_owned(),
                ],
            )],
            output,
            go: false,
            label: "cargo llvm-cov".into(),
            hint: FROM_KILN.into(),
        });
    }
    if has("go.mod") {
        let output = temp_name("go.out");
        let file = output.to_string_lossy().into_owned();
        return Some(Plan {
            steps: vec![(
                "go".into(),
                vec![
                    "test".into(),
                    "./...".into(),
                    format!("-coverprofile={file}"),
                ],
            )],
            output,
            go: true,
            label: "go test -coverprofile".into(),
            hint: "Installez Go (go.dev/dl)".into(),
        });
    }
    if has("package.json") {
        if dep("vitest") {
            let dir = temp_name("vitest");
            let dir_text = dir.to_string_lossy().into_owned();
            return Some(Plan {
                steps: vec![(
                    "npx".into(),
                    vec![
                        "vitest".into(),
                        "run".into(),
                        "--coverage".into(),
                        "--coverage.reporter=lcov".into(),
                        format!("--coverage.reportsDirectory={dir_text}"),
                    ],
                )],
                output: dir.join("lcov.info"),
                go: false,
                label: "vitest --coverage".into(),
                hint: "Installez-le : npm install -D @vitest/coverage-v8".into(),
            });
        }
        if dep("jest") {
            let dir = temp_name("jest");
            let dir_text = dir.to_string_lossy().into_owned();
            return Some(Plan {
                steps: vec![(
                    "npx".into(),
                    vec![
                        "jest".into(),
                        "--coverage".into(),
                        "--coverageReporters=lcov".into(),
                        format!("--coverageDirectory={dir_text}"),
                    ],
                )],
                output: dir.join("lcov.info"),
                go: false,
                label: "jest --coverage".into(),
                hint: "Installez Jest : npm install -D jest".into(),
            });
        }
        let output = temp_name("node.lcov");
        let file = output.to_string_lossy().into_owned();
        return Some(Plan {
            steps: vec![(
                "node".into(),
                vec![
                    "--test".into(),
                    "--experimental-test-coverage".into(),
                    "--test-reporter=lcov".into(),
                    format!("--test-reporter-destination={file}"),
                ],
            )],
            output,
            go: false,
            label: "node --test (couverture)".into(),
            hint: "Il faut Node 22 ou plus".into(),
        });
    }
    let python = [
        "pyproject.toml",
        "requirements.txt",
        "setup.py",
        "pytest.ini",
        "conftest.py",
    ];
    if python.iter().any(|name| has(name)) {
        let output = temp_name("py.lcov");
        let file = output.to_string_lossy().into_owned();
        let pytest = has("pytest.ini")
            || has("conftest.py")
            || std::fs::read_to_string(root.join("pyproject.toml"))
                .is_ok_and(|t| t.contains("pytest"))
            || std::fs::read_to_string(root.join("requirements.txt"))
                .is_ok_and(|t| t.contains("pytest"));
        let run = if pytest {
            step(
                crate::platform::PYTHON,
                &["-m", "coverage", "run", "-m", "pytest"],
            )
        } else {
            step(
                crate::platform::PYTHON,
                &["-m", "coverage", "run", "-m", "unittest", "discover"],
            )
        };
        return Some(Plan {
            steps: vec![
                run,
                (
                    crate::platform::PYTHON.into(),
                    vec![
                        "-m".into(),
                        "coverage".into(),
                        "lcov".into(),
                        "-o".into(),
                        file,
                    ],
                ),
            ],
            output,
            go: false,
            label: "coverage.py".into(),
            hint: FROM_KILN.into(),
        });
    }
    None
}

/// Lance les tests avec la couverture et lit le résultat.
pub fn run(root: &Path) -> Result<Coverage, String> {
    let plan = plan(root).ok_or("Aucun test reconnu dans ce projet (Rust, Go, Node, Python)")?;
    let _ = std::fs::remove_file(&plan.output);
    let last = plan.steps.len() - 1;
    for (ix, (program, args)) in plan.steps.iter().enumerate() {
        let output = crate::platform::command(program)
            .args(args)
            .current_dir(root)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .output()
            .map_err(|e| format!("{program} : {e}. {}", plan.hint))?;
        if output.status.success() {
            continue;
        }
        let stderr = String::from_utf8_lossy(&output.stderr);
        let missing = stderr.contains("no such command")
            || stderr.contains("No module named")
            || stderr.contains("could not determine")
            || stderr.contains("command not found")
            || stderr.contains("not found");
        // Des tests qui échouent laissent quand même une couverture ; un outil absent n'en laisse pas.
        if missing && !plan.output.is_file() {
            return Err(format!(
                "{} n'est pas disponible. {}",
                plan.label, plan.hint
            ));
        }
        if ix < last && !missing {
            // L'étape qui lance les tests peut échouer sans empêcher de lire la couverture : on continue.
            continue;
        }
        if !plan.output.is_file() {
            let detail = stderr
                .lines()
                .rev()
                .find(|l| !l.trim().is_empty())
                .unwrap_or("échec");
            return Err(format!("{} a échoué : {detail}", plan.label));
        }
    }
    let text = std::fs::read_to_string(&plan.output)
        .map_err(|_| format!("{} n'a produit aucun rapport. {}", plan.label, plan.hint))?;
    let _ = std::fs::remove_file(&plan.output);
    let coverage = if plan.go {
        parse_go(&text, root)
    } else {
        parse_lcov(&text, root)
    };
    if coverage.is_empty() {
        return Err("La couverture est vide : aucun fichier du projet n'a été exécuté".into());
    }
    Ok(coverage)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    fn project(files: &[(&str, &str)]) -> PathBuf {
        static COUNT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "kiln-cov-test-{}-{}",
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

    #[test]
    fn lcov_is_read_per_file_and_summed() {
        let text = "TN:\nSF:src/a.js\nDA:1,3\nDA:2,0\nDA:3,1\nend_of_record\nSF:/abs/b.js\nDA:5,0\nend_of_record\nSF:src/a.js\nDA:2,4\nend_of_record\n";
        let root = Path::new("/projet");
        let coverage = parse_lcov(text, root);
        let a = &coverage[&root.join("src/a.js")];
        assert_eq!(a.lines[&1], 3);
        // Deux blocs du même fichier s'additionnent.
        assert_eq!(a.lines[&2], 4);
        assert_eq!(coverage[Path::new("/abs/b.js")].split(), (vec![], vec![5]));
        let (covered, total) = totals(&coverage);
        assert_eq!((covered, total), (3, 4));
        assert!((percent(covered, total) - 75.).abs() < 0.01);
        assert_eq!(percent(0, 0), 0.);
    }

    #[test]
    fn a_go_profile_is_mapped_back_to_files_and_the_best_block_wins() {
        let dir = project(&[("go.mod", "module demo/app\n\ngo 1.21\n")]);
        let text = "mode: set\ndemo/app/calc/calc.go:3.20,5.2 1 1\ndemo/app/calc/calc.go:6.20,8.2 1 0\ndemo/app/calc/calc.go:5.5,6.10 1 0\n";
        let coverage = parse_go(text, &dir);
        let file = &coverage[&dir.join("calc/calc.go")];
        assert_eq!(file.lines[&3], 1);
        assert_eq!(file.lines[&4], 1);
        // La ligne 5 est dans un bloc couvert et dans un bloc manqué : le couvert l'emporte.
        assert_eq!(file.lines[&5], 1);
        assert_eq!(file.lines[&7], 0);
    }

    #[test]
    fn the_plan_follows_the_projects_files() {
        let rust = project(&[("Cargo.toml", "[package]")]);
        let plan = plan(&rust).unwrap();
        assert_eq!(plan.steps[0].0, "cargo");
        assert!(plan.steps[0].1.contains(&"llvm-cov".to_owned()));
        assert!(plan.steps[0].1.contains(&"--ignore-run-fail".to_owned()));
        let go = project(&[("go.mod", "module x")]);
        assert!(super::plan(&go).unwrap().go);
        let vitest = project(&[("package.json", r#"{"devDependencies":{"vitest":"1"}}"#)]);
        assert_eq!(super::plan(&vitest).unwrap().steps[0].1[0], "vitest");
        let jest = project(&[("package.json", r#"{"devDependencies":{"jest":"1"}}"#)]);
        assert_eq!(super::plan(&jest).unwrap().steps[0].1[0], "jest");
        let node = project(&[("package.json", "{}")]);
        assert_eq!(super::plan(&node).unwrap().steps[0].0, "node");
        let python = project(&[("requirements.txt", "pytest\n")]);
        let steps = super::plan(&python).unwrap().steps;
        assert_eq!(steps.len(), 2);
        assert!(steps[0].1.contains(&"pytest".to_owned()));
        let plain = project(&[("setup.py", "")]);
        assert!(
            super::plan(&plain).unwrap().steps[0]
                .1
                .contains(&"unittest".to_owned())
        );
        assert!(super::plan(&project(&[("readme.txt", "")])).is_none());
        assert!(run(&project(&[("readme.txt", "")])).is_err());
    }

    fn has(program: &str, arg: &str) -> bool {
        Command::new(program)
            .arg(arg)
            .output()
            .is_ok_and(|o| o.status.success())
    }

    /// Un vrai `go test` avec couverture : un test sur deux fonctions, dont une jamais appelée.
    #[test]
    fn a_real_go_run_reports_the_uncovered_function() {
        if !has("go", "version") {
            return;
        }
        let dir = project(&[
            ("go.mod", "module demo\n\ngo 1.21\n"),
            (
                "calc.go",
                "package demo\n\nfunc Add(a, b int) int {\n\treturn a + b\n}\n\nfunc Unused() int {\n\treturn 42\n}\n",
            ),
            (
                "calc_test.go",
                "package demo\n\nimport \"testing\"\n\nfunc TestAdd(t *testing.T) {\n\tif Add(1, 2) != 3 {\n\t\tt.Fatal(\"x\")\n\t}\n}\n",
            ),
        ]);
        let coverage = run(&dir).unwrap();
        let file = &coverage[&dir.join("calc.go")];
        let (covered, missed) = file.split();
        assert!(covered.contains(&4), "{covered:?}");
        assert!(missed.contains(&8), "{missed:?}");
        assert!(!coverage.contains_key(&dir.join("calc_test.go")));
    }

    /// Un vrai `node --test` avec couverture.
    #[test]
    fn a_real_node_run_reports_covered_lines() {
        if !has("node", "--version") {
            return;
        }
        let dir = project(&[
            ("package.json", "{}"),
            (
                "util.js",
                "export function add(a, b) {\n  return a + b\n}\nexport function never() {\n  return 0\n}\n",
            ),
            (
                "util.test.js",
                "import { test } from 'node:test'\nimport assert from 'node:assert'\nimport { add } from './util.js'\ntest('add', () => assert.strictEqual(add(1, 2), 3))\n",
            ),
        ]);
        let Ok(coverage) = run(&dir) else {
            // Une version de Node sans ce rapporteur n'est pas un échec de Kiln.
            return;
        };
        let file = &coverage[&dir.join("util.js")];
        assert!(file.split().0.contains(&2));
        assert!(file.split().1.contains(&5));
    }

    #[test]
    fn a_conftest_alone_makes_a_python_project() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("conftest.py"), "").unwrap();
        let plan = plan(dir.path()).unwrap();
        assert!(plan.steps[0].1.contains(&"pytest".to_owned()));
    }
}

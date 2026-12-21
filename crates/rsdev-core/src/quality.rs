//! La qualité du code : formatage, correction automatique et lint selon la configuration du projet.
//!
//! Kiln ne réinvente pas Prettier, ESLint, Biome ou Ruff : il détecte ceux que le projet configure, retrouve leur
//! exécutable (`node_modules/.bin`, `.venv`, puis le `PATH`) et les fait travailler sur l'entrée standard, de sorte que
//! rien n'est écrit sur le disque avant l'enregistrement. Un projet sans outil configuré garde le formatage de son
//! serveur de langage.

use std::{
    io::{Read as _, Write as _},
    path::{Path, PathBuf},
    process::Stdio,
    thread,
    time::{Duration, Instant},
};

use serde_json::Value;

use crate::task::Task;

/// Au-delà, l'outil est arrêté : un formatage ne doit jamais geler l'éditeur.
const TIMEOUT: Duration = Duration::from_secs(20);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Tool {
    Prettier,
    Biome,
    Eslint,
    Ruff,
    Black,
}

impl Tool {
    pub const ALL: [Tool; 5] = [
        Tool::Prettier,
        Tool::Biome,
        Tool::Eslint,
        Tool::Ruff,
        Tool::Black,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Tool::Prettier => "Prettier",
            Tool::Biome => "Biome",
            Tool::Eslint => "ESLint",
            Tool::Ruff => "Ruff",
            Tool::Black => "Black",
        }
    }

    fn binary_name(self) -> &'static str {
        match self {
            Tool::Prettier => "prettier",
            Tool::Biome => "biome",
            Tool::Eslint => "eslint",
            Tool::Ruff => "ruff",
            Tool::Black => "black",
        }
    }

    fn node(self) -> bool {
        matches!(self, Tool::Prettier | Tool::Biome | Tool::Eslint)
    }

    /// La commande qui installe l'outil, à montrer quand il est configuré mais absent.
    pub fn install_hint(self) -> &'static str {
        match self {
            Tool::Prettier => "npm install --save-dev prettier",
            Tool::Biome => "npm install --save-dev --save-exact @biomejs/biome",
            Tool::Eslint => "npm install --save-dev eslint",
            Tool::Ruff => "pip install ruff",
            Tool::Black => "pip install black",
        }
    }
}

const PRETTIER_FILES: &[&str] = &[
    ".prettierrc",
    ".prettierrc.json",
    ".prettierrc.yml",
    ".prettierrc.yaml",
    ".prettierrc.json5",
    ".prettierrc.js",
    ".prettierrc.cjs",
    ".prettierrc.mjs",
    ".prettierrc.toml",
    "prettier.config.js",
    "prettier.config.cjs",
    "prettier.config.mjs",
    "prettier.config.ts",
];
const BIOME_FILES: &[&str] = &["biome.json", "biome.jsonc"];
const ESLINT_FILES: &[&str] = &[
    "eslint.config.js",
    "eslint.config.mjs",
    "eslint.config.cjs",
    "eslint.config.ts",
    "eslint.config.mts",
    "eslint.config.cts",
    ".eslintrc",
    ".eslintrc.js",
    ".eslintrc.cjs",
    ".eslintrc.json",
    ".eslintrc.yaml",
    ".eslintrc.yml",
];
const RUFF_FILES: &[&str] = &["ruff.toml", ".ruff.toml"];

const PRETTIER_EXT: &[&str] = &[
    "js", "jsx", "mjs", "cjs", "ts", "tsx", "mts", "cts", "json", "jsonc", "json5", "css", "scss",
    "less", "html", "vue", "svelte", "md", "mdx", "yaml", "yml", "graphql", "gql",
];
const BIOME_EXT: &[&str] = &[
    "js", "jsx", "mjs", "cjs", "ts", "tsx", "mts", "cts", "json", "jsonc", "css", "graphql",
];
const ESLINT_EXT: &[&str] = &[
    "js", "jsx", "mjs", "cjs", "ts", "tsx", "mts", "cts", "vue", "svelte",
];
const PYTHON_EXT: &[&str] = &["py", "pyi"];

fn extension(file: &Path) -> String {
    file.extension()
        .map(|e| e.to_string_lossy().to_lowercase())
        .unwrap_or_default()
}

/// Les dossiers à regarder, du plus proche du fichier jusqu'à la racine du projet.
fn directories(root: &Path, file: &Path) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    let mut current = file.parent();
    while let Some(dir) = current {
        if !dir.starts_with(root) {
            break;
        }
        dirs.push(dir.to_path_buf());
        if dir == root {
            return dirs;
        }
        current = dir.parent();
    }
    if dirs.last().is_none_or(|d| d != root) {
        dirs.push(root.to_path_buf());
    }
    dirs
}

fn package_json(dir: &Path) -> Option<Value> {
    serde_json::from_str(&std::fs::read_to_string(dir.join("package.json")).ok()?).ok()
}

fn pyproject_mentions(dir: &Path, section: &str) -> bool {
    std::fs::read_to_string(dir.join("pyproject.toml")).is_ok_and(|text| text.contains(section))
}

/// Le fichier qui configure l'outil pour ce fichier source, le plus proche d'abord.
pub fn config_for(tool: Tool, root: &Path, file: &Path) -> Option<String> {
    for dir in directories(root, file) {
        let named = |names: &[&str]| {
            names
                .iter()
                .find(|n| dir.join(n).is_file())
                .map(|n| (*n).to_owned())
        };
        let found = match tool {
            Tool::Prettier => named(PRETTIER_FILES).or_else(|| {
                let package = package_json(&dir)?;
                if package.get("prettier").is_some() {
                    Some("package.json (clé prettier)".to_owned())
                } else {
                    ["dependencies", "devDependencies"]
                        .iter()
                        .any(|s| package.get(s).and_then(|d| d.get("prettier")).is_some())
                        .then(|| "package.json (dépendance)".to_owned())
                }
            }),
            Tool::Biome => named(BIOME_FILES),
            Tool::Eslint => named(ESLINT_FILES).or_else(|| {
                package_json(&dir)?
                    .get("eslintConfig")
                    .map(|_| "package.json (eslintConfig)".to_owned())
            }),
            Tool::Ruff => named(RUFF_FILES).or_else(|| {
                pyproject_mentions(&dir, "[tool.ruff").then(|| "pyproject.toml".to_owned())
            }),
            Tool::Black => {
                pyproject_mentions(&dir, "[tool.black").then(|| "pyproject.toml".to_owned())
            }
        };
        if found.is_some() {
            return found;
        }
    }
    None
}

/// L'outil qui formate ce fichier d'après la configuration du projet, s'il y en a un.
pub fn formatter_for(root: &Path, file: &Path) -> Option<Tool> {
    let ext = extension(file);
    let ext = ext.as_str();
    let configured = |tool| config_for(tool, root, file).is_some();
    if PRETTIER_EXT.contains(&ext) && configured(Tool::Prettier) {
        Some(Tool::Prettier)
    } else if BIOME_EXT.contains(&ext) && configured(Tool::Biome) {
        Some(Tool::Biome)
    } else if PYTHON_EXT.contains(&ext) && configured(Tool::Ruff) {
        Some(Tool::Ruff)
    } else if PYTHON_EXT.contains(&ext) && configured(Tool::Black) {
        Some(Tool::Black)
    } else {
        None
    }
}

/// L'outil qui analyse (et peut corriger) ce fichier d'après la configuration du projet.
pub fn linter_for(root: &Path, file: &Path) -> Option<Tool> {
    let ext = extension(file);
    let ext = ext.as_str();
    if ESLINT_EXT.contains(&ext) && config_for(Tool::Eslint, root, file).is_some() {
        Some(Tool::Eslint)
    } else if PYTHON_EXT.contains(&ext) && config_for(Tool::Ruff, root, file).is_some() {
        Some(Tool::Ruff)
    } else {
        None
    }
}

fn executable(path: PathBuf) -> Option<PathBuf> {
    ["", ".cmd", ".exe"]
        .iter()
        .map(|suffix| {
            let mut name = path.clone().into_os_string();
            name.push(suffix);
            PathBuf::from(name)
        })
        .find(|candidate| candidate.is_file())
}

/// L'exécutable de l'outil : celui du projet d'abord (`node_modules/.bin`, `.venv`), puis le `PATH`.
pub fn binary(tool: Tool, root: &Path, file: &Path) -> Option<PathBuf> {
    let name = tool.binary_name();
    for dir in directories(root, file) {
        let local = if tool.node() {
            executable(dir.join("node_modules/.bin").join(name))
        } else {
            executable(dir.join(".venv/bin").join(name))
                .or_else(|| executable(dir.join("venv/bin").join(name)))
        };
        if local.is_some() {
            return local;
        }
    }
    std::env::split_paths(&std::env::var_os("PATH")?).find_map(|dir| executable(dir.join(name)))
}

struct Output {
    status: i32,
    stdout: String,
    stderr: String,
}

/// Lance l'outil, lui donne `input` sur son entrée standard et attend au plus [`TIMEOUT`].
fn run(program: &Path, args: &[String], cwd: &Path, input: &str) -> Result<Output, String> {
    run_for(program, args, cwd, input, TIMEOUT)
}

fn run_for(
    program: &Path,
    args: &[String],
    cwd: &Path,
    input: &str,
    timeout: Duration,
) -> Result<Output, String> {
    let mut child = crate::platform::command(program)
        .args(args)
        .current_dir(cwd)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("lancement impossible : {e}"))?;
    let mut stdin = child.stdin.take().ok_or("entrée standard indisponible")?;
    let input = input.to_owned();
    // Écrire dans un fil à part : un outil qui répond avant d'avoir tout lu ne doit pas bloquer l'éditeur.
    let writer = thread::spawn(move || {
        let _ = stdin.write_all(input.as_bytes());
    });
    let read = |pipe: Option<Box<dyn std::io::Read + Send>>| {
        thread::spawn(move || {
            let mut text = String::new();
            if let Some(mut pipe) = pipe {
                let mut bytes = Vec::new();
                let _ = pipe.read_to_end(&mut bytes);
                text = String::from_utf8_lossy(&bytes).into_owned();
            }
            text
        })
    };
    let out = read(
        child
            .stdout
            .take()
            .map(|p| Box::new(p) as Box<dyn std::io::Read + Send>),
    );
    let err = read(
        child
            .stderr
            .take()
            .map(|p| Box::new(p) as Box<dyn std::io::Read + Send>),
    );
    let started = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status.code().unwrap_or(-1),
            Ok(None) if started.elapsed() > timeout => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("délai dépassé ({} s)", timeout.as_secs()));
            }
            Ok(None) => thread::sleep(Duration::from_millis(15)),
            Err(e) => return Err(e.to_string()),
        }
    };
    let _ = writer.join();
    Ok(Output {
        status,
        stdout: out.join().unwrap_or_default(),
        stderr: err.join().unwrap_or_default(),
    })
}

/// Les premières lignes utiles d'un message d'erreur d'outil.
fn brief(text: &str) -> String {
    let lines: Vec<&str> = text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .take(3)
        .collect();
    if lines.is_empty() {
        "échec sans message".to_owned()
    } else {
        lines.join(" · ")
    }
}

fn missing(tool: Tool) -> String {
    format!(
        "{} est configuré mais introuvable : {}",
        tool.name(),
        tool.install_hint()
    )
}

fn path_text(file: &Path) -> String {
    file.to_string_lossy().into_owned()
}

/// Le texte formaté par l'outil, selon la configuration la plus proche du fichier.
pub fn format(tool: Tool, root: &Path, file: &Path, text: &str) -> Result<String, String> {
    let program = binary(tool, root, file).ok_or_else(|| missing(tool))?;
    let path = path_text(file);
    let args: Vec<String> = match tool {
        Tool::Prettier => vec!["--stdin-filepath".into(), path],
        Tool::Biome => vec!["format".into(), format!("--stdin-file-path={path}")],
        Tool::Ruff => vec!["format".into(), "--stdin-filename".into(), path, "-".into()],
        Tool::Black => vec!["-q".into(), "--stdin-filename".into(), path, "-".into()],
        Tool::Eslint => return Ok(text.to_owned()),
    };
    let output = run(&program, &args, root, text)?;
    if output.status != 0 {
        return Err(brief(&output.stderr));
    }
    // Une sortie vide pour un fichier qui ne l'est pas est un outil en échec : on ne vide jamais un fichier.
    if output.stdout.is_empty() && !text.trim().is_empty() {
        return Err("sortie vide, le fichier est laissé tel quel".to_owned());
    }
    Ok(output.stdout)
}

/// Un problème signalé par un linter.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Issue {
    /// À partir de 1.
    pub line: u32,
    pub column: u32,
    pub end_line: u32,
    pub end_column: u32,
    pub error: bool,
    pub message: String,
    pub rule: Option<String>,
}

fn number(value: Option<&Value>, default: u32) -> u32 {
    value.and_then(Value::as_u64).map_or(default, |n| n as u32)
}

/// La sortie de `eslint --format json` : les problèmes, et le texte corrigé quand `--fix-dry-run` en a produit un.
pub fn parse_eslint(json: &str) -> Result<(Vec<Issue>, Option<String>), String> {
    let results: Value =
        serde_json::from_str(json).map_err(|e| format!("sortie d'ESLint illisible : {e}"))?;
    let first = results.get(0).ok_or("ESLint n'a rien renvoyé")?;
    let issues = first
        .get("messages")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        // « File ignored… » n'est pas un problème du code : le fichier est simplement hors du périmètre.
        .filter(|m| {
            m.get("ruleId").is_some_and(|r| !r.is_null())
                || m.get("fatal").and_then(Value::as_bool) == Some(true)
        })
        .map(|m| {
            let line = number(m.get("line"), 1);
            let column = number(m.get("column"), 1);
            Issue {
                line,
                column,
                end_line: number(m.get("endLine"), line),
                end_column: number(m.get("endColumn"), column + 1),
                error: number(m.get("severity"), 1) >= 2,
                message: m
                    .get("message")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned(),
                rule: m.get("ruleId").and_then(Value::as_str).map(str::to_owned),
            }
        })
        .collect();
    let fixed = first
        .get("output")
        .and_then(Value::as_str)
        .map(str::to_owned);
    Ok((issues, fixed))
}

/// La sortie de `ruff check --output-format json`.
pub fn parse_ruff(json: &str) -> Result<Vec<Issue>, String> {
    let list: Value =
        serde_json::from_str(json).map_err(|e| format!("sortie de Ruff illisible : {e}"))?;
    Ok(list
        .as_array()
        .into_iter()
        .flatten()
        .map(|m| {
            let start = m.get("location");
            let end = m.get("end_location");
            let line = number(start.and_then(|l| l.get("row")), 1);
            let column = number(start.and_then(|l| l.get("column")), 1);
            Issue {
                line,
                column,
                end_line: number(end.and_then(|l| l.get("row")), line),
                end_column: number(end.and_then(|l| l.get("column")), column + 1),
                // Ruff ne distingue pas erreur et avertissement : un code de règle est un avertissement.
                error: m
                    .get("code")
                    .and_then(Value::as_str)
                    .is_some_and(|c| c.starts_with("E9") || c == "F821"),
                message: m
                    .get("message")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned(),
                rule: m.get("code").and_then(Value::as_str).map(str::to_owned),
            }
        })
        .collect())
}

/// Les problèmes que le linter du projet trouve dans ce texte.
pub fn lint(tool: Tool, root: &Path, file: &Path, text: &str) -> Result<Vec<Issue>, String> {
    let program = binary(tool, root, file).ok_or_else(|| missing(tool))?;
    let path = path_text(file);
    match tool {
        Tool::Eslint => {
            let args = vec![
                "--format".into(),
                "json".into(),
                "--stdin".into(),
                "--stdin-filename".into(),
                path,
            ];
            let output = run(&program, &args, root, text)?;
            // 0 : rien à dire, 1 : des problèmes, 2 : l'outil lui-même a échoué (configuration, plugin manquant…).
            if output.status >= 2 || output.stdout.trim().is_empty() {
                return Err(brief(&output.stderr));
            }
            Ok(parse_eslint(&output.stdout)?.0)
        }
        Tool::Ruff => {
            let args = vec![
                "check".into(),
                "--output-format".into(),
                "json".into(),
                "--stdin-filename".into(),
                path,
                "-".into(),
            ];
            let output = run(&program, &args, root, text)?;
            if output.status >= 2 || output.stdout.trim().is_empty() {
                return Err(brief(&output.stderr));
            }
            parse_ruff(&output.stdout)
        }
        _ => Ok(Vec::new()),
    }
}

/// Le texte après les corrections automatiques du linter (`eslint --fix`, `ruff check --fix`).
pub fn fix(tool: Tool, root: &Path, file: &Path, text: &str) -> Result<String, String> {
    let program = binary(tool, root, file).ok_or_else(|| missing(tool))?;
    let path = path_text(file);
    match tool {
        Tool::Eslint => {
            let args = vec![
                "--fix-dry-run".into(),
                "--format".into(),
                "json".into(),
                "--stdin".into(),
                "--stdin-filename".into(),
                path,
            ];
            let output = run(&program, &args, root, text)?;
            if output.status >= 2 || output.stdout.trim().is_empty() {
                return Err(brief(&output.stderr));
            }
            Ok(parse_eslint(&output.stdout)?
                .1
                .unwrap_or_else(|| text.to_owned()))
        }
        Tool::Ruff => {
            let args = vec![
                "check".into(),
                "--fix".into(),
                "--exit-zero".into(),
                "--stdin-filename".into(),
                path,
                "-".into(),
            ];
            let output = run(&program, &args, root, text)?;
            if output.status != 0 || (output.stdout.is_empty() && !text.trim().is_empty()) {
                return Err(brief(&output.stderr));
            }
            Ok(output.stdout)
        }
        _ => Ok(text.to_owned()),
    }
}

/// Un problème et le fichier qui le porte, pour l'analyse de tout le projet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileIssue {
    pub path: PathBuf,
    pub issue: Issue,
}

/// Le chemin d'un fichier rapporté par un outil, rattaché à la racine du projet s'il est relatif.
fn absolute(root: &Path, file: &str) -> PathBuf {
    let path = PathBuf::from(file);
    if path.is_absolute() {
        path
    } else {
        root.join(path)
    }
}

/// La sortie de `eslint . --format json` : les problèmes de tous les fichiers.
pub fn parse_eslint_project(json: &str, root: &Path) -> Result<Vec<FileIssue>, String> {
    let results: Value =
        serde_json::from_str(json).map_err(|e| format!("sortie d'ESLint illisible : {e}"))?;
    let mut all = Vec::new();
    for result in results.as_array().into_iter().flatten() {
        let Some(file) = result.get("filePath").and_then(Value::as_str) else {
            continue;
        };
        let single = Value::Array(vec![result.clone()]).to_string();
        for issue in parse_eslint(&single)?.0 {
            all.push(FileIssue {
                path: absolute(root, file),
                issue,
            });
        }
    }
    Ok(all)
}

/// La sortie de `ruff check --output-format json .` : les problèmes de tous les fichiers.
pub fn parse_ruff_project(json: &str, root: &Path) -> Result<Vec<FileIssue>, String> {
    let list: Value =
        serde_json::from_str(json).map_err(|e| format!("sortie de Ruff illisible : {e}"))?;
    let mut all = Vec::new();
    for item in list.as_array().into_iter().flatten() {
        let Some(file) = item.get("filename").and_then(Value::as_str) else {
            continue;
        };
        let one = Value::Array(vec![item.clone()]).to_string();
        for issue in parse_ruff(&one)? {
            all.push(FileIssue {
                path: absolute(root, file),
                issue,
            });
        }
    }
    Ok(all)
}

/// Les linters configurés pour ce projet, installés ou non.
pub fn project_linters(root: &Path) -> Vec<Tool> {
    let probe = root.join("fichier");
    [Tool::Eslint, Tool::Ruff]
        .into_iter()
        .filter(|tool| config_for(*tool, root, &probe).is_some())
        .collect()
}

/// Lit la sortie JSON d'un linter lancé sur tout le projet.
type ProjectParser = fn(&str, &Path) -> Result<Vec<FileIssue>, String>;

/// Analyse tout le projet d'un coup (un seul processus), avec un délai plus long qu'un fichier seul.
pub fn lint_project(tool: Tool, root: &Path) -> Result<Vec<FileIssue>, String> {
    let program = binary(tool, root, &root.join("fichier")).ok_or_else(|| missing(tool))?;
    let (args, parse): (Vec<String>, ProjectParser) = match tool {
        Tool::Eslint => (
            ["--format", "json", "."].map(String::from).to_vec(),
            parse_eslint_project,
        ),
        Tool::Ruff => (
            ["check", "--output-format", "json", "."]
                .map(String::from)
                .to_vec(),
            parse_ruff_project,
        ),
        _ => return Ok(Vec::new()),
    };
    let output = run_for(&program, &args, root, "", Duration::from_secs(180))?;
    if output.status >= 2 || output.stdout.trim().is_empty() {
        return Err(brief(&output.stderr));
    }
    parse(&output.stdout, root)
}

/// La version que l'outil annonce (`prettier --version`), pour l'afficher dans le panneau.
pub fn version(tool: Tool, root: &Path) -> Option<String> {
    let program = binary(tool, root, &root.join("fichier"))?;
    let output = run_for(
        &program,
        &["--version".to_owned()],
        root,
        "",
        Duration::from_secs(10),
    )
    .ok()?;
    output
        .stdout
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .map(str::to_owned)
}

/// Ce que Kiln a fait d'un fichier qu'on enregistre.
#[derive(Debug, PartialEq, Eq)]
pub struct Saved {
    pub text: String,
    /// Les outils passés, dans l'ordre (la correction avant le formatage).
    pub steps: Vec<Tool>,
}

/// La chaîne des outils : corrections du linter si `fix_too`, puis formatage si `format`. `None` quand le projet ne
/// configure aucun outil pour ce fichier : le formatage du serveur de langage reste alors le seul.
pub fn on_save(
    root: &Path,
    file: &Path,
    text: &str,
    formatting: bool,
    fix_too: bool,
) -> Result<Option<Saved>, String> {
    let fixer = fix_too.then(|| linter_for(root, file)).flatten();
    let formatter = formatting.then(|| formatter_for(root, file)).flatten();
    if fixer.is_none() && formatter.is_none() {
        return Ok(None);
    }
    let mut current = text.to_owned();
    let mut steps = Vec::new();
    if let Some(tool) = fixer {
        current = fix(tool, root, file, &current).map_err(|e| format!("{} : {e}", tool.name()))?;
        steps.push(tool);
    }
    if let Some(tool) = formatter {
        current =
            format(tool, root, file, &current).map_err(|e| format!("{} : {e}", tool.name()))?;
        steps.push(tool);
    }
    Ok(Some(Saved {
        text: current,
        steps,
    }))
}

/// Ce que Kiln a détecté pour le projet : l'outil, son fichier de configuration, et s'il est installé.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Detection {
    pub tool: Tool,
    pub config: String,
    pub installed: bool,
}

pub fn detect(root: &Path) -> Vec<Detection> {
    let probe = root.join("fichier");
    Tool::ALL
        .into_iter()
        .filter_map(|tool| {
            Some(Detection {
                tool,
                config: config_for(tool, root, &probe)?,
                installed: binary(tool, root, &probe).is_some(),
            })
        })
        .collect()
}

/// Les commandes de projet : formater, analyser et corriger tous les fichiers avec les outils installés.
pub fn project_tasks(root: &Path) -> Vec<Task> {
    let probe = root.join("fichier");
    let mut tasks = Vec::new();
    for detection in detect(root).into_iter().filter(|d| d.installed) {
        let Some(program) = binary(detection.tool, root, &probe) else {
            continue;
        };
        let shown = detection.tool.binary_name();
        let mut add = |what: &str, args: &[&str]| {
            tasks.push(Task {
                dir: None,
                label: format!("Qualité : {what} ({shown} {})", args.join(" ")),
                program: program.to_string_lossy().into_owned(),
                args: args.iter().map(|a| (*a).to_owned()).collect(),
            });
        };
        match detection.tool {
            Tool::Prettier => {
                add("formater le projet", &["--write", "."]);
                add("vérifier le formatage", &["--check", "."]);
            }
            Tool::Biome => {
                add("formater le projet", &["format", "--write", "."]);
                add("analyser le projet", &["lint", "."]);
                add("corriger le projet", &["check", "--write", "."]);
            }
            Tool::Eslint => {
                add("analyser le projet", &["."]);
                add("corriger le projet", &[".", "--fix"]);
            }
            Tool::Ruff => {
                add("formater le projet", &["format", "."]);
                add("analyser le projet", &["check", "."]);
                add("corriger le projet", &["check", "--fix", "."]);
            }
            Tool::Black => add("formater le projet", &["."]),
        }
    }
    tasks
}

#[cfg(all(test, unix))]
mod tests {
    use std::{fs, os::unix::fs::PermissionsExt};

    use super::*;

    /// Un faux outil : un script shell dans `node_modules/.bin` ou `.venv/bin`.
    fn fake(root: &Path, dir: &str, name: &str, script: &str) {
        let dir = root.join(dir);
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join(name);
        fs::write(&path, format!("#!/bin/sh\n{script}\n")).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    }

    #[test]
    fn tools_are_detected_from_the_nearest_configuration() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::create_dir_all(root.join("web/src")).unwrap();
        fs::write(
            root.join("package.json"),
            r#"{"devDependencies":{"prettier":"3"}}"#,
        )
        .unwrap();
        fs::write(root.join("web/eslint.config.mjs"), "export default [];").unwrap();
        fs::write(
            root.join("pyproject.toml"),
            "[tool.ruff]\nline-length = 100\n",
        )
        .unwrap();
        let js = root.join("web/src/app.js");
        assert_eq!(formatter_for(root, &js), Some(Tool::Prettier));
        assert_eq!(linter_for(root, &js), Some(Tool::Eslint));
        assert_eq!(
            config_for(Tool::Prettier, root, &js).as_deref(),
            Some("package.json (dépendance)")
        );
        // Ce fichier-ci est hors de `web/` : ESLint n'y est pas configuré.
        assert_eq!(linter_for(root, &root.join("script.js")), None);
        let py = root.join("outil.py");
        assert_eq!(formatter_for(root, &py), Some(Tool::Ruff));
        assert_eq!(linter_for(root, &py), Some(Tool::Ruff));
        // Une extension que l'outil ne gère pas, ou un fichier sans configuration, n'a pas d'outil.
        assert_eq!(formatter_for(root, &root.join("main.rs")), None);
        let empty = tempfile::tempdir().unwrap();
        assert_eq!(
            formatter_for(empty.path(), &empty.path().join("a.js")),
            None
        );
    }

    /// Le poste a-t-il l'outil dans son `PATH` ? L'assistant d'installation l'y met : les essais ne supposent rien.
    fn on_path(name: &str) -> bool {
        std::env::var_os("PATH")
            .is_some_and(|path| std::env::split_paths(&path).any(|d| d.join(name).is_file()))
    }

    #[test]
    fn a_project_binary_is_preferred_and_a_missing_one_is_explained() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::write(root.join(".prettierrc"), "{}").unwrap();
        let file = root.join("a.js");
        if !on_path("prettier") {
            let error = format(Tool::Prettier, root, &file, "x").unwrap_err();
            assert!(
                error.contains("introuvable") && error.contains("npm install --save-dev prettier"),
                "{error}"
            );
        }
        fake(root, "node_modules/.bin", "prettier", "cat");
        assert_eq!(
            binary(Tool::Prettier, root, &file),
            Some(root.join("node_modules/.bin/prettier"))
        );
    }

    #[test]
    fn saving_fixes_then_formats_through_the_tools_stdin() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::write(root.join(".prettierrc"), "{}").unwrap();
        fs::write(root.join("eslint.config.js"), "export default [];").unwrap();
        // Le faux Prettier met en majuscules ; le faux ESLint « corrige » en retirant les `;`.
        fake(root, "node_modules/.bin", "prettier", "tr a-z A-Z");
        fake(
            root,
            "node_modules/.bin",
            "eslint",
            r#"input=$(cat | sed 's/;//g'); printf '[{"messages":[],"output":%s}]' "$(printf '%s' "$input" | python3 -c 'import json,sys;print(json.dumps(sys.stdin.read()))')""#,
        );
        let file = root.join("a.js");
        let formatted = on_save(root, &file, "let a = 1;", true, false)
            .unwrap()
            .unwrap();
        assert_eq!(formatted.text, "LET A = 1;");
        assert_eq!(formatted.steps, vec![Tool::Prettier]);
        let both = on_save(root, &file, "let a = 1;", true, true)
            .unwrap()
            .unwrap();
        assert_eq!(both.text, "LET A = 1");
        assert_eq!(both.steps, vec![Tool::Eslint, Tool::Prettier]);
        // Sans outil pour ce fichier, rien n'est fait : le serveur de langage reprend la main.
        assert_eq!(
            on_save(root, &root.join("lib.rs"), "fn x(){}", true, true).unwrap(),
            None
        );
    }

    #[test]
    fn a_failing_or_silent_tool_never_empties_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::write(root.join(".prettierrc"), "{}").unwrap();
        let file = root.join("a.js");
        fake(
            root,
            "node_modules/.bin",
            "prettier",
            "echo 'SyntaxError: Unexpected token (1:5)' >&2; exit 2",
        );
        let error = on_save(root, &file, "let = ;", true, false).unwrap_err();
        assert!(
            error.starts_with("Prettier : ") && error.contains("SyntaxError"),
            "{error}"
        );
        fake(root, "node_modules/.bin", "prettier", "cat >/dev/null");
        let error = on_save(root, &file, "let a = 1;", true, false).unwrap_err();
        assert!(error.contains("sortie vide"), "{error}");
        // Un fichier vraiment vide reste vide sans erreur.
        assert_eq!(
            on_save(root, &file, "", true, false).unwrap().unwrap().text,
            ""
        );
    }

    #[test]
    fn linters_output_is_turned_into_located_issues() {
        let eslint = r#"[{"filePath":"/p/a.js","messages":[
            {"ruleId":"no-unused-vars","severity":2,"message":"'a' is assigned a value but never used.","line":1,"column":5,"endLine":1,"endColumn":6},
            {"ruleId":"semi","severity":1,"message":"Missing semicolon.","line":2,"column":10},
            {"ruleId":null,"severity":1,"message":"File ignored because of a matching ignore pattern."}
        ],"output":"fixed"}]"#;
        let (issues, fixed) = parse_eslint(eslint).unwrap();
        assert_eq!(
            issues.len(),
            2,
            "le message « File ignored » n'est pas un problème : {issues:?}"
        );
        assert!(issues[0].error && issues[0].rule.as_deref() == Some("no-unused-vars"));
        assert_eq!(
            (issues[0].line, issues[0].column, issues[0].end_column),
            (1, 5, 6)
        );
        assert!(!issues[1].error);
        assert_eq!(
            (issues[1].end_line, issues[1].end_column),
            (2, 11),
            "sans fin, le problème couvre un caractère"
        );
        assert_eq!(fixed.as_deref(), Some("fixed"));
        assert!(parse_eslint("pas du json").is_err());
        let ruff = r#"[{"code":"F401","message":"`os` imported but unused","location":{"row":1,"column":8},"end_location":{"row":1,"column":10}}]"#;
        let issues = parse_ruff(ruff).unwrap();
        assert_eq!(issues.len(), 1);
        assert_eq!(
            (issues[0].line, issues[0].column, issues[0].end_column),
            (1, 8, 10)
        );
        assert_eq!(issues[0].rule.as_deref(), Some("F401"));
        assert!(parse_ruff("[]").unwrap().is_empty());
    }

    #[test]
    fn a_whole_project_analysis_reads_every_file_and_the_version_is_the_first_line() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::write(root.join("eslint.config.js"), "export default [];").unwrap();
        let json = r#"[
            {"filePath":"/p/a.js","messages":[{"ruleId":"semi","severity":2,"message":"m1","line":3,"column":1}]},
            {"filePath":"/p/b.js","messages":[]},
            {"filePath":"/p/c.js","messages":[{"ruleId":"eqeqeq","severity":1,"message":"m2","line":9,"column":4}]}
        ]"#;
        let all = parse_eslint_project(json, root).unwrap();
        assert_eq!(all.len(), 2);
        assert_eq!(all[0].path, PathBuf::from("/p/a.js"));
        assert_eq!(all[1].issue.line, 9);
        let ruff = r#"[{"code":"F401","message":"x","filename":"src/m.py","location":{"row":2,"column":1},"end_location":{"row":2,"column":5}}]"#;
        let found = parse_ruff_project(ruff, root).unwrap();
        assert_eq!(
            found[0].path,
            root.join("src/m.py"),
            "un chemin relatif est rattaché au projet"
        );
        // Un faux ESLint qui répond avec deux fichiers, et annonce sa version sur sa première ligne non vide.
        fake(
            root,
            "node_modules/.bin",
            "eslint",
            r#"if [ "$1" = "--version" ]; then printf '\nv9.9.9\nautre\n'; exit 0; fi
printf '[{"filePath":"/p/a.js","messages":[{"ruleId":"x","severity":2,"message":"m","line":1,"column":1}]}]'; exit 1"#,
        );
        let issues = lint_project(Tool::Eslint, root).unwrap();
        assert_eq!(
            issues.len(),
            1,
            "le code 1 d'ESLint signale des problèmes, pas un échec"
        );
        assert_eq!(version(Tool::Eslint, root).as_deref(), Some("v9.9.9"));
        assert_eq!(project_linters(root), vec![Tool::Eslint]);
        // Le projet n'a pas Ruff : il n'a une version que si le poste en a un.
        assert_eq!(
            version(Tool::Ruff, root).is_some(),
            crate::lsp::find_program("ruff").is_some()
        );
    }

    #[test]
    fn project_commands_exist_only_for_installed_tools_and_detection_says_what_is_missing() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::write(root.join(".prettierrc"), "{}").unwrap();
        fs::write(root.join("eslint.config.js"), "export default [];").unwrap();
        fake(root, "node_modules/.bin", "prettier", "cat");
        let detected = detect(root);
        assert!(
            detected
                .iter()
                .any(|d| d.tool == Tool::Prettier && d.installed)
        );
        assert!(detected.iter().any(|d| d.tool == Tool::Eslint
            && d.installed == on_path("eslint")
            && d.config == "eslint.config.js"));
        let tasks = project_tasks(root);
        assert!(
            tasks
                .iter()
                .any(|t| t.label.contains("formater le projet") && t.args == ["--write", "."])
        );
        assert_eq!(
            tasks.iter().any(|t| t.label.contains("eslint")),
            on_path("eslint"),
            "les commandes ESLint suivent sa présence : {tasks:?}"
        );
    }
}

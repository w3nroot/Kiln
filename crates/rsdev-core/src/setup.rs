//! Les outils de qualité et de sécurité qu'un projet pourrait ajouter : ce qu'il n'a pas encore, avec les fichiers à
//! créer et la commande qui installe l'outil. Rien n'est écrit sans que la personne l'ait demandé, et un fichier qui
//! existe déjà n'est jamais écrasé.

use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
};

use serde_json::{Value, json};

use crate::{quality, task::Task};

const DISMISSED: &str = ".kiln/setup-dismissed.json";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Quality,
    Security,
}

impl Kind {
    pub fn label(self) -> &'static str {
        match self {
            Kind::Quality => "Qualité",
            Kind::Security => "Sécurité",
        }
    }
}

/// Un fichier à créer, ou des lignes à ajouter à un fichier qui existe peut-être.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct File {
    pub path: PathBuf,
    pub content: String,
    /// Ajoute seulement les lignes absentes, au lieu de créer le fichier.
    pub append: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Proposal {
    pub id: &'static str,
    pub kind: Kind,
    pub title: String,
    pub detail: String,
    pub files: Vec<File>,
    /// La commande d'installation, lancée après la création des fichiers.
    pub install: Option<Task>,
    /// Quand l'installation ne peut pas être automatique : ce que la personne doit faire.
    pub hint: Option<String>,
}

impl Proposal {
    /// Une proposition qui remplace d'autres (Biome tient lieu de Prettier et d'ESLint) : « tout ajouter » l'écarte.
    pub fn is_alternative(&self) -> bool {
        self.id == "biome"
    }
}

/// Le gestionnaire de paquets JavaScript du projet, d'après son fichier de verrou.
fn node_manager(root: &Path) -> (&'static str, &'static [&'static str]) {
    if root.join("pnpm-lock.yaml").is_file() {
        ("pnpm", &["add", "--save-dev"])
    } else if root.join("yarn.lock").is_file() {
        ("yarn", &["add", "--dev"])
    } else if root.join("bun.lock").is_file() || root.join("bun.lockb").is_file() {
        ("bun", &["add", "--dev"])
    } else {
        ("npm", &["install", "--save-dev"])
    }
}

fn install_node(root: &Path, packages: &[&str]) -> Task {
    let (program, base) = node_manager(root);
    let mut args: Vec<String> = base.iter().map(|a| (*a).to_owned()).collect();
    args.extend(packages.iter().map(|p| (*p).to_owned()));
    Task {
        dir: None,
        label: format!("{program} {}", args.join(" ")),
        program: program.to_owned(),
        args,
    }
}

fn file(path: &str, content: &str) -> File {
    File {
        path: PathBuf::from(path),
        content: content.to_owned(),
        append: false,
    }
}

fn appended(path: &str, content: &str) -> File {
    File {
        append: true,
        ..file(path, content)
    }
}

fn is_node(root: &Path) -> bool {
    root.join("package.json").is_file()
}

fn is_typescript(root: &Path) -> bool {
    root.join("tsconfig.json").is_file()
}

fn is_python(root: &Path) -> bool {
    ["pyproject.toml", "requirements.txt", "setup.py", "Pipfile"]
        .iter()
        .any(|f| root.join(f).is_file())
}

fn has_any(root: &Path, names: &[&str]) -> bool {
    names.iter().any(|n| root.join(n).exists())
}

fn quality_configured(root: &Path, tool: quality::Tool) -> bool {
    quality::config_for(tool, root, &root.join("x")).is_some()
}

const NODE_IGNORED: &str =
    "node_modules\ndist\nbuild\ncoverage\n.next\n.angular\npackage-lock.json\n";

fn quality_proposals(root: &Path, out: &mut Vec<Proposal>) {
    let none_js = !quality_configured(root, quality::Tool::Prettier)
        && !quality_configured(root, quality::Tool::Biome)
        && !quality_configured(root, quality::Tool::Eslint);
    if is_node(root) {
        if !quality_configured(root, quality::Tool::Prettier)
            && !quality_configured(root, quality::Tool::Biome)
        {
            out.push(Proposal {
                id: "prettier",
                kind: Kind::Quality,
                title: "Prettier — formatage du code".to_owned(),
                detail: "Un seul style pour tout le projet : Kiln le reformate à chaque enregistrement (⌘S).".to_owned(),
                files: vec![
                    file(
                        ".prettierrc",
                        "{\n  \"semi\": true,\n  \"singleQuote\": true,\n  \"printWidth\": 100,\n  \"trailingComma\": \"all\"\n}\n",
                    ),
                    file(".prettierignore", NODE_IGNORED),
                ],
                install: Some(install_node(root, &["--save-exact", "prettier"])),
                hint: None,
            });
        }
        if !quality_configured(root, quality::Tool::Eslint)
            && !quality_configured(root, quality::Tool::Biome)
        {
            let typescript = is_typescript(root);
            let (packages, config): (&[&str], &str) = if typescript {
                (
                    &["eslint", "@eslint/js", "typescript-eslint"],
                    "import js from '@eslint/js';\nimport tseslint from 'typescript-eslint';\n\nexport default tseslint.config(\n  { ignores: ['dist/**', 'build/**', 'coverage/**', '.angular/**'] },\n  js.configs.recommended,\n  ...tseslint.configs.recommended,\n);\n",
                )
            } else {
                (
                    &["eslint", "@eslint/js"],
                    "import js from '@eslint/js';\n\nexport default [\n  { ignores: ['dist/**', 'build/**', 'coverage/**'] },\n  js.configs.recommended,\n];\n",
                )
            };
            out.push(Proposal {
                id: "eslint",
                kind: Kind::Quality,
                title: if typescript {
                    "ESLint avec typescript-eslint — analyse du code".to_owned()
                } else {
                    "ESLint — analyse du code".to_owned()
                },
                detail: "Les erreurs et les mauvaises pratiques sont soulignées dans l'éditeur ; « Corriger à l'enregistrement » applique les corrections sûres.".to_owned(),
                files: vec![file("eslint.config.mjs", config)],
                install: Some(install_node(root, packages)),
                hint: None,
            });
        }
        if none_js {
            out.push(Proposal {
                id: "biome",
                kind: Kind::Quality,
                title: "Biome — formateur et linter en un seul outil".to_owned(),
                detail: "L'alternative rapide à Prettier + ESLint (écrite en Rust). À choisir à la place des deux autres.".to_owned(),
                files: vec![file(
                    "biome.json",
                    "{\n  \"formatter\": { \"indentStyle\": \"space\", \"indentWidth\": 2, \"lineWidth\": 100 },\n  \"linter\": { \"enabled\": true, \"rules\": { \"recommended\": true } },\n  \"files\": { \"ignoreUnknown\": true }\n}\n",
                )],
                install: Some(install_node(root, &["--save-exact", "@biomejs/biome"])),
                hint: None,
            });
        }
    }
    if is_python(root)
        && !quality_configured(root, quality::Tool::Ruff)
        && !quality_configured(root, quality::Tool::Black)
    {
        let venv = ["venv/bin/python", ".venv/bin/python"]
            .iter()
            .map(|p| root.join(p))
            .find(|p| p.is_file());
        let (install, hint) = match venv {
            Some(python) => (
                Some(Task {
        dir: None,
                    label: "python -m pip install ruff".to_owned(),
                    program: python.to_string_lossy().into_owned(),
                    args: ["-m", "pip", "install", "ruff"].map(String::from).to_vec(),
                }),
                None,
            ),
            None => (
                None,
                Some("Pas d'environnement virtuel dans le projet : `python3 -m venv .venv`, puis `.venv/bin/pip install ruff` (ou `pipx install ruff`).".to_owned()),
            ),
        };
        out.push(Proposal {
            id: "ruff",
            kind: Kind::Quality,
            title: "Ruff — formatage et analyse Python".to_owned(),
            detail: "Un seul outil rapide pour formater (comme Black) et analyser (comme Flake8, isort…).".to_owned(),
            files: vec![file(
                "ruff.toml",
                "line-length = 100\n\n[lint]\nselect = [\"E\", \"F\", \"I\", \"B\", \"UP\"]\n",
            )],
            install,
            hint,
        });
    }
    if !root.join(".editorconfig").is_file()
        && (is_node(root)
            || is_python(root)
            || root.join("Cargo.toml").is_file()
            || root.join("go.mod").is_file())
    {
        out.push(Proposal {
            id: "editorconfig",
            kind: Kind::Quality,
            title: ".editorconfig — indentation et fins de ligne communes".to_owned(),
            detail: "Respecté par la plupart des éditeurs : la même indentation pour toute l'équipe.".to_owned(),
            files: vec![file(
                ".editorconfig",
                "root = true\n\n[*]\ncharset = utf-8\nend_of_line = lf\ninsert_final_newline = true\ntrim_trailing_whitespace = true\nindent_style = space\nindent_size = 2\n\n[*.{py,rs}]\nindent_size = 4\n\n[Makefile]\nindent_style = tab\n\n[*.go]\nindent_style = tab\n",
            )],
            install: None,
            hint: None,
        });
    }
}

/// Les écosystèmes que Dependabot sait suivre, d'après les fichiers du projet.
fn dependabot_ecosystems(root: &Path) -> Vec<(&'static str, &'static str)> {
    let mut found = Vec::new();
    let mut add = |names: &[&str], ecosystem: &'static str| {
        if has_any(root, names) {
            found.push((ecosystem, "/"));
        }
    };
    add(&["package.json"], "npm");
    add(&["Cargo.toml"], "cargo");
    add(&["go.mod"], "gomod");
    add(&["pyproject.toml", "requirements.txt", "Pipfile"], "pip");
    add(&["pom.xml"], "maven");
    add(&["build.gradle", "build.gradle.kts"], "gradle");
    add(&["Dockerfile"], "docker");
    if root.join(".github/workflows").is_dir() {
        found.push(("github-actions", "/"));
    }
    found
}

fn codeql_languages(root: &Path) -> Vec<&'static str> {
    let mut found = Vec::new();
    if is_node(root) {
        found.push("javascript-typescript");
    }
    if is_python(root) {
        found.push("python");
    }
    if has_any(root, &["go.mod"]) {
        found.push("go");
    }
    if has_any(root, &["pom.xml", "build.gradle", "build.gradle.kts"]) {
        found.push("java-kotlin");
    }
    found
}

fn security_proposals(root: &Path, out: &mut Vec<Proposal>) {
    let versioned = root.join(".git").exists() || root.join(".github").exists();
    let ecosystems = dependabot_ecosystems(root);
    if versioned
        && !ecosystems.is_empty()
        && !has_any(root, &[".github/dependabot.yml", ".github/dependabot.yaml"])
    {
        let mut text = String::from("version: 2\nupdates:\n");
        for (ecosystem, directory) in &ecosystems {
            text.push_str(&format!(
                "  - package-ecosystem: \"{ecosystem}\"\n    directory: \"{directory}\"\n    schedule:\n      interval: \"weekly\"\n    open-pull-requests-limit: 5\n"
            ));
        }
        out.push(Proposal {
            id: "dependabot",
            kind: Kind::Security,
            title: "Dependabot — mises à jour de dépendances automatiques".to_owned(),
            detail: format!(
                "GitHub ouvre chaque semaine une demande de fusion pour les dépendances périmées ou vulnérables ({}).",
                ecosystems.iter().map(|(e, _)| *e).collect::<Vec<_>>().join(", ")
            ),
            files: vec![file(".github/dependabot.yml", &text)],
            install: None,
            hint: None,
        });
    }
    let languages = codeql_languages(root);
    if versioned
        && !languages.is_empty()
        && !has_any(
            root,
            &[
                ".github/workflows/codeql.yml",
                ".github/workflows/codeql-analysis.yml",
            ],
        )
    {
        let matrix = languages.join(", ");
        let text = format!(
            "name: CodeQL\n\non:\n  push:\n    branches: [main, master]\n  pull_request:\n  schedule:\n    - cron: \"17 3 * * 1\"\n\npermissions:\n  contents: read\n  security-events: write\n\njobs:\n  analyze:\n    runs-on: ubuntu-latest\n    strategy:\n      fail-fast: false\n      matrix:\n        language: [{matrix}]\n    steps:\n      - uses: actions/checkout@v4\n      - uses: github/codeql-action/init@v3\n        with:\n          languages: ${{{{ matrix.language }}}}\n      - uses: github/codeql-action/analyze@v3\n"
        );
        out.push(Proposal {
            id: "codeql",
            kind: Kind::Security,
            title: "CodeQL — analyse de sécurité du code sur GitHub".to_owned(),
            detail: format!("Une analyse à chaque envoi et chaque semaine ({matrix}) ; les alertes arrivent dans l'onglet Sécurité du dépôt."),
            files: vec![file(".github/workflows/codeql.yml", &text)],
            install: None,
            hint: None,
        });
    }
    let secrets = ".env\n.env.*\n!.env.example\n*.pem\n*.key\n*.p12\n";
    let gitignore = fs::read_to_string(root.join(".gitignore")).unwrap_or_default();
    let ignored: BTreeSet<&str> = gitignore.lines().map(str::trim).collect();
    if root.join(".git").exists() && !secrets.lines().all(|l| ignored.contains(l)) {
        out.push(Proposal {
            id: "gitignore-secrets",
            kind: Kind::Security,
            title: ".gitignore — ne jamais versionner les secrets".to_owned(),
            detail: "Ajoute `.env`, `*.pem`, `*.key`… : un mot de passe committé reste dans l'historique même une fois supprimé.".to_owned(),
            files: vec![appended(".gitignore", secrets)],
            install: None,
            hint: None,
        });
    }
    if !has_any(
        root,
        &["SECURITY.md", ".github/SECURITY.md", "docs/SECURITY.md"],
    ) && root.join(".git").exists()
    {
        out.push(Proposal {
            id: "security-policy",
            kind: Kind::Security,
            title: "SECURITY.md — où signaler une faille".to_owned(),
            detail: "GitHub l'affiche dans l'onglet Sécurité : sans lui, les failles se signalent en public.".to_owned(),
            files: vec![file(
                "SECURITY.md",
                "# Politique de sécurité\n\n## Signaler une vulnérabilité\n\nN'ouvrez pas de ticket public. Écrivez à l'adresse de contact du projet (ou utilisez « Report a vulnerability » dans l'onglet Sécurité du dépôt) en décrivant le problème et comment le reproduire.\n\nVous recevrez une réponse sous 7 jours.\n\n## Versions prises en charge\n\nSeule la dernière version publiée reçoit des correctifs de sécurité.\n",
            )],
            install: None,
            hint: None,
        });
    }
}

/// Ce que le projet pourrait ajouter, sans ce qu'il a déjà ni ce que la personne a écarté.
pub fn proposals(root: &Path) -> Vec<Proposal> {
    let mut all = Vec::new();
    quality_proposals(root, &mut all);
    security_proposals(root, &mut all);
    let dismissed = Dismissed::load(root);
    all.retain(|p| !dismissed.0.contains(p.id));
    all
}

/// Écrit les fichiers de la proposition. Renvoie ceux qui ont changé ; un fichier déjà présent est laissé tel quel.
pub fn apply(root: &Path, proposal: &Proposal) -> Result<Vec<PathBuf>, String> {
    let mut written = Vec::new();
    for item in &proposal.files {
        let target = root.join(&item.path);
        if let Some(dir) = target.parent() {
            fs::create_dir_all(dir).map_err(|e| format!("{} : {e}", dir.display()))?;
        }
        if item.append {
            let current = fs::read_to_string(&target).unwrap_or_default();
            let known: BTreeSet<&str> = current.lines().map(str::trim).collect();
            let missing: Vec<&str> = item
                .content
                .lines()
                .filter(|l| !known.contains(l.trim()))
                .collect();
            if missing.is_empty() {
                continue;
            }
            let mut text = current.clone();
            if !text.is_empty() && !text.ends_with('\n') {
                text.push('\n');
            }
            if !text.is_empty() {
                text.push('\n');
            }
            text.push_str("# Secrets (ajouté par Kiln)\n");
            for line in missing {
                text.push_str(line);
                text.push('\n');
            }
            fs::write(&target, text).map_err(|e| format!("{} : {e}", item.path.display()))?;
            written.push(item.path.clone());
        } else if !target.exists() {
            fs::write(&target, &item.content)
                .map_err(|e| format!("{} : {e}", item.path.display()))?;
            written.push(item.path.clone());
        }
    }
    Ok(written)
}

/// Les propositions que la personne a refusées : `.kiln/setup-dismissed.json`, à versionner avec le code.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Dismissed(BTreeSet<String>);

impl Dismissed {
    pub fn load(root: &Path) -> Self {
        let ids = fs::read_to_string(root.join(DISMISSED))
            .ok()
            .and_then(|t| serde_json::from_str::<Value>(&t).ok())
            .and_then(|j| {
                j.get("dismissed").and_then(Value::as_array).map(|l| {
                    l.iter()
                        .filter_map(|v| v.as_str().map(str::to_owned))
                        .collect()
                })
            })
            .unwrap_or_default();
        Self(ids)
    }

    pub fn add(root: &Path, id: &str) -> Result<(), String> {
        let mut list = Self::load(root);
        list.0.insert(id.to_owned());
        let file = root.join(DISMISSED);
        if let Some(dir) = file.parent() {
            fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        }
        let text = serde_json::to_string_pretty(&json!({ "dismissed": list.0 }))
            .map_err(|e| e.to_string())?;
        fs::write(file, text + "\n").map_err(|e| e.to_string())
    }

    /// Remet toutes les propositions écartées.
    pub fn clear(root: &Path) -> Result<(), String> {
        match fs::remove_file(root.join(DISMISSED)) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.to_string()),
            _ => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    fn ids(root: &Path) -> Vec<&'static str> {
        proposals(root).iter().map(|p| p.id).collect()
    }

    #[test]
    fn a_bare_node_project_is_offered_the_whole_toolbox_and_typescript_adds_its_plugin() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::write(root.join("package.json"), "{}").unwrap();
        fs::create_dir(root.join(".git")).unwrap();
        assert_eq!(
            ids(root),
            [
                "prettier",
                "eslint",
                "biome",
                "editorconfig",
                "dependabot",
                "codeql",
                "gitignore-secrets",
                "security-policy"
            ]
        );
        let eslint = proposals(root)
            .into_iter()
            .find(|p| p.id == "eslint")
            .unwrap();
        assert_eq!(
            eslint.install.unwrap().args,
            ["install", "--save-dev", "eslint", "@eslint/js"]
        );
        fs::write(root.join("tsconfig.json"), "{}").unwrap();
        let eslint = proposals(root)
            .into_iter()
            .find(|p| p.id == "eslint")
            .unwrap();
        assert!(
            eslint
                .install
                .unwrap()
                .args
                .contains(&"typescript-eslint".to_owned())
        );
        assert!(
            eslint.files[0]
                .content
                .contains("tseslint.configs.recommended")
        );
        // pnpm : le gestionnaire du projet est respecté.
        fs::write(root.join("pnpm-lock.yaml"), "").unwrap();
        let prettier = proposals(root)
            .into_iter()
            .find(|p| p.id == "prettier")
            .unwrap();
        assert_eq!(prettier.install.unwrap().program, "pnpm");
    }

    #[test]
    fn tools_the_project_already_configures_are_not_offered_again() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::write(root.join("package.json"), "{}").unwrap();
        fs::write(root.join(".prettierrc"), "{}").unwrap();
        fs::write(root.join("eslint.config.js"), "export default [];").unwrap();
        fs::write(root.join(".editorconfig"), "root = true").unwrap();
        // Prettier et ESLint sont là : Biome, qui les remplace, n'a plus de raison d'être proposé.
        assert!(ids(root).is_empty(), "{:?}", ids(root));
        // Biome seul suffit à écarter Prettier et ESLint.
        fs::remove_file(root.join(".prettierrc")).unwrap();
        fs::remove_file(root.join("eslint.config.js")).unwrap();
        fs::write(root.join("biome.json"), "{}").unwrap();
        assert!(ids(root).is_empty(), "{:?}", ids(root));
    }

    #[test]
    fn python_gets_ruff_installed_in_the_virtualenv_or_explained_without_one() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::write(root.join("requirements.txt"), "flask\n").unwrap();
        let ruff = proposals(root)
            .into_iter()
            .find(|p| p.id == "ruff")
            .unwrap();
        assert!(ruff.install.is_none() && ruff.hint.unwrap().contains("venv"));
        fs::create_dir_all(root.join(".venv/bin")).unwrap();
        fs::write(root.join(".venv/bin/python"), "").unwrap();
        let ruff = proposals(root)
            .into_iter()
            .find(|p| p.id == "ruff")
            .unwrap();
        assert_eq!(ruff.install.unwrap().args, ["-m", "pip", "install", "ruff"]);
        fs::write(root.join("pyproject.toml"), "[tool.black]\n").unwrap();
        assert!(
            !ids(root).contains(&"ruff"),
            "Black est configuré : pas de second formateur"
        );
    }

    #[test]
    fn security_files_follow_the_projects_ecosystems_and_never_overwrite() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::create_dir(root.join(".git")).unwrap();
        fs::create_dir_all(root.join(".github/workflows")).unwrap();
        fs::write(root.join("Cargo.toml"), "").unwrap();
        fs::write(root.join("go.mod"), "").unwrap();
        fs::write(root.join("Dockerfile"), "FROM scratch").unwrap();
        let dependabot = proposals(root)
            .into_iter()
            .find(|p| p.id == "dependabot")
            .unwrap();
        let text = &dependabot.files[0].content;
        for ecosystem in ["cargo", "gomod", "docker", "github-actions"] {
            assert!(
                text.contains(&format!("package-ecosystem: \"{ecosystem}\"")),
                "{text}"
            );
        }
        assert!(!text.contains("\"npm\""));
        let codeql = proposals(root)
            .into_iter()
            .find(|p| p.id == "codeql")
            .unwrap();
        assert!(
            codeql.files[0].content.contains("language: [go]"),
            "{}",
            codeql.files[0].content
        );
        assert!(codeql.files[0].content.contains("${{ matrix.language }}"));
        // Un fichier existant n'est jamais écrasé.
        fs::write(root.join("SECURITY.md"), "à moi").unwrap();
        let policy = proposals(root);
        assert!(!policy.iter().any(|p| p.id == "security-policy"));
        fs::create_dir_all(root.join(".github")).unwrap();
        fs::write(root.join(".github/dependabot.yml"), "garde-moi").unwrap();
        let proposal = Proposal {
            files: vec![file(".github/dependabot.yml", "écrase-moi")],
            ..dependabot
        };
        assert!(apply(root, &proposal).unwrap().is_empty());
        assert_eq!(
            fs::read_to_string(root.join(".github/dependabot.yml")).unwrap(),
            "garde-moi"
        );
    }

    #[test]
    fn the_gitignore_gets_only_the_missing_secret_lines_and_applying_twice_changes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::create_dir(root.join(".git")).unwrap();
        fs::write(root.join(".gitignore"), "target\n.env").unwrap();
        let proposal = proposals(root)
            .into_iter()
            .find(|p| p.id == "gitignore-secrets")
            .unwrap();
        assert_eq!(
            apply(root, &proposal).unwrap(),
            [PathBuf::from(".gitignore")]
        );
        let text = fs::read_to_string(root.join(".gitignore")).unwrap();
        assert!(text.starts_with("target\n.env\n\n# Secrets"), "{text}");
        assert_eq!(
            text.matches(".env\n").count(),
            1,
            "`.env` n'est pas répété : {text}"
        );
        assert!(text.contains("*.pem\n") && text.contains("!.env.example\n"));
        assert!(apply(root, &proposal).unwrap().is_empty());
        assert!(
            !ids(root).contains(&"gitignore-secrets"),
            "tout est déjà ignoré"
        );
    }

    #[test]
    fn dismissed_proposals_stay_away_until_the_list_is_cleared() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::write(root.join("package.json"), "{}").unwrap();
        assert!(ids(root).contains(&"prettier"));
        Dismissed::add(root, "prettier").unwrap();
        assert!(!ids(root).contains(&"prettier"));
        assert!(ids(root).contains(&"eslint"));
        Dismissed::clear(root).unwrap();
        assert!(ids(root).contains(&"prettier"));
    }
}

//! Recherche de fichiers et dans les fichiers, en respectant les `.gitignore`.

use std::{
    fs,
    path::{Path, PathBuf},
};

use ignore::WalkBuilder;

const MAX_FILES: usize = 50_000;
const MAX_SEARCHED_BYTES: u64 = 2 * 1024 * 1024;

/// Les fichiers du projet, chemins relatifs à `root`.
pub fn files(root: &Path) -> Vec<String> {
    let build_output = root.join("Cargo.toml").is_file() || root.join("pom.xml").is_file();
    let walk = WalkBuilder::new(root)
        .hidden(false)
        .require_git(false)
        .filter_entry(move |e| !is_noise(e.file_name().to_str().unwrap_or(""), build_output))
        .build();
    let mut files: Vec<String> = walk
        .filter_map(Result::ok)
        .filter(|e| e.file_type().is_some_and(|t| t.is_file()))
        .filter_map(|e| {
            e.path()
                .strip_prefix(root)
                .ok()
                .map(crate::platform::slashed)
        })
        .take(MAX_FILES)
        .collect();
    files.sort();
    files
}

/// Les dossiers que personne ne cherche : le dépôt Git, les dépendances installées et les caches. On les écarte
/// même sans `.gitignore` ; `target` seulement dans un projet Cargo ou Maven, où c'est la sortie de compilation.
fn is_noise(name: &str, build_output: bool) -> bool {
    matches!(
        name,
        ".git"
            | "node_modules"
            | "__pycache__"
            | ".venv"
            | ".gradle"
            | ".mypy_cache"
            | ".pytest_cache"
    ) || (build_output && name == "target")
}

/// Minuscules et sans accents, pour qu'une saisie rapide retrouve « sélection ».
pub fn fold(text: &str) -> String {
    text.chars()
        .flat_map(char::to_lowercase)
        .map(|c| match c {
            'à' | 'â' | 'ä' => 'a',
            'é' | 'è' | 'ê' | 'ë' => 'e',
            'î' | 'ï' => 'i',
            'ô' | 'ö' => 'o',
            'ù' | 'û' | 'ü' => 'u',
            'ç' => 'c',
            _ => c,
        })
        .collect()
}

/// Le score d'un chemin pour une saisie : `None` si ses lettres n'y sont pas toutes, dans l'ordre.
fn score(path: &str, query: &str) -> Option<i64> {
    let lower = path.to_lowercase();
    let name_start = lower.rfind('/').map_or(0, |i| i + 1);
    // Une saisie contenue dans le nom du fichier l'emporte sur des lettres éparpillées.
    if let Some(i) = lower[name_start..].find(query) {
        return Some(10_000 - i as i64 * 10 - path.len() as i64);
    }
    let (mut score, mut from) = (0i64, 0usize);
    for wanted in query.chars() {
        let found = from + lower[from..].find(wanted)?;
        score -= (found - from) as i64;
        if found >= name_start {
            score += 5;
        }
        from = found + wanted.len_utf8();
    }
    Some(score - path.len() as i64 / 4)
}

/// Les `limit` meilleurs chemins pour `query`.
pub fn rank<'a>(files: &'a [String], query: &str, limit: usize) -> Vec<&'a str> {
    let query = query.to_lowercase();
    let mut found: Vec<(i64, &str)> = files
        .iter()
        .filter_map(|f| Some((score(f, &query)?, f.as_str())))
        .collect();
    if !query.is_empty() {
        found.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(b.1)));
    }
    found.into_iter().take(limit).map(|(_, f)| f).collect()
}

/// Une ligne qui contient le texte cherché.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Match {
    pub path: PathBuf,
    /// Numéro de ligne à partir de 0.
    pub line: u32,
    /// Colonne en caractères, à partir de 0.
    pub column: u32,
    pub text: String,
}

/// Cherche `query` sans tenir compte de la casse dans les fichiers texte du projet.
pub fn grep(root: &Path, query: &str, limit: usize) -> Vec<Match> {
    let mut matches = Vec::new();
    let query = query.to_lowercase();
    if query.is_empty() {
        return matches;
    }
    for file in files(root) {
        let path = root.join(&file);
        if fs::metadata(&path).map_or(true, |m| m.len() > MAX_SEARCHED_BYTES) {
            continue;
        }
        let Ok(content) = fs::read_to_string(&path) else {
            continue;
        };
        for (line, text) in content.lines().enumerate() {
            let lower = text.to_lowercase();
            let Some(at) = lower.find(&query) else {
                continue;
            };
            matches.push(Match {
                path: path.clone(),
                line: line as u32,
                column: lower[..at].chars().count() as u32,
                text: text.trim().chars().take(200).collect(),
            });
            if matches.len() >= limit {
                return matches;
            }
        }
    }
    matches
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dependency_and_cache_folders_are_left_out_even_without_a_gitignore() {
        let dir = tempfile::tempdir().unwrap();
        for path in [
            "src/app.js",
            "node_modules/eslint/index.js",
            "__pycache__/x.pyc",
            "target/debug/out",
        ] {
            let file = dir.path().join(path);
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(file, "x").unwrap();
        }
        // Sans Cargo.toml, `target` est un dossier comme un autre.
        assert_eq!(files(dir.path()), ["src/app.js", "target/debug/out"]);
        fs::write(dir.path().join("Cargo.toml"), "").unwrap();
        assert_eq!(files(dir.path()), ["Cargo.toml", "src/app.js"]);
    }

    #[test]
    fn accents_and_case_are_ignored() {
        assert_eq!(
            fold("Historique de la SÉLECTION"),
            "historique de la selection"
        );
    }

    #[test]
    fn ignored_files_are_not_listed() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join(".gitignore"), "target\n").unwrap();
        fs::create_dir(dir.path().join("target")).unwrap();
        fs::write(dir.path().join("target/x"), "secret").unwrap();
        fs::write(dir.path().join("main.rs"), "fn main() {}\n  let Été = 1;\n").unwrap();
        assert_eq!(files(dir.path()), [".gitignore", "main.rs"]);
        let found = grep(dir.path(), "été", 10);
        assert_eq!((found[0].line, found[0].column), (1, 6));
        assert!(grep(dir.path(), "secret", 10).is_empty());
    }

    #[test]
    fn nested_projects_do_not_repeat_matches() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join("dedans")).unwrap();
        fs::write(dir.path().join("dedans/a"), "ici").unwrap();
        let roots = [dir.path().to_path_buf(), dir.path().join("dedans")];
        assert_eq!(grep_all(&roots, "ici", 10).len(), 1);
    }

    #[test]
    fn file_name_matches_rank_first() {
        let files = ["src/workspace/mod.rs", "src/w/o/r/k.rs", "docs/work.md"].map(String::from);
        assert_eq!(
            rank(&files, "work", 3),
            ["docs/work.md", "src/w/o/r/k.rs", "src/workspace/mod.rs"]
        );
        assert!(rank(&files, "zzz", 3).is_empty());
    }
}

/// [`grep`] dans plusieurs projets, chaque fichier n'étant montré qu'une fois.
pub fn grep_all(roots: &[PathBuf], query: &str, limit: usize) -> Vec<Match> {
    let mut found: Vec<Match> = Vec::new();
    for (ix, root) in roots.iter().enumerate() {
        // Un projet ouvert dans un autre ne répète pas ses lignes.
        let seen = &roots[..ix];
        found.extend(
            grep(root, query, limit)
                .into_iter()
                .filter(|m| !seen.iter().any(|r| m.path.starts_with(r))),
        );
        found.truncate(limit);
    }
    found
}

/// Les lignes marquées `TODO` ou `FIXME`, en majuscules pour écarter les simples mots.
pub fn todos(root: &Path, limit: usize) -> Vec<Match> {
    let mut found: Vec<Match> = ["TODO", "FIXME"]
        .iter()
        .flat_map(|mark| {
            grep(root, mark, limit * 4)
                .into_iter()
                .filter(move |m| m.text.contains(mark))
        })
        .collect();
    found.sort_by(|a, b| (&a.path, a.line).cmp(&(&b.path, b.line)));
    found.dedup_by(|a, b| a.path == b.path && a.line == b.line);
    found.truncate(limit);
    found
}

#[cfg(test)]
mod todo_tests {
    #[test]
    fn todos_ignore_plain_words() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("a.rs"),
            "// TODO: finir\nlet todos = 1;\n// FIXME TODO\n",
        )
        .unwrap();
        let lines: Vec<u32> = super::todos(dir.path(), 10)
            .iter()
            .map(|m| m.line)
            .collect();
        assert_eq!(lines, [0, 2]);
    }
}

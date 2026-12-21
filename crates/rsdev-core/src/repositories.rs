//! Les dépôts Git des projets ouverts : un multirepo se suit d'un seul endroit.

use std::{
    path::{Path, PathBuf},
    process::Stdio,
};

use crate::git::{self, Remote};

/// Profondeur de recherche des dépôts sous un projet (`dossier/groupe/dépôt`).
const DEPTH: usize = 2;
const MAX: usize = 100;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Repository {
    pub path: PathBuf,
    pub branch: String,
    pub changes: usize,
    pub upstream: bool,
    pub ahead: u32,
    pub behind: u32,
}

fn visit(dir: &Path, depth: usize, found: &mut Vec<PathBuf>) {
    if found.len() >= MAX {
        return;
    }
    if dir.join(".git").exists() {
        found.push(dir.to_path_buf());
    }
    if depth == 0 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut children: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        // Un lien symbolique n'est pas suivi : il ferait compter deux fois le même dépôt.
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .filter(|e| {
            let name = e.file_name();
            let name = name.to_string_lossy();
            !name.starts_with('.') && name != "node_modules" && name != "target"
        })
        .map(|e| e.path())
        .collect();
    children.sort();
    for child in children {
        visit(&child, depth - 1, found);
    }
}

/// Les dépôts à la racine ou sous les dossiers donnés, sans doublon, dans leur ordre.
pub fn discover(roots: &[PathBuf]) -> Vec<PathBuf> {
    let mut found = Vec::new();
    for root in roots {
        visit(root, DEPTH, &mut found);
    }
    let mut seen = std::collections::HashSet::new();
    found.retain(|path| seen.insert(path.clone()));
    found
}

pub fn summary(path: &Path) -> Option<Repository> {
    let status = git::status(path)?;
    // `changes` contient aussi les dossiers parents : ne compter que les fichiers.
    let changes = git::changed_files(path)?.1.len();
    Some(Repository {
        path: path.to_path_buf(),
        branch: status.branch,
        changes,
        upstream: status.upstream,
        ahead: status.ahead,
        behind: status.behind,
    })
}

/// Fait l'échange et rend une ligne qui le résume.
pub fn sync(path: &Path, kind: Remote) -> Result<String, String> {
    let upstream = git::status(path).is_some_and(|s| s.upstream);
    let task = git::remote(kind, upstream);
    let output = crate::platform::command(&task.program)
        .args(&task.args)
        .current_dir(path)
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(Stdio::null())
        .output()
        .map_err(|e| e.to_string())?;
    let text = [output.stdout, output.stderr].concat();
    let text = String::from_utf8_lossy(&text);
    let last = text.lines().rev().find(|l| !l.trim().is_empty());
    let line = last.unwrap_or("à jour").trim().to_owned();
    match output.status.success() {
        true => Ok(line),
        false => Err(line),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::process::Command;

    #[test]
    fn nested_repositories_are_found_once() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        for repo in ["api", "groupe/web", "node_modules/paquet", "a/b/c"] {
            fs::create_dir_all(root.join(repo).join(".git")).unwrap();
        }
        let found = discover(&[root.to_path_buf(), root.join("api")]);
        assert_eq!(found, [root.join("api"), root.join("groupe/web")]);
    }

    #[test]
    fn a_repository_without_remote_reports_why_it_cannot_pull() {
        let dir = tempfile::tempdir().unwrap();
        let init = Command::new("git")
            .args(["init", "-q", "-b", "main"])
            .current_dir(dir.path())
            .status()
            .unwrap();
        assert!(init.success());
        fs::write(dir.path().join("a"), "").unwrap();
        let repository = summary(dir.path()).unwrap();
        assert_eq!(
            (repository.branch.as_str(), repository.changes),
            ("main", 1)
        );
        assert!(sync(dir.path(), Remote::Pull).is_err());
    }
}

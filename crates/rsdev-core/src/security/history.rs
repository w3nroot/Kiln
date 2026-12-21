//! Les secrets restés dans l'historique Git : une clé commitée puis supprimée reste lisible dans les anciens commits,
//! et dans tous les clones. Kiln relit les lignes ajoutées de chaque commit avec les règles de secrets de l'audit du code.
//!
//! Tout se passe en local, avec la commande `git` du poste ; rien n'est envoyé.

use std::{collections::BTreeSet, path::Path};

use super::{Category, Finding, SKIPPED, code};

/// Un secret trouvé dans un ancien commit.
#[derive(Debug, Clone, PartialEq)]
pub struct Leak {
    /// Le constat, avec la ligne du fichier dans ce commit. L'extrait est masqué.
    pub finding: Finding,
    /// Le commit qui l'a ajouté (hash court).
    pub commit: String,
    pub subject: String,
    pub date: String,
}

const HEADER: char = '\u{1}';
const SEPARATOR: char = '\u{2}';

/// Les fichiers qu'on ne lit pas : verrous, bundles, cartes de source, dossiers générés.
fn skipped(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    name.ends_with(".lock")
        || name.ends_with("-lock.json")
        || name.ends_with(".min.js")
        || name.ends_with(".map")
        || name == "go.sum"
        || name == "pnpm-lock.yaml"
        || path.split('/').any(|part| SKIPPED.contains(&part))
}

/// Le numéro de la première ligne ajoutée d'un en-tête `@@ -3,2 +10,4 @@`.
fn hunk_start(header: &str) -> Option<usize> {
    let after = header.split(" +").nth(1)?;
    after.split([',', ' ']).next()?.parse().ok()
}

/// Lit la sortie de `git log -p --unified=0` : un en-tête par commit, puis les fichiers et leurs lignes ajoutées.
pub fn parse(log: &str, max: usize) -> Vec<Leak> {
    let mut leaks = Vec::new();
    let mut seen: BTreeSet<(String, String, String)> = BTreeSet::new();
    let (mut commit, mut subject, mut date) = (String::new(), String::new(), String::new());
    let mut file: Option<String> = None;
    let mut line_no = 0usize;
    for line in log.lines() {
        if let Some(header) = line.strip_prefix(HEADER) {
            let mut parts = header.split(SEPARATOR);
            commit = parts.next().unwrap_or_default().chars().take(8).collect();
            date = parts.next().unwrap_or_default().to_owned();
            subject = parts.next().unwrap_or_default().to_owned();
            file = None;
        } else if let Some(path) = line.strip_prefix("+++ ") {
            file = path
                .strip_prefix("b/")
                .filter(|p| !skipped(p))
                .map(str::to_owned);
        } else if line.starts_with("@@") {
            line_no = hunk_start(line).unwrap_or(1);
        } else if let Some(added) = line.strip_prefix('+')
            && let Some(path) = &file
        {
            for mut finding in code::scan_text(Path::new(path), added)
                .into_iter()
                .filter(|f| f.category == Category::Secret)
            {
                // Le même secret dans le même fichier n'est signalé qu'une fois : le plus récent.
                if seen.insert((
                    finding.rule.to_owned(),
                    path.clone(),
                    finding.snippet.clone(),
                )) {
                    finding.line = line_no;
                    leaks.push(Leak {
                        finding,
                        commit: commit.clone(),
                        subject: subject.clone(),
                        date: date.clone(),
                    });
                }
            }
            line_no += 1;
            if leaks.len() >= max {
                break;
            }
        }
    }
    leaks
}

/// Les secrets des `max_commits` derniers commits de toutes les branches (sans les fusions, qui n'ajoutent rien).
pub fn scan(root: &Path, max_commits: usize) -> Result<Vec<Leak>, String> {
    let output = crate::platform::command("git")
        .current_dir(root)
        .args([
            "log",
            "--all",
            "-p",
            "--no-color",
            "--no-ext-diff",
            "--unified=0",
            "--no-merges",
            "-n",
            &max_commits.to_string(),
            &format!("--format={HEADER}%H{SEPARATOR}%as{SEPARATOR}%s"),
        ])
        .output()
        .map_err(|e| format!("git est introuvable : {e}"))?;
    if !output.status.success() {
        let error = String::from_utf8_lossy(&output.stderr);
        return Err(match error.contains("not a git repository") {
            true => "Ce dossier n'est pas un dépôt Git".to_owned(),
            false => format!("git log a échoué : {}", error.trim()),
        });
    }
    Ok(parse(&String::from_utf8_lossy(&output.stdout), 500))
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::process::Command;

    use super::*;

    fn git(dir: &Path, args: &[&str]) {
        let status = Command::new("git")
            .current_dir(dir)
            .args([
                "-c",
                "user.name=essai",
                "-c",
                "user.email=essai@example.com",
            ])
            .args(args)
            .output()
            .unwrap();
        assert!(
            status.status.success(),
            "git {args:?} : {}",
            String::from_utf8_lossy(&status.stderr)
        );
    }

    #[test]
    fn a_secret_committed_then_deleted_is_found_in_the_history_with_its_commit_and_line() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        git(root, &["init", "-q", "-b", "main"]);
        fs::write(
            root.join("config.txt"),
            "debut\nclef = AKIAIOSFODNN7EXAMPLE\nfin\n",
        )
        .unwrap();
        fs::write(
            root.join("package-lock.json"),
            "\"x\": \"AKIAIOSFODNN7EXAMPLE\"\n",
        )
        .unwrap();
        git(root, &["add", "."]);
        git(root, &["commit", "-q", "-m", "ajout de la configuration"]);
        fs::write(root.join("config.txt"), "debut\nfin\n").unwrap();
        git(root, &["commit", "-q", "-am", "on retire la clé"]);
        // L'arbre de travail est propre, mais l'historique garde la clé.
        assert!(
            !fs::read_to_string(root.join("config.txt"))
                .unwrap()
                .contains("AKIA")
        );
        let leaks = scan(root, 100).unwrap();
        assert_eq!(leaks.len(), 1, "{leaks:?}");
        let leak = &leaks[0];
        assert_eq!(leak.finding.rule, "SECRET-AWS-KEY");
        assert_eq!(leak.finding.path, Path::new("config.txt"));
        assert_eq!(leak.finding.line, 2);
        assert_eq!(leak.subject, "ajout de la configuration");
        assert_eq!(leak.commit.len(), 8);
        assert!(
            !leak.finding.snippet.contains("AKIAIOSFODNN7EXAMPLE"),
            "{}",
            leak.finding.snippet
        );
    }

    #[test]
    fn only_secrets_count_not_dangerous_code_and_the_same_secret_is_reported_once() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        git(root, &["init", "-q", "-b", "main"]);
        fs::write(
            root.join("a.js"),
            "eval(x);\nconst k = 'AKIAIOSFODNN7EXAMPLE';\n",
        )
        .unwrap();
        git(root, &["add", "."]);
        git(root, &["commit", "-q", "-m", "un"]);
        fs::write(root.join("a.js"), "const k = 'AKIAIOSFODNN7EXAMPLE';\n").unwrap();
        git(root, &["commit", "-q", "-am", "deux"]);
        fs::write(root.join("b.js"), "// jeton\n").unwrap();
        git(root, &["add", "."]);
        git(root, &["commit", "-q", "-m", "trois"]);
        let leaks = scan(root, 100).unwrap();
        // `eval` est du code dangereux, pas un secret ; la clé n'apparaît qu'une fois, dans son commit le plus récent.
        assert_eq!(leaks.len(), 1, "{leaks:?}");
        assert_eq!(leaks[0].finding.rule, "SECRET-AWS-KEY");
    }

    #[test]
    fn a_folder_without_git_gives_a_clear_error_and_hunk_headers_are_read() {
        let dir = tempfile::tempdir().unwrap();
        let error = scan(dir.path(), 10).unwrap_err();
        assert!(
            error.contains("pas un dépôt Git") || error.contains("git log a échoué"),
            "{error}"
        );
        assert_eq!(hunk_start("@@ -3,2 +10,4 @@ fn x()"), Some(10));
        assert_eq!(hunk_start("@@ -0,0 +1 @@"), Some(1));
        assert_eq!(hunk_start("n'importe quoi"), None);
    }
}

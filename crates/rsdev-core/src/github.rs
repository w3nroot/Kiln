//! Les pull requests et les issues du dépôt GitHub du projet, lues et pilotées par la ligne de commande `gh`.
//!
//! Rien n'est envoyé sans geste de l'utilisateur : lister interroge GitHub avec le jeton de `gh`, et créer, basculer ou
//! fusionner n'ont lieu que sur un clic.

use std::{path::Path, process::Stdio};

use serde_json::Value;

/// Où en sont les vérifications (CI) d'une pull request.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Checks {
    pub passed: usize,
    pub failed: usize,
    pub pending: usize,
}

impl Checks {
    pub fn total(&self) -> usize {
        self.passed + self.failed + self.pending
    }
}

/// L'avis des relecteurs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Review {
    Approved,
    ChangesRequested,
    Required,
    None,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pull {
    pub number: u32,
    pub title: String,
    pub author: String,
    pub branch: String,
    pub draft: bool,
    pub url: String,
    pub review: Review,
    pub checks: Checks,
    pub updated: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Issue {
    pub number: u32,
    pub title: String,
    pub author: String,
    pub labels: Vec<String>,
    pub url: String,
    pub updated: String,
}

/// Comment fusionner une pull request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Merge {
    Commit,
    Squash,
    Rebase,
}

fn text(value: &Value, key: &str) -> String {
    value[key].as_str().unwrap_or_default().to_owned()
}

/// Compte les vérifications d'un `statusCheckRollup`, qui mêle des `CheckRun` et des `StatusContext`.
pub fn count_checks(rollup: &Value) -> Checks {
    let mut checks = Checks::default();
    for item in rollup.as_array().into_iter().flatten() {
        // Un CheckRun a `status` et `conclusion` ; un StatusContext n'a que `state`.
        let verdict = match (item["status"].as_str(), item["conclusion"].as_str()) {
            (Some(status), _) if status != "COMPLETED" => "pending",
            (_, Some(conclusion)) => match conclusion {
                "SUCCESS" | "NEUTRAL" | "SKIPPED" => "passed",
                "" => "pending",
                _ => "failed",
            },
            _ => match item["state"].as_str() {
                Some("SUCCESS") => "passed",
                Some("FAILURE" | "ERROR") => "failed",
                _ => "pending",
            },
        };
        match verdict {
            "passed" => checks.passed += 1,
            "failed" => checks.failed += 1,
            _ => checks.pending += 1,
        }
    }
    checks
}

pub fn parse_pulls(json: &str) -> Vec<Pull> {
    let Ok(Value::Array(items)) = serde_json::from_str::<Value>(json) else {
        return Vec::new();
    };
    items
        .iter()
        .filter_map(|item| {
            Some(Pull {
                number: u32::try_from(item["number"].as_u64()?).ok()?,
                title: text(item, "title"),
                author: item["author"]["login"].as_str().unwrap_or("?").to_owned(),
                branch: text(item, "headRefName"),
                draft: item["isDraft"].as_bool().unwrap_or(false),
                url: text(item, "url"),
                review: match item["reviewDecision"].as_str() {
                    Some("APPROVED") => Review::Approved,
                    Some("CHANGES_REQUESTED") => Review::ChangesRequested,
                    Some("REVIEW_REQUIRED") => Review::Required,
                    _ => Review::None,
                },
                checks: count_checks(&item["statusCheckRollup"]),
                updated: text(item, "updatedAt"),
            })
        })
        .collect()
}

pub fn parse_issues(json: &str) -> Vec<Issue> {
    let Ok(Value::Array(items)) = serde_json::from_str::<Value>(json) else {
        return Vec::new();
    };
    items
        .iter()
        .filter_map(|item| {
            Some(Issue {
                number: u32::try_from(item["number"].as_u64()?).ok()?,
                title: text(item, "title"),
                author: item["author"]["login"].as_str().unwrap_or("?").to_owned(),
                labels: item["labels"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|l| l["name"].as_str().map(str::to_owned))
                    .collect(),
                url: text(item, "url"),
                updated: text(item, "updatedAt"),
            })
        })
        .collect()
}

/// « 2026-12-15T17:03:24Z » devient « 2026-12-15 » : la date suffit dans une liste.
pub fn day(timestamp: &str) -> &str {
    timestamp.split('T').next().unwrap_or(timestamp)
}

fn run(dir: &Path, args: &[&str]) -> Result<String, String> {
    let output = crate::platform::command("gh")
        .args(args)
        .current_dir(dir)
        .stdin(Stdio::null())
        .env("GH_PROMPT_DISABLED", "1")
        .env("NO_COLOR", "1")
        .output()
        .map_err(|_| {
            "La commande « gh » est introuvable : installez la CLI GitHub (brew install gh) puis `gh auth login`"
                .to_owned()
        })?;
    if output.status.success() {
        return Ok(String::from_utf8_lossy(&output.stdout).into_owned());
    }
    let error = String::from_utf8_lossy(&output.stderr);
    let first = error
        .lines()
        .find(|l| !l.trim().is_empty())
        .unwrap_or("échec de gh");
    Err(first.trim().to_owned())
}

const PULL_FIELDS: &str =
    "number,title,author,headRefName,isDraft,url,reviewDecision,statusCheckRollup,updatedAt";

/// Les pull requests ouvertes du dépôt du dossier.
pub fn pulls(dir: &Path) -> Result<Vec<Pull>, String> {
    run(
        dir,
        &[
            "pr",
            "list",
            "--state",
            "open",
            "--limit",
            "50",
            "--json",
            PULL_FIELDS,
        ],
    )
    .map(|json| parse_pulls(&json))
}

/// Les issues ouvertes du dépôt du dossier.
pub fn issues(dir: &Path) -> Result<Vec<Issue>, String> {
    run(
        dir,
        &[
            "issue",
            "list",
            "--state",
            "open",
            "--limit",
            "50",
            "--json",
            "number,title,author,labels,url,updatedAt",
        ],
    )
    .map(|json| parse_issues(&json))
}

/// Bascule sur la branche d'une pull request.
pub fn checkout(dir: &Path, number: u32) -> Result<(), String> {
    run(dir, &["pr", "checkout", &number.to_string()]).map(drop)
}

/// Ouvre une pull request depuis la branche courante, qui doit déjà être envoyée. Sans titre, GitHub reprend ceux des
/// commits. Renvoie l'adresse de la pull request créée.
pub fn create_pull(dir: &Path, title: &str, draft: bool) -> Result<String, String> {
    let title = title.trim();
    let mut args = vec!["pr", "create"];
    if title.is_empty() {
        args.push("--fill");
    } else {
        args.extend(["--title", title, "--body", ""]);
    }
    if draft {
        args.push("--draft");
    }
    run(dir, &args).map(|out| out.lines().last().unwrap_or_default().trim().to_owned())
}

/// Fusionne une pull request et supprime sa branche distante.
pub fn merge(dir: &Path, number: u32, how: Merge) -> Result<(), String> {
    let flag = match how {
        Merge::Commit => "--merge",
        Merge::Squash => "--squash",
        Merge::Rebase => "--rebase",
    };
    run(
        dir,
        &["pr", "merge", &number.to_string(), flag, "--delete-branch"],
    )
    .map(drop)
}

/// Le texte « Conflit » ou « OK » le plus utile d'une pull request pour la barre d'état.
pub fn summary(checks: Checks) -> String {
    match (checks.total(), checks.failed, checks.pending) {
        (0, _, _) => "aucune vérification".into(),
        (_, 0, 0) => format!("{} vérifications réussies", checks.passed),
        (_, failed, _) if failed > 0 => format!("{failed} vérification(s) en échec"),
        (_, _, pending) => format!("{pending} vérification(s) en cours"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PULLS: &str = r#"[
      {"number": 5, "title": "Dépendances", "author": {"login": "Masmarino"}, "headRefName": "deps/x",
       "isDraft": false, "url": "https://github.com/a/b/pull/5", "reviewDecision": "APPROVED",
       "updatedAt": "2026-12-15T17:03:24Z",
       "statusCheckRollup": [
         {"__typename": "CheckRun", "status": "COMPLETED", "conclusion": "SUCCESS"},
         {"__typename": "CheckRun", "status": "COMPLETED", "conclusion": "SKIPPED"},
         {"__typename": "CheckRun", "status": "COMPLETED", "conclusion": "FAILURE"},
         {"__typename": "CheckRun", "status": "IN_PROGRESS", "conclusion": ""},
         {"__typename": "StatusContext", "state": "SUCCESS"},
         {"__typename": "StatusContext", "state": "PENDING"}
       ]},
      {"number": 6, "title": "Brouillon", "author": {"login": "dependabot"}, "headRefName": "wip",
       "isDraft": true, "url": "u", "reviewDecision": "", "statusCheckRollup": [], "updatedAt": ""}
    ]"#;

    #[test]
    fn pull_requests_are_read_with_their_checks_and_review() {
        let pulls = parse_pulls(PULLS);
        assert_eq!(pulls.len(), 2);
        assert_eq!(pulls[0].number, 5);
        assert_eq!(pulls[0].author, "Masmarino");
        assert_eq!(pulls[0].branch, "deps/x");
        assert_eq!(pulls[0].review, Review::Approved);
        assert_eq!(
            pulls[0].checks,
            Checks {
                passed: 3,
                failed: 1,
                pending: 2
            }
        );
        assert!(pulls[1].draft);
        assert_eq!(pulls[1].review, Review::None);
        assert_eq!(pulls[1].checks.total(), 0);
    }

    #[test]
    fn issues_are_read_with_their_labels() {
        let issues = parse_issues(
            r#"[{"number": 9, "title": "Bug", "author": {"login": "x"},
                 "labels": [{"name": "bug"}, {"name": "ui"}], "url": "u", "updatedAt": "2026-01-02T03:04:05Z"}]"#,
        );
        assert_eq!(issues.len(), 1);
        assert_eq!(issues[0].labels, ["bug", "ui"]);
        assert_eq!(day(&issues[0].updated), "2026-01-02");
    }

    #[test]
    fn garbage_gives_an_empty_list_instead_of_a_crash() {
        assert!(parse_pulls("pas du json").is_empty());
        assert!(parse_issues("{}").is_empty());
    }

    #[test]
    fn the_summary_names_the_worst_state() {
        let checks = |passed, failed, pending| Checks {
            passed,
            failed,
            pending,
        };
        assert_eq!(summary(checks(0, 0, 0)), "aucune vérification");
        assert_eq!(summary(checks(4, 0, 0)), "4 vérifications réussies");
        assert_eq!(summary(checks(3, 1, 2)), "1 vérification(s) en échec");
        assert_eq!(summary(checks(3, 0, 2)), "2 vérification(s) en cours");
    }
}

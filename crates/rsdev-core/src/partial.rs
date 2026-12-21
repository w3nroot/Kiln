//! Valider une partie seulement des changements d'un fichier : les blocs cochés.

use std::{
    collections::{HashMap, HashSet},
    io::Write as _,
    path::Path,
    process::Stdio,
};

use crate::git::{self, Change, File};

/// Un bloc (`@@ … @@`) d'un patch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hunk {
    /// La ligne `@@ -a,b +c,d @@ contexte`.
    pub header: String,
    pub lines: Vec<String>,
}

impl Hunk {
    /// Ce qu'on montre pour le reconnaître : les lignes ajoutées et retirées, et le contexte du serveur.
    pub fn summary(&self) -> String {
        let added = self.lines.iter().filter(|l| l.starts_with('+')).count();
        let removed = self.lines.iter().filter(|l| l.starts_with('-')).count();
        let context = self.header.rsplit("@@").next().unwrap_or_default().trim();
        let first = self
            .lines
            .iter()
            .find(|l| l.starts_with(['+', '-']))
            .map(|l| l[1..].trim())
            .unwrap_or_default();
        let place = self.header.split_whitespace().nth(2).unwrap_or_default();
        let place = place.trim_start_matches('+');
        let line = place.split(',').next().unwrap_or(place);
        let label = if first.is_empty() { context } else { first };
        format!("ligne {line} : +{added} −{removed}  {label}")
    }
}

/// L'en-tête d'un patch de fichier, et ses blocs.
pub fn parse(patch: &str) -> (String, Vec<Hunk>) {
    let mut header = String::new();
    let mut hunks: Vec<Hunk> = Vec::new();
    for line in patch.split_inclusive('\n') {
        let text = line.trim_end_matches('\n');
        if text.starts_with("@@") {
            hunks.push(Hunk {
                header: text.to_owned(),
                lines: Vec::new(),
            });
        } else if let Some(hunk) = hunks.last_mut() {
            hunk.lines.push(text.to_owned());
        } else {
            header.push_str(line);
        }
    }
    (header, hunks)
}

/// Le patch qui garde les blocs dont le rang n'est pas dans `skipped`.
fn selected(header: &str, hunks: &[Hunk], skipped: &HashSet<usize>) -> String {
    let mut patch = header.to_owned();
    for (_, hunk) in hunks
        .iter()
        .enumerate()
        .filter(|(ix, _)| !skipped.contains(ix))
    {
        patch.push_str(&hunk.header);
        patch.push('\n');
        for line in &hunk.lines {
            patch.push_str(line);
            patch.push('\n');
        }
    }
    patch
}

/// Met dans l'index `new` avec le contenu de `old` au dernier commit, et retire `old`.
fn stage_rename(top: &Path, old: &str, new: &str) -> Result<(), String> {
    let entry = run(top, &["ls-tree", "HEAD", "--", old], None)?;
    let (info, _) = entry.split_once('\t').ok_or("ancien fichier introuvable")?;
    let mut parts = info.split_whitespace();
    let (mode, _, sha) = (parts.next(), parts.next(), parts.next());
    let (Some(mode), Some(sha)) = (mode, sha) else {
        return Err("ancien fichier illisible".into());
    };
    run(top, &["rm", "--cached", "-q", "--", old], None)?;
    run(
        top,
        &[
            "update-index",
            "--add",
            "--cacheinfo",
            &format!("{mode},{sha},{new}"),
        ],
        None,
    )?;
    Ok(())
}

pub(crate) fn run(top: &Path, args: &[&str], input: Option<&str>) -> Result<String, String> {
    run_in(top, args, input, None)
}

/// Comme [`run`], avec un autre fichier d'index (`GIT_INDEX_FILE`) : on y prépare un arbre sans toucher au vrai index.
fn run_in(
    top: &Path,
    args: &[&str],
    input: Option<&str>,
    index: Option<&Path>,
) -> Result<String, String> {
    let mut command = crate::platform::command("git");
    if let Some(index) = index {
        command.env("GIT_INDEX_FILE", index);
    }
    let mut child = command
        .arg("-C")
        .arg(top)
        .arg("--literal-pathspecs")
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| e.to_string())?;
    if let (Some(text), Some(mut stdin)) = (input, child.stdin.take()) {
        stdin
            .write_all(text.as_bytes())
            .map_err(|e| e.to_string())?;
    }
    let output = child.wait_with_output().map_err(|e| e.to_string())?;
    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    } else {
        let text = [output.stderr, output.stdout].concat();
        Err(String::from_utf8_lossy(&text).trim().to_owned())
    }
}

/// Les blocs d'un fichier, au plus fin : sans contexte, chaque groupe de lignes modifiées est un bloc.
pub fn hunks(top: &Path, file: &File) -> Vec<Hunk> {
    parse(&git::diff_with(top, file, Some(0))).1
}

/// Valide les fichiers donnés ; pour ceux de `skipped`, sans les blocs décochés (par rang).
pub fn commit(
    top: &Path,
    files: &[File],
    skipped: &HashMap<String, HashSet<usize>>,
    message: &str,
) -> Result<String, String> {
    record(top, files, skipped, message, false)
}

/// Comme [`commit`], mais corrige le dernier commit : les blocs cochés s'y ajoutent, les autres restent à valider.
pub fn amend(
    top: &Path,
    files: &[File],
    skipped: &HashMap<String, HashSet<usize>>,
    message: &str,
) -> Result<String, String> {
    git::can_amend(top)?;
    record(top, files, skipped, message, true)
}

/// Met de côté une partie seulement des changements : les blocs cochés des fichiers modifiés, et les fichiers nouveaux
/// cochés en entier. Le reste du travail n'est pas touché. La mise de côté est une vraie entrée de `git stash`
/// (`stash@{0}`), qu'on reprend ensuite comme les autres.
///
/// On construit l'arbre de la mise de côté dans un index temporaire (HEAD + les blocs choisis), on en fait un commit
/// de mise de côté (parents : HEAD et un commit d'index vide), on l'inscrit par `git stash store`, puis on retire du
/// dossier de travail ce qui vient d'être mis de côté.
pub fn stash(
    top: &Path,
    files: &[File],
    skipped: &HashMap<String, HashSet<usize>>,
    message: &str,
) -> Result<String, String> {
    if files.is_empty() {
        return Err("aucun fichier choisi".into());
    }
    if crate::merge::merging(top) {
        return Err("une fusion est en cours".into());
    }
    if run(top, &["rev-parse", "--verify", "-q", "HEAD"], None).is_err() {
        return Err("il faut au moins un commit pour mettre de côté".into());
    }
    // Ce qu'on met de côté : un patch par fichier modifié (blocs cochés), et les fichiers nouveaux.
    let mut patches: Vec<String> = Vec::new();
    let mut added: Vec<&File> = Vec::new();
    for file in files {
        match file.change {
            Change::New => added.push(file),
            Change::Modified if file.renamed_from.is_none() => {
                let (header, hunks) = parse(&git::diff_with(top, file, Some(0)));
                let none = HashSet::new();
                let skip = skipped.get(&file.path).unwrap_or(&none);
                if hunks.is_empty() || skip.len() >= hunks.len() {
                    continue;
                }
                patches.push(selected(&header, &hunks, skip));
            }
            Change::Modified => {
                return Err(format!(
                    "{} est renommé : mettez-le de côté en entier avec « Git : mettre de côté »",
                    file.path
                ));
            }
            _ => return Err(format!("{} ne peut pas être mis de côté ainsi", file.path)),
        }
    }
    if patches.is_empty() && added.is_empty() {
        return Err("rien de coché à mettre de côté".into());
    }
    let index = std::env::temp_dir().join(format!("kiln-stash-index-{}", std::process::id()));
    let result = stash_into(top, &index, &patches, &added, message);
    let _ = std::fs::remove_file(&index);
    result
}

fn stash_into(
    top: &Path,
    index: &Path,
    patches: &[String],
    added: &[&File],
    message: &str,
) -> Result<String, String> {
    let tmp = Some(index);
    run_in(top, &["read-tree", "HEAD"], None, tmp)?;
    for patch in patches {
        run_in(
            top,
            &["apply", "--cached", "--recount", "--unidiff-zero", "-"],
            Some(patch),
            tmp,
        )?;
    }
    for file in added {
        run_in(top, &["add", "-f", "--", &file.path], None, tmp)?;
    }
    let work_tree = run_in(top, &["write-tree"], None, tmp)?.trim().to_owned();
    let head = run(top, &["rev-parse", "HEAD"], None)?.trim().to_owned();
    let base_tree = run(top, &["rev-parse", "HEAD^{tree}"], None)?
        .trim()
        .to_owned();
    let branch = run(top, &["rev-parse", "--abbrev-ref", "HEAD"], None)
        .map(|b| b.trim().to_owned())
        .unwrap_or_else(|_| "HEAD".into());
    let short = head.get(..7).unwrap_or(&head).to_owned();
    let title = if message.trim().is_empty() {
        format!("WIP on {branch}: {short}")
    } else {
        format!("On {branch}: {}", message.trim())
    };
    let index_commit = run(
        top,
        &[
            "commit-tree",
            &base_tree,
            "-p",
            &head,
            "-m",
            &format!("index on {branch}: {short}"),
        ],
        None,
    )?
    .trim()
    .to_owned();
    let stash_commit = run(
        top,
        &[
            "commit-tree",
            &work_tree,
            "-p",
            &head,
            "-p",
            &index_commit,
            "-m",
            &title,
        ],
        None,
    )?
    .trim()
    .to_owned();
    run(top, &["stash", "store", "-m", &title, &stash_commit], None)?;
    // La mise de côté existe : on retire du dossier de travail ce qu'elle contient. Si cela échoue, on la retire de la
    // pile plutôt que de laisser le même travail à deux endroits.
    let remove = || -> Result<(), String> {
        for patch in patches {
            run(
                top,
                &["apply", "-R", "--recount", "--unidiff-zero", "-"],
                Some(patch),
            )?;
        }
        for file in added {
            run(
                top,
                &[
                    "rm",
                    "-f",
                    "-q",
                    "--cached",
                    "--ignore-unmatch",
                    "--",
                    &file.path,
                ],
                None,
            )?;
            let path = top.join(&file.path);
            if path.is_file() {
                std::fs::remove_file(path).map_err(|e| e.to_string())?;
            }
        }
        Ok(())
    };
    if let Err(error) = remove() {
        let _ = run(top, &["stash", "drop", "-q", "stash@{0}"], None);
        return Err(format!(
            "impossible de retirer le travail mis de côté : {error}"
        ));
    }
    Ok(format!("mis de côté : {title}"))
}

fn record(
    top: &Path,
    files: &[File],
    skipped: &HashMap<String, HashSet<usize>>,
    message: &str,
    amend: bool,
) -> Result<String, String> {
    if files.is_empty() && !amend {
        return Err("aucun fichier choisi".into());
    }
    if message.trim().is_empty() {
        return Err("le message est vide".into());
    }
    if crate::merge::merging(top) {
        return Err("une fusion est en cours : validez-la en entier".into());
    }
    // Les différences se lisent avant de vider l'index : un renommage préparé n'y serait plus reconnu.
    let diffs: HashMap<&str, String> = files
        .iter()
        .filter(|f| skipped.get(&f.path).is_some_and(|s| !s.is_empty()))
        .map(|f| (f.path.as_str(), git::diff_with(top, f, Some(0))))
        .collect();
    // Rien ne doit rester prêt à valider d'une opération précédente.
    run(top, &["reset", "-q"], None).ok();
    for file in files {
        let partial = skipped
            .get(&file.path)
            .filter(|s| !s.is_empty())
            .filter(|_| file.change == Change::Modified || file.renamed_from.is_some());
        match partial {
            Some(skipped) => {
                let (mut header, hunks) =
                    parse(diffs.get(file.path.as_str()).map_or("", String::as_str));
                if hunks.is_empty() || skipped.len() >= hunks.len() {
                    // Tous les blocs décochés : rien à prendre de ce fichier, sauf un renommage seul.
                    if hunks.is_empty() {
                        for path in file.renamed_from.iter().chain([&file.path]) {
                            run(top, &["add", "-A", "--", path], None)?;
                        }
                    } else if let Some(old) = &file.renamed_from {
                        // Le renommage se valide quand même, avec le contenu d'avant.
                        stage_rename(top, old, &file.path)?;
                    }
                    continue;
                }
                if let Some(old) = &file.renamed_from {
                    // Le fichier est d'abord placé sous son nouveau nom avec l'ancien contenu ; les blocs
                    // cochés s'appliquent ensuite par-dessus, comme pour un fichier modifié.
                    stage_rename(top, old, &file.path)?;
                    header = format!(
                        "diff --git a/{p} b/{p}\n--- a/{p}\n+++ b/{p}\n",
                        p = file.path
                    );
                }
                let patch = selected(&header, &hunks, skipped);
                run(
                    top,
                    &["apply", "--cached", "--recount", "--unidiff-zero", "-"],
                    Some(&patch),
                )
                .map_err(|e| format!("{} : {e}", file.path))?;
            }
            None => {
                let paths = file
                    .renamed_from
                    .as_deref()
                    .into_iter()
                    .chain([file.path.as_str()]);
                for path in paths {
                    run(top, &["add", "-A", "--", path], None)?;
                }
            }
        }
    }
    if !amend && run(top, &["diff", "--cached", "--quiet"], None).is_ok() {
        return Err("aucun bloc coché".into());
    }
    let mut args = vec!["commit", "-m", message];
    if amend {
        args.push("--amend");
    }
    let summary = run(top, &args, None)?;
    Ok(summary.lines().next().unwrap_or_default().to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn only_the_checked_hunks_are_committed() {
        let dir = tempfile::tempdir().unwrap();
        let root = crate::platform::canonical(dir.path()).unwrap();
        let git = |args: &[&str]| run(&root, args, None).unwrap();
        for args in [
            &["init", "-q", "-b", "main"][..],
            &["config", "user.name", "essai"],
            &["config", "user.email", "essai@example.invalid"],
            &["config", "commit.gpgsign", "false"],
            &["config", "core.hooksPath", "/dev/null"],
        ] {
            git(args);
        }
        let lines: Vec<String> = (1..=30).map(|n| format!("ligne {n}")).collect();
        fs::write(root.join("a"), lines.join("\n") + "\n").unwrap();
        git(&["add", "-A"]);
        git(&["commit", "-qm", "base"]);
        let mut changed = lines;
        changed[1] = "DEUX".into();
        changed[14] = "QUINZE".into();
        changed[27] = "VINGT-HUIT".into();
        fs::write(root.join("a"), changed.join("\n") + "\n").unwrap();
        let (top, files) = git::changed_files(&root).unwrap();
        let found = hunks(&top, &files[0]);
        assert_eq!(found.len(), 3, "{found:?}");
        assert!(found[0].summary().contains("+1 −1"));
        // On ne prend que le deuxième bloc.
        let skipped = HashMap::from([(files[0].path.clone(), HashSet::from([0, 2]))]);
        assert!(commit(&top, &files, &skipped, "").is_err());
        commit(&top, &files, &skipped, "seulement le milieu").unwrap();
        let shown = git(&["show", "--format=", "HEAD"]);
        assert!(shown.contains("+QUINZE") && !shown.contains("+DEUX") && !shown.contains("VINGT"));
        // Les deux autres restent à valider.
        let left = hunks(&top, &git::changed_files(&root).unwrap().1[0]);
        assert_eq!(left.len(), 2);
        let all = HashMap::from([(files[0].path.clone(), HashSet::from([0, 1]))]);
        let files = git::changed_files(&root).unwrap().1;
        assert!(commit(&top, &files, &all, "tout décoché").is_err());
        commit(&top, &files, &HashMap::new(), "le reste").unwrap();
        assert!(git::changed_files(&root).unwrap().1.is_empty());
    }

    #[test]
    fn a_partial_stash_takes_only_the_checked_hunks_and_new_files() {
        let dir = tempfile::tempdir().unwrap();
        let root = crate::platform::canonical(dir.path()).unwrap();
        let git = |args: &[&str]| run(&root, args, None).unwrap();
        for args in [
            &["init", "-q", "-b", "main"][..],
            &["config", "user.name", "essai"],
            &["config", "user.email", "essai@example.invalid"],
            &["config", "commit.gpgsign", "false"],
            &["config", "core.hooksPath", "/dev/null"],
        ] {
            git(args);
        }
        let lines: Vec<String> = (1..=30).map(|n| format!("ligne {n}")).collect();
        fs::write(root.join("a"), lines.join("\n") + "\n").unwrap();
        git(&["add", "-A"]);
        git(&["commit", "-qm", "base"]);
        let mut changed = lines.clone();
        changed[1] = "DEUX".into();
        changed[14] = "QUINZE".into();
        changed[27] = "VINGT-HUIT".into();
        fs::write(root.join("a"), changed.join("\n") + "\n").unwrap();
        fs::write(root.join("neuf.txt"), "tout neuf\n").unwrap();
        let (top, files) = git::changed_files(&root).unwrap();
        let a = files.iter().find(|f| f.path == "a").unwrap();
        // On met de côté le bloc du milieu et le fichier neuf ; DEUX et VINGT-HUIT restent.
        let skipped = HashMap::from([(a.path.clone(), HashSet::from([0, 2]))]);
        let done = stash(&top, &files, &skipped, "le milieu").unwrap();
        assert!(done.contains("le milieu"), "{done}");
        let list = git(&["stash", "list"]);
        assert_eq!(list.lines().count(), 1, "{list}");
        assert!(list.contains("On main: le milieu"), "{list}");
        // Dans le dossier de travail : le milieu est revenu à l'état d'avant, les deux autres changements restent.
        let text = fs::read_to_string(root.join("a")).unwrap();
        assert!(
            text.contains("DEUX") && text.contains("VINGT-HUIT"),
            "{text}"
        );
        assert!(
            text.contains("ligne 15") && !text.contains("QUINZE"),
            "{text}"
        );
        assert!(!root.join("neuf.txt").exists());
        // La mise de côté contient le milieu et le fichier neuf, et rien d'autre.
        let shown = git(&["stash", "show", "-p", "--include-untracked", "stash@{0}"]);
        assert!(
            shown.contains("+QUINZE") && shown.contains("neuf.txt"),
            "{shown}"
        );
        assert!(
            !shown.contains("DEUX") && !shown.contains("VINGT"),
            "{shown}"
        );
        // La reprendre rend le travail entier.
        let back = crate::gitops::stash_apply(&root, 0, true).unwrap();
        assert!(back.contains("sur vos changements en cours"), "{back}");
        assert_eq!(
            fs::read_to_string(root.join("a")).unwrap(),
            changed.join("\n") + "\n"
        );
        assert_eq!(
            fs::read_to_string(root.join("neuf.txt")).unwrap(),
            "tout neuf\n"
        );
        assert!(git(&["stash", "list"]).is_empty());
        // Rien de coché : refusé, et rien n'est créé.
        let files = git::changed_files(&root).unwrap().1;
        let a = files.iter().find(|f| f.path == "a").unwrap();
        let all = HashMap::from([(a.path.clone(), HashSet::from([0, 1, 2]))]);
        let only_a: Vec<File> = files.iter().filter(|f| f.path == "a").cloned().collect();
        assert!(stash(&top, &only_a, &all, "").is_err());
        assert!(git(&["stash", "list"]).is_empty());
    }

    #[test]
    fn close_changes_split_and_amend_keeps_the_rest() {
        let dir = tempfile::tempdir().unwrap();
        let root = crate::platform::canonical(dir.path()).unwrap();
        let git = |args: &[&str]| run(&root, args, None).unwrap();
        for args in [
            &["init", "-q", "-b", "main"][..],
            &["config", "user.name", "essai"],
            &["config", "user.email", "essai@example.invalid"],
            &["config", "commit.gpgsign", "false"],
            &["config", "core.hooksPath", "/dev/null"],
        ] {
            git(args);
        }
        let lines: Vec<String> = (1..=6).map(|n| format!("l{n}")).collect();
        fs::write(root.join("a"), lines.join("\n") + "\n").unwrap();
        git(&["add", "-A"]);
        git(&["commit", "-qm", "base"]);
        // Deux changements séparés d'une seule ligne : un seul bloc avec le contexte par défaut.
        let mut changed = lines;
        changed[1] = "DEUX".into();
        changed[3] = "QUATRE".into();
        fs::write(root.join("a"), changed.join("\n") + "\n").unwrap();
        fs::write(root.join("neuf"), "tout neuf\n").unwrap();
        let (top, files) = git::changed_files(&root).unwrap();
        let a = files.iter().find(|f| f.path == "a").unwrap();
        assert_eq!(parse(&git::diff(&top, a)).1.len(), 1);
        assert_eq!(hunks(&top, a).len(), 2);
        // Le premier commit ne prend que `neuf`, puis on y ajoute le premier bloc de `a`.
        let neuf: Vec<File> = files.iter().filter(|f| f.path == "neuf").cloned().collect();
        commit(&top, &neuf, &HashMap::new(), "ajoute neuf").unwrap();
        let both: Vec<File> = git::changed_files(&root).unwrap().1;
        let skipped = HashMap::from([("a".to_owned(), HashSet::from([1]))]);
        amend(&top, &both, &skipped, "ajoute neuf et DEUX").unwrap();
        let shown = git(&["show", "--format=%s", "HEAD"]);
        assert!(shown.starts_with("ajoute neuf et DEUX"));
        assert!(
            shown.contains("+DEUX") && shown.contains("+tout neuf") && !shown.contains("QUATRE")
        );
        // Le second bloc reste à valider, dans l'arbre de travail.
        let left = git::changed_files(&root).unwrap().1;
        assert_eq!(left.len(), 1);
        assert!(git::diff(&top, &left[0]).contains("+QUATRE"));
        assert_eq!(git(&["rev-list", "--count", "HEAD"]).trim(), "2");
    }

    #[test]
    fn a_renamed_file_can_be_committed_in_part() {
        let dir = tempfile::tempdir().unwrap();
        let root = crate::platform::canonical(dir.path()).unwrap();
        let git = |args: &[&str]| run(&root, args, None).unwrap();
        for args in [
            &["init", "-q", "-b", "main"][..],
            &["config", "user.name", "essai"],
            &["config", "user.email", "essai@example.invalid"],
            &["config", "commit.gpgsign", "false"],
            &["config", "core.hooksPath", "/dev/null"],
        ] {
            git(args);
        }
        let body: String = (1..=30).map(|n| format!("ligne {n}\n")).collect();
        fs::write(root.join("ancien.txt"), &body).unwrap();
        git(&["add", "."]);
        git(&["commit", "-q", "-m", "départ"]);
        git(&["mv", "ancien.txt", "nouveau.txt"]);
        let changed = body
            .replace("ligne 3\n", "ligne trois\n")
            .replace("ligne 27\n", "ligne vingt-sept\n");
        fs::write(root.join("nouveau.txt"), changed).unwrap();
        let file = git::changed_files(&root)
            .unwrap()
            .1
            .into_iter()
            .find(|f| f.path == "nouveau.txt")
            .unwrap();
        assert_eq!(file.renamed_from.as_deref(), Some("ancien.txt"));
        let found = hunks(&root, &file);
        assert_eq!(found.len(), 2, "{found:?}");
        // On laisse de côté le second bloc.
        let skipped = HashMap::from([(file.path.clone(), HashSet::from([1]))]);
        commit(&root, &[file], &skipped, "renommé en partie").unwrap();
        let committed = git(&["show", "HEAD:nouveau.txt"]);
        assert!(
            committed.contains("ligne trois") && committed.contains("ligne 27"),
            "{committed}"
        );
        assert!(!committed.contains("vingt-sept"));
        assert!(git(&["ls-tree", "-r", "--name-only", "HEAD"]).trim() == "nouveau.txt");
        let left = fs::read_to_string(root.join("nouveau.txt")).unwrap();
        assert!(
            left.contains("vingt-sept"),
            "le bloc écarté reste dans le fichier"
        );
    }
}

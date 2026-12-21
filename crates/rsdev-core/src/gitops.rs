//! Les opérations Git au-delà du commit : pile de stash, étiquettes, reset, reflog, comparaison,
//! bisect et réécriture de l'historique.
//!
//! Aucune ne demande de saisie à `git` : sans terminal, il attendrait sans fin.

use std::{io::Write as _, path::Path, process::Stdio};

use crate::{
    git::{Commit, ago},
    task::Task,
};

/// Lance `git` dans `top` ; rend sa sortie, ou son message d'erreur.
fn run(top: &Path, args: &[&str]) -> Result<String, String> {
    run_with(top, args, &[])
}

fn run_with(top: &Path, args: &[&str], env: &[(&str, &str)]) -> Result<String, String> {
    let output = crate::platform::command("git")
        .arg("-C")
        .arg(top)
        .args(args)
        .envs(env.iter().copied())
        .env("GIT_EDITOR", "true")
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(Stdio::null())
        .output()
        .map_err(|e| e.to_string())?;
    let out = String::from_utf8_lossy(&output.stdout).into_owned();
    if output.status.success() {
        Ok(out)
    } else {
        let text = [output.stderr, output.stdout].concat();
        let text = String::from_utf8_lossy(&text).trim().to_owned();
        Err(text.lines().next().unwrap_or("échec").to_owned())
    }
}

fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

/// Un nom de branche, d'étiquette ou de commit ne doit jamais passer pour une option.
fn plain(name: &str) -> Result<&str, String> {
    if name.is_empty() || name.starts_with('-') || name.contains(char::is_whitespace) {
        Err(format!("nom invalide : « {name} »"))
    } else {
        Ok(name)
    }
}

// — Stash —

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stash {
    pub index: usize,
    pub message: String,
    pub when: String,
}

pub fn stashes(top: &Path) -> Vec<Stash> {
    let out = run(top, &["stash", "list", "--format=%gd%x1f%gs%x1f%ct"]).unwrap_or_default();
    out.lines()
        .enumerate()
        .filter_map(|(index, line)| {
            let mut fields = line.split('\x1f');
            fields.next()?;
            let message = fields.next()?.to_owned();
            let time: i64 = fields.next()?.parse().ok()?;
            Some(Stash {
                index,
                message,
                when: ago(now() - time),
            })
        })
        .collect()
}

/// Met de côté le travail non validé, fichiers nouveaux compris, sous un nom.
pub fn stash_push(top: &Path, message: &str) -> Result<String, String> {
    let mut args = vec!["stash", "push", "--include-untracked"];
    if !message.trim().is_empty() {
        args.extend(["-m", message.trim()]);
    }
    run(top, &args).map(|out| out.lines().next().unwrap_or_default().to_owned())
}

/// Reprend une mise de côté ; `drop` la retire de la pile (elle y reste en cas de conflit).
pub fn stash_apply(top: &Path, index: usize, drop: bool) -> Result<String, String> {
    let name = format!("stash@{{{index}}}");
    let command = if drop { "pop" } else { "apply" };
    match run(top, &["stash", command, &name]) {
        Ok(_) => Ok(format!("{name} repris")),
        // Git refuse de reprendre une mise de côté sur un fichier qui a d'autres changements, même sur d'autres blocs
        // (c'est le cas après une mise de côté partielle). On applique alors ses différences à la main : elles passent
        // si les blocs ne se chevauchent pas, et rien n'est modifié sinon.
        Err(error)
            if error.contains("would be overwritten") || error.contains("seraient écrasées") =>
        {
            let patch = run(top, &["stash", "show", "-p", "--include-untracked", &name])?;
            crate::partial::run(top, &["apply", "--recount", "-"], Some(&patch)).map_err(|e| {
                format!(
                    "{name} chevauche vos changements en cours ({})",
                    e.lines().next().unwrap_or("échec")
                )
            })?;
            if drop {
                run(top, &["stash", "drop", "-q", &name])?;
            }
            Ok(format!("{name} repris sur vos changements en cours"))
        }
        Err(error) => Err(error),
    }
}

pub fn stash_drop(top: &Path, index: usize) -> Result<String, String> {
    let name = format!("stash@{{{index}}}");
    run(top, &["stash", "drop", &name]).map(|_| format!("{name} supprimé"))
}

/// Les différences d'une mise de côté.
pub fn stash_show(top: &Path, index: usize) -> String {
    let name = format!("stash@{{{index}}}");
    run(
        top,
        &[
            "stash",
            "show",
            "-p",
            "--include-untracked",
            "--no-color",
            &name,
        ],
    )
    .unwrap_or_default()
}

// — Étiquettes —

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tag {
    pub name: String,
    pub subject: String,
}

pub fn tags(top: &Path) -> Vec<Tag> {
    let out = run(
        top,
        &[
            "tag",
            "--list",
            "--sort=-creatordate",
            "--format=%(refname:short)\x1f%(contents:subject)",
        ],
    )
    .unwrap_or_default();
    out.lines()
        .filter_map(|line| {
            let (name, subject) = line.split_once('\x1f')?;
            Some(Tag {
                name: name.to_owned(),
                subject: subject.to_owned(),
            })
        })
        .collect()
}

/// Pose une étiquette sur `target` ; avec un message, elle est annotée.
pub fn create_tag(top: &Path, name: &str, target: &str, message: &str) -> Result<String, String> {
    let (name, target) = (plain(name)?, plain(target)?);
    let message = message.trim();
    let mut args = vec!["tag"];
    if !message.is_empty() {
        args.extend(["-a", "-m", message]);
    }
    args.extend(["--", name, target]);
    run(top, &args).map(|_| format!("Étiquette {name} posée"))
}

pub fn delete_tag(top: &Path, name: &str) -> Result<String, String> {
    let name = plain(name)?;
    run(top, &["tag", "--delete", "--", name]).map(|_| format!("Étiquette {name} supprimée"))
}

/// La commande qui envoie une étiquette, ou toutes.
pub fn push_tags(name: Option<&str>) -> Result<Task, String> {
    let target = match name {
        Some(name) => format!("refs/tags/{}", plain(name)?),
        None => "--tags".to_owned(),
    };
    Ok(Task {
        dir: None,
        label: format!("git push {target}"),
        program: "git".into(),
        args: ["push", "origin", &target].map(str::to_owned).to_vec(),
    })
}

/// La commande qui envoie la branche en écrasant le distant, mais seulement s'il n'a pas bougé
/// depuis le dernier `fetch`.
pub fn force_push() -> Task {
    Task {
        dir: None,
        label: "git push --force-with-lease".into(),
        program: "git".into(),
        args: ["push", "--force-with-lease"].map(str::to_owned).to_vec(),
    }
}

// — Branches —

/// Les branches locales, avec le fait d'être fusionnées dans la courante.
pub fn branch_states(top: &Path) -> Vec<(String, bool, bool)> {
    let merged: Vec<String> = run(top, &["branch", "--format=%(refname:short)", "--merged"])
        .unwrap_or_default()
        .lines()
        .map(str::to_owned)
        .collect();
    crate::git::branches(top)
        .into_iter()
        .map(|(name, current)| {
            let done = merged.contains(&name);
            (name, current, done)
        })
        .collect()
}

pub fn delete_branch(top: &Path, name: &str, force: bool) -> Result<String, String> {
    let name = plain(name)?;
    let tip = run(top, &["rev-parse", "--short", name])?.trim().to_owned();
    let flag = if force { "-D" } else { "-d" };
    run(top, &["branch", flag, "--", name])?;
    Ok(format!(
        "Branche {name} supprimée (elle était sur {tip}, retrouvable par « git branch x {tip} »)"
    ))
}

pub fn rename_branch(top: &Path, old: &str, new: &str) -> Result<String, String> {
    let (old, new) = (plain(old)?, plain(new)?);
    run(top, &["branch", "-m", "--", old, new]).map(|_| format!("Branche {old} renommée en {new}"))
}

/// Les branches distantes qui n'ont pas encore de branche locale du même nom.
pub fn remote_branches(top: &Path) -> Vec<String> {
    let local: Vec<String> = crate::git::branches(top)
        .into_iter()
        .map(|(n, _)| n)
        .collect();
    run(
        top,
        &["for-each-ref", "--format=%(refname:short)", "refs/remotes"],
    )
    .unwrap_or_default()
    .lines()
    .filter(|name| !name.ends_with("/HEAD") && name.contains('/'))
    .filter(|name| {
        let short = name.split_once('/').map_or(*name, |(_, short)| short);
        !local.iter().any(|l| l == short)
    })
    .map(str::to_owned)
    .collect()
}

/// Crée la branche locale qui suit `remote` (« origin/x ») et s'y place.
pub fn track_branch(top: &Path, remote: &str) -> Result<String, String> {
    let remote = plain(remote)?;
    let (_, local) = remote.split_once('/').ok_or("branche distante invalide")?;
    let local = plain(local)?;
    run(top, &["switch", "--create", local, "--track", remote])?;
    Ok(format!("Branche {local} créée, elle suit {remote}"))
}

// — Arbres de travail —

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Worktree {
    pub path: std::path::PathBuf,
    pub branch: String,
    pub main: bool,
}

pub fn worktrees(top: &Path) -> Vec<Worktree> {
    let out = run(top, &["worktree", "list", "--porcelain"]).unwrap_or_default();
    let mut found: Vec<Worktree> = Vec::new();
    for line in out.lines() {
        if let Some(path) = line.strip_prefix("worktree ") {
            found.push(Worktree {
                path: path.into(),
                branch: String::new(),
                main: found.is_empty(),
            });
        } else if let (Some(branch), Some(last)) = (line.strip_prefix("branch "), found.last_mut())
        {
            last.branch = branch.trim_start_matches("refs/heads/").to_owned();
        } else if line == "detached"
            && let Some(last) = found.last_mut()
        {
            last.branch = "(détaché)".into();
        }
    }
    found
}

/// Un nouvel arbre de travail à côté du projet, sur une nouvelle branche `branch`.
pub fn add_worktree(top: &Path, branch: &str) -> Result<std::path::PathBuf, String> {
    let branch = plain(branch)?;
    let root = run(top, &["rev-parse", "--show-toplevel"])?
        .trim()
        .to_owned();
    let root = std::path::PathBuf::from(root);
    let name = root
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();
    let target = root
        .parent()
        .ok_or("dossier parent introuvable")?
        .join(format!("{name}-{}", branch.replace('/', "-")));
    if target.symlink_metadata().is_ok() {
        return Err(format!("{} existe déjà", target.display()));
    }
    run(
        top,
        &["worktree", "add", "-b", branch, &target.to_string_lossy()],
    )?;
    Ok(target)
}

pub fn remove_worktree(top: &Path, path: &Path) -> Result<String, String> {
    run(top, &["worktree", "remove", &path.to_string_lossy()])
        .map(|_| format!("Arbre de travail {} retiré", path.display()))
}

// — Fichiers ignorés —

/// Ajoute `path` (un fichier ou un dossier du dépôt) à `.gitignore`, à la racine du dépôt.
pub fn ignore(top: &Path, path: &Path) -> Result<String, String> {
    let root = run(top, &["rev-parse", "--show-toplevel"])?
        .trim()
        .to_owned();
    let root = std::path::PathBuf::from(root);
    let relative = path
        .strip_prefix(&root)
        .map_err(|_| "ce fichier n'est pas dans le dépôt")?;
    let mut pattern = format!("/{}", relative.to_string_lossy());
    if path.is_dir() {
        pattern.push('/');
    }
    // Un nom qui ressemblerait à un motif doit être pris tel quel.
    for special in ['*', '?', '[', '!', '#'] {
        pattern = pattern.replace(special, &format!("\\{special}"));
    }
    let file = root.join(".gitignore");
    let current = std::fs::read_to_string(&file).unwrap_or_default();
    if current.lines().any(|l| l == pattern) {
        return Ok(format!("{pattern} est déjà ignoré"));
    }
    let separator = if current.is_empty() || current.ends_with('\n') {
        ""
    } else {
        "\n"
    };
    std::fs::write(&file, format!("{current}{separator}{pattern}\n")).map_err(|e| e.to_string())?;
    let tracked = run(
        top,
        &[
            "ls-files",
            "--error-unmatch",
            "--",
            &relative.to_string_lossy(),
        ],
    )
    .is_ok();
    Ok(if tracked {
        format!(
            "{pattern} ajouté à .gitignore (déjà suivi par Git : il le reste tant qu'on ne le retire pas de l'index)"
        )
    } else {
        format!("{pattern} ajouté à .gitignore")
    })
}

// — Reset, annulation, reflog —

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reset {
    /// Garde les changements prêts à valider.
    Soft,
    /// Garde les changements, à ajouter de nouveau.
    Mixed,
    /// Efface les changements.
    Hard,
}

impl Reset {
    fn flag(self) -> &'static str {
        match self {
            Reset::Soft => "--soft",
            Reset::Mixed => "--mixed",
            Reset::Hard => "--hard",
        }
    }
}

/// Ramène la branche courante sur `target`. Le reflog garde l'ancienne pointe.
pub fn reset(top: &Path, target: &str, mode: Reset) -> Result<String, String> {
    let target = plain(target)?;
    if crate::merge::merging(top) {
        return Err("une fusion est en cours".into());
    }
    run(top, &["reset", mode.flag(), target, "--"])?;
    Ok(format!(
        "Branche ramenée sur {}",
        target.get(..7).unwrap_or(target)
    ))
}

/// Défait le dernier commit en gardant ses changements, s'il n'est pas encore envoyé.
pub fn undo_commit(top: &Path) -> Result<String, String> {
    if crate::merge::merging(top) {
        return Err("une fusion est en cours".into());
    }
    run(top, &["rev-parse", "--verify", "-q", "HEAD~1"])
        .map_err(|_| "pas de commit avant celui-ci")?;
    if run(top, &["merge-base", "--is-ancestor", "HEAD", "@{upstream}"]).is_ok() {
        return Err("le dernier commit est déjà envoyé".into());
    }
    if run(top, &["rev-parse", "--verify", "-q", "HEAD^2"]).is_ok() {
        return Err("le dernier commit est une fusion".into());
    }
    let subject = run(top, &["log", "-1", "--format=%s"])?.trim().to_owned();
    run(top, &["reset", "--soft", "HEAD~1"])?;
    Ok(format!(
        "Commit défait : « {subject} » (ses changements sont prêts à valider)"
    ))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub hash: String,
    pub selector: String,
    pub action: String,
    pub when: String,
}

/// Les derniers déplacements de `HEAD` : ce qui permet de retrouver un commit « perdu ».
pub fn reflog(top: &Path, limit: usize) -> Vec<Entry> {
    let count = format!("--max-count={limit}");
    let out = run(
        top,
        &["reflog", "show", &count, "--format=%H%x1f%gd%x1f%gs%x1f%ct"],
    )
    .unwrap_or_default();
    out.lines()
        .filter_map(|line| {
            let mut fields = line.split('\x1f');
            Some(Entry {
                hash: fields.next()?.to_owned(),
                selector: fields.next()?.to_owned(),
                action: fields.next()?.to_owned(),
                when: ago(now() - fields.next()?.parse::<i64>().ok()?),
            })
        })
        .collect()
}

// — Comparaison —

fn parse_pairs(out: &str, mark: bool) -> Vec<(Commit, String)> {
    out.split('\x01')
        .filter_map(|entry| {
            let (header, patch) = entry.split_once('\x02')?;
            let (side, header) = header.split_at(header.find(['<', '>'])? + 1);
            let mut commit = crate::git::parse_commit(header)?;
            if mark {
                let arrow = if side.ends_with('<') { "←" } else { "→" };
                commit.subject = format!("{arrow} {}", commit.subject);
            }
            Some((commit, patch.trim_start_matches('\n').to_owned()))
        })
        .collect()
}

/// Les commits qui diffèrent entre la branche courante (←) et `other` (→), avec leurs différences.
pub fn compare(top: &Path, other: &str) -> Result<Vec<(Commit, String)>, String> {
    let range = format!("HEAD...{}", plain(other)?);
    let format = format!("--format=%x01%m{}%x02", crate::git::FIELDS);
    let out = run(
        top,
        &[
            "log",
            "--left-right",
            "--max-count=300",
            "--no-color",
            "--no-ext-diff",
            "-p",
            &format,
            &range,
            "--",
        ],
    )?;
    Ok(parse_pairs(&out, true))
}

/// Les différences d'un fichier entre la révision donnée et l'arbre de travail.
pub fn file_against(path: &Path, rev: &str) -> Result<String, String> {
    let (Some(dir), Some(name)) = (path.parent(), path.file_name().and_then(|n| n.to_str())) else {
        return Err("fichier invalide".into());
    };
    run(
        dir,
        &[
            "--literal-pathspecs",
            "diff",
            "--no-color",
            "--no-ext-diff",
            plain(rev)?,
            "--",
            name,
        ],
    )
}

/// Remet un fichier tel qu'il était dans la révision donnée (dans l'arbre de travail et l'index), sans toucher au reste.
/// Un fichier absent de cette révision est refusé : rien n'est supprimé.
pub fn restore_file_from(path: &Path, rev: &str) -> Result<(), String> {
    let (Some(dir), Some(name)) = (path.parent(), path.file_name().and_then(|n| n.to_str())) else {
        return Err("fichier invalide".into());
    };
    let spec = format!("{}:./{name}", plain(rev)?);
    run(dir, &["cat-file", "-e", &spec])
        .map_err(|_| format!("ce fichier n'existe pas dans {}", short_rev(rev)))?;
    run(
        dir,
        &[
            "--literal-pathspecs",
            "restore",
            "--source",
            plain(rev)?,
            "--staged",
            "--worktree",
            "--",
            name,
        ],
    )
    .map(|_| ())
}

fn short_rev(rev: &str) -> &str {
    rev.get(..7).unwrap_or(rev)
}

// — Bisect —

/// Une recherche par dichotomie est en cours.
pub fn bisecting(top: &Path) -> bool {
    run(top, &["bisect", "log"]).is_ok()
}

/// Commence : `bad` est un commit où le défaut existe, `good` un commit où il n'existait pas.
pub fn bisect_start(top: &Path, bad: &str, good: &str) -> Result<String, String> {
    let (bad, good) = (plain(bad)?, plain(good)?);
    if bisecting(top) {
        return Err("une recherche est déjà en cours".into());
    }
    let dirty = run(top, &["status", "--porcelain", "--untracked-files=no"])?;
    if !dirty.trim().is_empty() {
        return Err("des changements non validés : mettez-les de côté d'abord".into());
    }
    run(top, &["bisect", "start", bad, good, "--"])?;
    bisect_state(top)
}

/// `verdict` : « good », « bad » ou « skip ».
pub fn bisect_mark(top: &Path, verdict: &str) -> Result<String, String> {
    if !["good", "bad", "skip"].contains(&verdict) || !bisecting(top) {
        return Err("aucune recherche en cours".into());
    }
    run(top, &["bisect", verdict])?;
    bisect_state(top)
}

pub fn bisect_end(top: &Path) -> Result<String, String> {
    run(top, &["bisect", "reset"]).map(|_| "Recherche terminée, retour sur la branche".to_owned())
}

/// Le coupable d'après le journal de `git bisect`. Git l'écrit `# first bad commit: [hash] sujet`, et depuis la 2.56
/// `# first 'bad' commit: [hash] sujet` (avec les termes choisis, il y a d'autres mots) : on ne retient que la forme
/// « # first … commit: [hash] sujet ».
fn culprit(log: &str) -> Option<(&str, &str)> {
    log.lines().find_map(|line| {
        let rest = line.strip_prefix("# first ")?;
        let (_, after) = rest.split_once("commit: [")?;
        Some(
            after
                .split_once("] ")
                .unwrap_or((after.trim_end_matches(']'), "")),
        )
    })
}

/// Où en est la recherche : le commit à essayer, ou le coupable.
fn bisect_state(top: &Path) -> Result<String, String> {
    let log = run(top, &["bisect", "log"])?;
    if let Some((hash, subject)) = culprit(&log) {
        let short = hash.get(..7).unwrap_or(hash);
        return Ok(format!("Premier commit défectueux : {short} {subject}"));
    }
    let current = run(top, &["log", "-1", "--format=%h %s"]).unwrap_or_default();
    let left = run(top, &["bisect", "view", "--oneline"]).map_or(0, |v| v.lines().count());
    Ok(format!(
        "À essayer : {} (encore ~{left} commit(s) à départager). Dites s'il est bon ou mauvais.",
        current.trim()
    ))
}

/// Le titre et le détail du message d'un commit.
pub fn message(top: &Path, hash: &str) -> Result<(String, String), String> {
    let out = run(top, &["log", "-1", "--format=%B", plain(hash)?])?;
    let (subject, body) = out.trim().split_once('\n').unwrap_or((out.trim(), ""));
    Ok((subject.trim().to_owned(), body.trim().to_owned()))
}

// — Réécriture de l'historique —

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Rewrite {
    /// Nouveau message (titre et détail).
    Reword(String),
    Drop,
    /// Fond le commit dans celui d'avant, qui garde son message.
    Fixup,
}

/// Réécrit un commit de la branche courante en rejouant ceux qui le suivent. Au premier conflit,
/// tout est abandonné. Refusé pour un commit déjà envoyé ou en présence de fusions.
pub fn rewrite(top: &Path, hash: &str, op: &Rewrite) -> Result<String, String> {
    let hash = plain(hash)?;
    if crate::merge::merging(top) || rebasing(top) {
        return Err("une opération Git est déjà en cours".into());
    }
    let full = run(
        top,
        &["rev-parse", "--verify", &format!("{hash}^{{commit}}")],
    )?
    .trim()
    .to_owned();
    if run(top, &["merge-base", "--is-ancestor", &full, "HEAD"]).is_err() {
        return Err("ce commit n'est pas sur la branche courante".into());
    }
    if run(top, &["merge-base", "--is-ancestor", &full, "@{upstream}"]).is_ok() {
        return Err("ce commit est déjà envoyé : le réécrire obligerait à forcer l'envoi".into());
    }
    // Pour fondre un commit, celui d'avant doit faire partie de ce qui est rejoué.
    let start = match op {
        Rewrite::Fixup => format!("{full}^"),
        _ => full.clone(),
    };
    if run(
        top,
        &[
            "rev-parse",
            "--verify",
            "-q",
            &format!("{start}^{{commit}}"),
        ],
    )
    .is_err()
    {
        return Err(match op {
            Rewrite::Fixup => "il n'y a pas de commit avant celui-ci".into(),
            _ => "impossible de réécrire le premier commit".into(),
        });
    }
    let base = run(top, &["rev-parse", "--verify", &format!("{start}^")]);
    let range = match &base {
        Ok(base) => format!("{}..HEAD", base.trim()),
        Err(_) => "HEAD".to_owned(),
    };
    if !run(top, &["rev-list", "--merges", &range])?
        .trim()
        .is_empty()
    {
        return Err("des fusions sont dans la zone à réécrire".into());
    }
    let listed = run(top, &["rev-list", "--reverse", "--topo-order", &range])?;
    let message_file = match op {
        Rewrite::Reword(message) if message.trim().is_empty() => {
            return Err("le message est vide".into());
        }
        Rewrite::Reword(message) => {
            let mut file = tempfile::NamedTempFile::new().map_err(|e| e.to_string())?;
            file.write_all(message.as_bytes())
                .map_err(|e| e.to_string())?;
            Some(file)
        }
        _ => None,
    };
    let mut todo = String::new();
    for line in listed.lines() {
        match (line == full, op) {
            (true, Rewrite::Drop) => todo.push_str(&format!("drop {line}\n")),
            (true, Rewrite::Fixup) => todo.push_str(&format!("fixup {line}\n")),
            (true, Rewrite::Reword(_)) => {
                let path = message_file
                    .as_ref()
                    .map(|f| f.path().display().to_string());
                todo.push_str(&format!("pick {line}\n"));
                todo.push_str(&format!(
                    "exec git commit --amend -q -F '{}'\n",
                    path.unwrap_or_default().replace('\'', "'\\''")
                ));
            }
            _ => todo.push_str(&format!("pick {line}\n")),
        }
    }
    let mut todo_file = tempfile::NamedTempFile::new().map_err(|e| e.to_string())?;
    todo_file
        .write_all(todo.as_bytes())
        .map_err(|e| e.to_string())?;
    let editor = format!(
        "cp '{}'",
        todo_file
            .path()
            .display()
            .to_string()
            .replace('\'', "'\\''")
    );
    let mut args = vec!["rebase", "--interactive", "--autostash"];
    match &base {
        Ok(base) => args.push(base.trim()),
        Err(_) => args.push("--root"),
    }
    let result = run_with(top, &args, &[("GIT_SEQUENCE_EDITOR", &editor)]);
    if result.is_err() && rebasing(top) {
        run(top, &["rebase", "--abort"])?;
        return Err("Conflit : réécriture abandonnée, la branche n'a pas changé".into());
    }
    result?;
    Ok(match op {
        Rewrite::Reword(_) => "Message modifié",
        Rewrite::Drop => "Commit supprimé",
        Rewrite::Fixup => "Commit fondu dans le précédent",
    }
    .to_owned())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Plan {
    Pick,
    /// Fond le commit dans le précédent ; les deux messages sont gardés.
    Squash,
    /// Fond le commit dans le précédent ; seul le message du précédent est gardé.
    Fixup,
    Drop,
}

/// Les commits de `hash` à `HEAD`, du plus ancien au plus récent : ce qu'un rebase interactif
/// depuis ce commit rejouerait. Refusé s'ils sont déjà envoyés ou si une fusion s'y trouve.
pub fn plan_commits(top: &Path, hash: &str) -> Result<Vec<Commit>, String> {
    let hash = plain(hash)?;
    if crate::merge::merging(top) || rebasing(top) {
        return Err("une opération Git est déjà en cours".into());
    }
    let full = run(
        top,
        &["rev-parse", "--verify", &format!("{hash}^{{commit}}")],
    )?
    .trim()
    .to_owned();
    if run(top, &["merge-base", "--is-ancestor", &full, "HEAD"]).is_err() {
        return Err("ce commit n'est pas sur la branche courante".into());
    }
    if run(top, &["merge-base", "--is-ancestor", &full, "@{upstream}"]).is_ok() {
        return Err("ce commit est déjà envoyé : le réécrire obligerait à forcer l'envoi".into());
    }
    let range = match run(top, &["rev-parse", "--verify", &format!("{full}^")]) {
        Ok(base) => format!("{}..HEAD", base.trim()),
        Err(_) => "HEAD".to_owned(),
    };
    if !run(top, &["rev-list", "--merges", &range])?
        .trim()
        .is_empty()
    {
        return Err("des fusions sont dans la zone à réécrire".into());
    }
    let format = format!("--format={}", crate::git::FIELDS);
    let out = run(top, &["log", "--reverse", "--topo-order", &format, &range])?;
    Ok(out.lines().filter_map(crate::git::parse_commit).collect())
}

/// Rejoue la zone d'`plan_commits` dans l'ordre et avec les actions données (au premier conflit,
/// tout est abandonné). `steps` doit reprendre chaque commit une fois.
pub fn rebase_plan(top: &Path, first: &str, steps: &[(String, Plan)]) -> Result<String, String> {
    let expected = plan_commits(top, first)?;
    let mut given: Vec<&str> = steps.iter().map(|(h, _)| h.as_str()).collect();
    let mut wanted: Vec<&str> = expected.iter().map(|c| c.hash.as_str()).collect();
    given.sort_unstable();
    wanted.sort_unstable();
    if given != wanted {
        return Err("la liste ne correspond plus à l'historique : rouvrez-la".into());
    }
    let kept: Vec<_> = steps.iter().filter(|(_, p)| *p != Plan::Drop).collect();
    if matches!(kept.first(), Some((_, Plan::Squash | Plan::Fixup))) {
        return Err("le premier commit gardé ne peut pas être fondu dans un précédent".into());
    }
    let todo: String = steps
        .iter()
        .map(|(hash, plan)| {
            let verb = match plan {
                Plan::Pick => "pick",
                Plan::Squash => "squash",
                Plan::Fixup => "fixup",
                Plan::Drop => "drop",
            };
            format!("{verb} {hash}\n")
        })
        .collect();
    let mut todo_file = tempfile::NamedTempFile::new().map_err(|e| e.to_string())?;
    todo_file
        .write_all(todo.as_bytes())
        .map_err(|e| e.to_string())?;
    let editor = format!(
        "cp '{}'",
        todo_file
            .path()
            .display()
            .to_string()
            .replace('\'', "'\\''")
    );
    let base = run(top, &["rev-parse", "--verify", &format!("{first}^")]);
    let mut args = vec!["rebase", "--interactive", "--autostash"];
    match &base {
        Ok(base) => args.push(base.trim()),
        Err(_) => args.push("--root"),
    }
    let result = run_with(top, &args, &[("GIT_SEQUENCE_EDITOR", &editor)]);
    if result.is_err() && rebasing(top) {
        run(top, &["rebase", "--abort"])?;
        return Err("Conflit : réécriture abandonnée, la branche n'a pas changé".into());
    }
    result?;
    Ok("Historique réécrit".to_owned())
}

fn rebasing(top: &Path) -> bool {
    ["rebase-merge", "rebase-apply"].iter().any(|name| {
        run(top, &["rev-parse", "--git-path", name])
            .is_ok_and(|path| top.join(path.trim()).exists())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn repo() -> (tempfile::TempDir, std::path::PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let root = crate::platform::canonical(dir.path()).unwrap();
        for args in [
            &["init", "-q", "-b", "main"][..],
            &["config", "user.name", "essai"],
            &["config", "user.email", "essai@example.invalid"],
            &["config", "commit.gpgsign", "false"],
            &["config", "core.hooksPath", "/dev/null"],
        ] {
            run(&root, args).unwrap();
        }
        (dir, root)
    }

    fn commit(root: &Path, file: &str, text: &str, message: &str) {
        fs::write(root.join(file), text).unwrap();
        run(root, &["add", "-A"]).unwrap();
        run(root, &["commit", "-qm", message]).unwrap();
    }

    fn subjects(root: &Path) -> Vec<String> {
        run(root, &["log", "--format=%s"])
            .unwrap()
            .lines()
            .map(str::to_owned)
            .collect()
    }

    #[test]
    fn stashes_are_named_listed_applied_and_dropped() {
        let (_dir, root) = repo();
        commit(&root, "a", "1\n", "base");
        fs::write(root.join("a"), "2\n").unwrap();
        fs::write(root.join("nouveau"), "x\n").unwrap();
        stash_push(&root, "mon essai").unwrap();
        assert!(!root.join("nouveau").exists());
        let list = stashes(&root);
        assert_eq!(list.len(), 1);
        assert!(list[0].message.contains("mon essai"));
        assert!(stash_show(&root, 0).contains("+2"));
        stash_apply(&root, 0, false).unwrap();
        assert!(root.join("nouveau").exists());
        stash_drop(&root, 0).unwrap();
        assert!(stashes(&root).is_empty());
    }

    #[test]
    fn tags_and_branches_are_managed_and_refuse_options() {
        let (_dir, root) = repo();
        commit(&root, "a", "1\n", "base");
        create_tag(&root, "v1", "HEAD", "première").unwrap();
        assert_eq!(tags(&root)[0].name, "v1");
        assert!(create_tag(&root, "--force", "HEAD", "").is_err());
        delete_tag(&root, "v1").unwrap();
        assert!(tags(&root).is_empty());
        run(&root, &["branch", "autre"]).unwrap();
        rename_branch(&root, "autre", "neuve").unwrap();
        let states = branch_states(&root);
        assert!(states.contains(&("neuve".into(), false, true)));
        assert!(delete_branch(&root, "main", false).is_err());
        delete_branch(&root, "neuve", false).unwrap();
    }

    #[test]
    fn undo_reset_and_reflog_keep_the_work() {
        let (_dir, root) = repo();
        commit(&root, "a", "1\n", "un");
        commit(&root, "a", "2\n", "deux");
        undo_commit(&root).unwrap();
        assert_eq!(subjects(&root), ["un"]);
        assert_eq!(fs::read_to_string(root.join("a")).unwrap(), "2\n");
        run(&root, &["commit", "-qam", "deux"]).unwrap();
        reset(&root, "HEAD~1", Reset::Hard).unwrap();
        assert_eq!(fs::read_to_string(root.join("a")).unwrap(), "1\n");
        // Le commit « deux » reste atteignable par le reflog.
        let lost = reflog(&root, 10)
            .into_iter()
            .find(|e| e.action.starts_with("commit: deux"))
            .unwrap();
        reset(&root, &lost.hash, Reset::Hard).unwrap();
        assert_eq!(subjects(&root), ["deux", "un"]);
        assert!(undo_commit(&root).is_ok());
    }

    #[test]
    fn a_commit_is_reworded_dropped_or_folded_in_the_middle_of_the_history() {
        let (_dir, root) = repo();
        commit(&root, "a", "1\n", "un");
        commit(&root, "b", "2\n", "deux");
        commit(&root, "c", "3\n", "trois");
        commit(&root, "d", "4\n", "quatre");
        let hash = |n: &str| {
            run(&root, &["rev-parse", &format!("HEAD~{n}")])
                .unwrap()
                .trim()
                .to_owned()
        };
        rewrite(
            &root,
            &hash("2"),
            &Rewrite::Reword("deux bis\n\ndétail d'l'apostrophe".into()),
        )
        .unwrap();
        assert_eq!(subjects(&root), ["quatre", "trois", "deux bis", "un"]);
        rewrite(&root, &hash("1"), &Rewrite::Drop).unwrap();
        assert_eq!(subjects(&root), ["quatre", "deux bis", "un"]);
        assert!(!root.join("c").exists());
        rewrite(&root, &hash("1"), &Rewrite::Fixup).unwrap();
        assert_eq!(subjects(&root), ["quatre", "un"]);
        assert!(root.join("b").exists());
        // Une option n'est pas un commit.
        assert!(rewrite(&root, "--root", &Rewrite::Drop).is_err());
    }

    #[test]
    fn a_conflicting_rewrite_is_abandoned() {
        let (_dir, root) = repo();
        commit(&root, "a", "1\n", "un");
        commit(&root, "a", "2\n", "deux");
        commit(&root, "a", "3\n", "trois");
        let second = run(&root, &["rev-parse", "HEAD~1"])
            .unwrap()
            .trim()
            .to_owned();
        let error = rewrite(&root, &second, &Rewrite::Drop).unwrap_err();
        assert!(error.contains("Conflit"), "{error}");
        assert_eq!(subjects(&root), ["trois", "deux", "un"]);
        assert!(!rebasing(&root));
    }

    #[test]
    fn compare_and_bisect_find_the_difference() {
        let (_dir, root) = repo();
        commit(&root, "a", "ok\n", "bon");
        let good = run(&root, &["rev-parse", "HEAD"])
            .unwrap()
            .trim()
            .to_owned();
        run(&root, &["switch", "-qc", "autre"]).unwrap();
        commit(&root, "x", "x\n", "côté");
        run(&root, &["switch", "-q", "main"]).unwrap();
        commit(&root, "a", "ok2\n", "neutre");
        commit(&root, "a", "cassé\n", "casse");
        commit(&root, "b", "1\n", "après");
        let found = compare(&root, "autre").unwrap();
        let subjects: Vec<_> = found.iter().map(|(c, _)| c.subject.as_str()).collect();
        let mut sorted = subjects.clone();
        sorted.sort();
        assert_eq!(sorted, ["← après", "← casse", "← neutre", "→ côté"]);
        assert!(found.iter().any(|(_, patch)| patch.contains("+x")));
        assert!(
            file_against(&root.join("a"), "HEAD~2")
                .unwrap()
                .contains("cassé")
        );
        bisect_start(&root, "HEAD", &good).unwrap();
        // Au milieu : « neutre » ou « casse » ; on répond selon le contenu.
        let mut verdict = String::new();
        let mut trace = Vec::new();
        for _ in 0..4 {
            let content = fs::read_to_string(root.join("a")).unwrap();
            let bad = content == "cassé\n";
            verdict = bisect_mark(&root, if bad { "bad" } else { "good" }).unwrap();
            trace.push(format!(
                "{content:?} -> {} : {verdict}",
                if bad { "bad" } else { "good" }
            ));
            if verdict.starts_with("Premier commit") {
                break;
            }
        }
        assert!(verdict.contains("casse"), "{verdict}\n{}", trace.join("\n"));
        bisect_end(&root).unwrap();
        assert!(!bisecting(&root));
    }

    #[test]
    fn the_culprit_is_read_from_both_spellings_of_the_bisect_log() {
        let old = "# bad: [aaa] x\n# first bad commit: [626783eeb405151f43052a97956f0e4a0a3b1a68] casse\n";
        let new = "# bad: [aaa] x\n# first 'bad' commit: [626783eeb405151f43052a97956f0e4a0a3b1a68] casse\n";
        for log in [old, new] {
            assert_eq!(
                culprit(log),
                Some(("626783eeb405151f43052a97956f0e4a0a3b1a68", "casse")),
                "{log}"
            );
        }
        assert_eq!(culprit("# bad: [aaa] x\n# good: [bbb] y\n"), None);
    }

    #[test]
    fn remote_branches_worktrees_and_ignore_work_together() {
        let (_dir, root) = repo();
        commit(&root, "a", "1\n", "base");
        // Un « distant » local, avec une branche de plus.
        let remote = tempfile::tempdir().unwrap();
        let remote_path = crate::platform::canonical(remote.path()).unwrap();
        run(
            &root,
            &["clone", "-q", "--bare", ".", &remote_path.to_string_lossy()],
        )
        .unwrap();
        run(
            &root,
            &["remote", "add", "origin", &remote_path.to_string_lossy()],
        )
        .unwrap();
        run(&root, &["push", "-q", "origin", "main:autre"]).unwrap();
        run(&root, &["fetch", "-q", "origin"]).unwrap();
        assert_eq!(remote_branches(&root), ["origin/autre"]);
        track_branch(&root, "origin/autre").unwrap();
        assert!(remote_branches(&root).is_empty());
        run(&root, &["switch", "-q", "main"]).unwrap();
        let added = add_worktree(&root, "essai/un").unwrap();
        assert!(added.join("a").exists());
        let list = worktrees(&root);
        assert_eq!(list.len(), 2);
        assert!(list[0].main && list[1].branch == "essai/un");
        remove_worktree(&root, &added).unwrap();
        assert_eq!(worktrees(&root).len(), 1);
        fs::write(root.join("sortie[1].log"), "x").unwrap();
        ignore(&root, &root.join("sortie[1].log")).unwrap();
        assert!(
            run(&root, &["status", "--porcelain"])
                .unwrap()
                .lines()
                .all(|l| l.contains(".gitignore"))
        );
        assert!(
            ignore(&root, &root.join("sortie[1].log"))
                .unwrap()
                .contains("déjà")
        );
        assert!(ignore(&root, Path::new("/ailleurs/x")).is_err());
    }

    #[test]
    fn an_interactive_plan_reorders_squashes_and_drops() {
        let (_dir, root) = repo();
        commit(&root, "base", "0\n", "base");
        commit(&root, "a", "1\n", "un");
        commit(&root, "b", "2\n", "deux");
        commit(&root, "c", "3\n", "trois");
        commit(&root, "d", "4\n", "quatre");
        let hashes: Vec<String> = run(&root, &["rev-list", "--reverse", "HEAD~4..HEAD"])
            .unwrap()
            .lines()
            .map(str::to_owned)
            .collect();
        let listed = plan_commits(&root, &hashes[0]).unwrap();
        assert_eq!(
            listed
                .iter()
                .map(|c| c.subject.as_str())
                .collect::<Vec<_>>(),
            ["un", "deux", "trois", "quatre"]
        );
        // « quatre » passe devant, « trois » est supprimé, « deux » est fondu dans « un ».
        let steps = vec![
            (hashes[3].clone(), Plan::Pick),
            (hashes[0].clone(), Plan::Pick),
            (hashes[1].clone(), Plan::Fixup),
            (hashes[2].clone(), Plan::Drop),
        ];
        rebase_plan(&root, &hashes[0], &steps).unwrap();
        assert_eq!(subjects(&root), ["un", "quatre", "base"]);
        assert!(root.join("b").exists() && root.join("d").exists() && !root.join("c").exists());
        // Une liste qui ne reprend pas tous les commits, ou un début fondu, est refusé.
        let now = plan_commits(&root, "HEAD~1").unwrap();
        assert!(
            rebase_plan(
                &root,
                "HEAD~1",
                &[
                    (now[0].hash.clone(), Plan::Squash),
                    (now[1].hash.clone(), Plan::Pick)
                ]
            )
            .is_err()
        );
        assert!(rebase_plan(&root, "HEAD~1", &[(now[0].hash.clone(), Plan::Pick)]).is_err());
        assert!(plan_commits(&root, "--root").is_err());
    }

    /// L'envoi forcé et celui des étiquettes, contre un dépôt nu local.
    #[test]
    fn force_push_and_tag_push_reach_a_local_remote() {
        let dir = tempfile::tempdir().unwrap();
        let base = crate::platform::canonical(dir.path()).unwrap();
        let (remote, work) = (base.join("distant.git"), base.join("travail"));
        std::fs::create_dir_all(&work).unwrap();
        let git = |top: &Path, args: &[&str]| run(top, args).unwrap();
        git(
            &base,
            &["init", "-q", "--bare", "-b", "main", "distant.git"],
        );
        for args in [
            &["init", "-q", "-b", "main"][..],
            &["config", "user.name", "essai"],
            &["config", "user.email", "essai@example.invalid"],
            &["config", "commit.gpgsign", "false"],
            &["config", "core.hooksPath", "/dev/null"],
        ] {
            git(&work, args);
        }
        git(
            &work,
            &["remote", "add", "origin", remote.to_str().unwrap()],
        );
        for n in 1..=2 {
            std::fs::write(work.join("f.txt"), format!("{n}\n")).unwrap();
            git(&work, &["add", "."]);
            git(&work, &["commit", "-q", "-m", &format!("c{n}")]);
        }
        git(&work, &["push", "-q", "-u", "origin", "main"]);
        // L'historique est réécrit : un envoi simple serait refusé, le forcé passe.
        reword_last(&work);
        let exec = |task: Task| {
            let status = std::process::Command::new(&task.program)
                .args(&task.args)
                .current_dir(&work)
                .output()
                .unwrap();
            (
                status.status.success(),
                String::from_utf8_lossy(&status.stderr).into_owned(),
            )
        };
        let simple = std::process::Command::new("git")
            .args(["push"])
            .current_dir(&work)
            .output()
            .unwrap();
        assert!(!simple.status.success(), "un envoi simple doit être refusé");
        let (ok, log) = exec(force_push());
        assert!(ok, "{log}");
        assert_eq!(
            git(&remote, &["log", "-1", "--format=%s", "main"]).trim(),
            "c2 réécrit"
        );
        git(&work, &["tag", "v1"]);
        git(&work, &["tag", "v2"]);
        let (ok, log) = exec(push_tags(Some("v1")).unwrap());
        assert!(ok, "{log}");
        assert_eq!(git(&remote, &["tag"]).trim(), "v1");
        let (ok, log) = exec(push_tags(None).unwrap());
        assert!(ok, "{log}");
        assert_eq!(git(&remote, &["tag"]).trim(), "v1\nv2");
    }

    fn reword_last(top: &Path) {
        run(top, &["commit", "-q", "--amend", "-m", "c2 réécrit"]).unwrap();
    }

    #[test]
    fn a_file_comes_back_from_another_commit_and_only_that_file() {
        let dir = tempfile::tempdir().unwrap();
        let root = crate::platform::canonical(dir.path()).unwrap();
        let git = |args: &[&str]| {
            let out = std::process::Command::new("git")
                .args(args)
                .current_dir(&root)
                .output()
                .unwrap();
            assert!(out.status.success(), "{args:?}");
            String::from_utf8_lossy(&out.stdout).trim().to_owned()
        };
        git(&["init", "-q", "-b", "main"]);
        git(&["config", "user.name", "t"]);
        git(&["config", "user.email", "t@t.invalid"]);
        git(&["config", "commit.gpgsign", "false"]);
        std::fs::write(root.join("a.txt"), "un\n").unwrap();
        std::fs::write(root.join("b.txt"), "b1\n").unwrap();
        git(&["add", "."]);
        git(&["commit", "-q", "-m", "un"]);
        let first = git(&["rev-parse", "HEAD"]);
        std::fs::write(root.join("a.txt"), "deux\n").unwrap();
        std::fs::write(root.join("b.txt"), "b2\n").unwrap();
        std::fs::write(root.join("c.txt"), "neuf\n").unwrap();
        git(&["add", "."]);
        git(&["commit", "-q", "-m", "deux"]);
        restore_file_from(&root.join("a.txt"), &first).unwrap();
        assert_eq!(std::fs::read_to_string(root.join("a.txt")).unwrap(), "un\n");
        assert_eq!(std::fs::read_to_string(root.join("b.txt")).unwrap(), "b2\n");
        assert!(git(&["status", "--short"]).contains("M  a.txt"));
        let error = restore_file_from(&root.join("c.txt"), &first).unwrap_err();
        assert!(error.contains("n'existe pas"), "{error}");
        assert_eq!(
            std::fs::read_to_string(root.join("c.txt")).unwrap(),
            "neuf\n"
        );
    }
}

//! Fusion, mise de côté et résolution des conflits.

use std::path::Path;

/// Lance `git` et rend sa première ligne utile, ou son message d'erreur.
fn run(root: &Path, args: &[&str]) -> Result<String, String> {
    let output = crate::platform::command("git")
        .arg("-C")
        .arg(root)
        .args(args)
        .env("GIT_EDITOR", "true")
        .output()
        .map_err(|e| e.to_string())?;
    let text = [output.stdout, output.stderr].concat();
    let text = String::from_utf8_lossy(&text).trim().to_owned();
    match output.status.success() {
        true => Ok(text.lines().next().unwrap_or_default().to_owned()),
        false => Err(text),
    }
}

/// Fusionne `branch` dans la branche courante. En cas de conflit, la fusion reste à terminer.
pub fn merge(root: &Path, branch: &str) -> Result<String, String> {
    if branch.starts_with('-') {
        return Err("un nom de branche ne commence pas par « - »".into());
    }
    run(root, &["merge", "--no-edit", branch])
}

pub fn merging(root: &Path) -> bool {
    run(root, &["rev-parse", "--verify", "-q", "MERGE_HEAD"]).is_ok()
}

pub fn abort_merge(root: &Path) -> Result<String, String> {
    run(root, &["merge", "--abort"])
}

/// Met de côté le travail non validé, fichiers nouveaux compris.
pub fn stash(root: &Path) -> Result<String, String> {
    run(root, &["stash", "push", "--include-untracked"])
}

/// Reprend la dernière mise de côté ; elle reste dans la pile si elle entre en conflit.
pub fn unstash(root: &Path) -> Result<String, String> {
    run(root, &["stash", "pop"])
}

fn rebasing(root: &Path) -> bool {
    ["rebase-merge", "rebase-apply"].iter().any(|name| {
        run(root, &["rev-parse", "--git-path", name])
            .is_ok_and(|path| root.join(path.trim()).exists())
    })
}

/// Rejoue la branche courante sur `onto`. Au premier conflit, tout est abandonné : la branche
/// revient à son état d'avant.
pub fn rebase(root: &Path, onto: &str) -> Result<String, String> {
    if onto.starts_with('-') {
        return Err("nom de branche invalide".into());
    }
    if rebasing(root) || merging(root) {
        return Err("une opération Git est déjà en cours".into());
    }
    let result = run(root, &["rebase", onto]);
    if result.is_err() && rebasing(root) {
        run(root, &["rebase", "--abort"])?;
        return Err("Conflit : rebase abandonné, la branche n'a pas changé".into());
    }
    result.map(|_| format!("Branche rejouée sur {onto}"))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Keep {
    Ours,
    Theirs,
    Both,
}

/// La ligne est une marque de conflit de Git : les sept caractères, puis le nom du côté ou la fin de ligne. Un
/// soulignement de titre (`=========` en Markdown ou en reStructuredText) n'en est pas une.
fn is_mark(line: &str, mark: &str) -> bool {
    let Some(rest) = line.strip_prefix(mark) else {
        return false;
    };
    let end = rest.trim_end_matches(['\r', '\n']);
    end.is_empty() || (mark != "=======" && rest.starts_with(' '))
}

/// Résout le bloc de conflit qui contient la ligne `line` (à partir de 0), sinon le premier après.
///
/// `None` s'il n'y a pas de bloc complet à résoudre.
pub fn resolve(text: &str, line: usize, keep: Keep) -> Option<String> {
    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    let starts = |i: usize, mark: &str| is_mark(lines[i], mark);
    let mut from = 0;
    let (start, middle, base, end) = loop {
        let start = (from..lines.len()).find(|&i| starts(i, "<<<<<<<"))?;
        let middle = (start..lines.len()).find(|&i| starts(i, "======="))?;
        let end = (middle..lines.len()).find(|&i| starts(i, ">>>>>>>"))?;
        if end >= line {
            // Le style « diff3 » montre aussi l'ancêtre, entre les deux côtés.
            let base = (start..middle).find(|&i| starts(i, "|||||||"));
            break (start, middle, base, end);
        }
        from = end + 1;
    };
    let ours = lines[start + 1..base.unwrap_or(middle)].concat();
    let theirs = lines[middle + 1..end].concat();
    let kept = match keep {
        Keep::Ours => ours,
        Keep::Theirs => theirs,
        Keep::Both => ours + &theirs,
    };
    Some(lines[..start].concat() + &kept + &lines[end + 1..].concat())
}

/// Le texte contient un bloc de conflit.
pub fn has_conflict(text: &str) -> bool {
    // Demandé à chaque dessin : le cas courant s'arrête à la première recherche.
    text.contains("<<<<<<<") && resolve(text, 0, Keep::Ours).is_some()
}

// — Opérations en cours, conflits et résolution bloc par bloc —

/// Sortie complète de `git` (stdout puis stderr), succès ou échec.
fn run_full(root: &Path, args: &[&str]) -> Result<String, String> {
    let output = crate::platform::command("git")
        .arg("-C")
        .arg(root)
        .args(args)
        .env("GIT_EDITOR", "true")
        .output()
        .map_err(|e| e.to_string())?;
    let text = String::from_utf8_lossy(&[output.stdout, output.stderr].concat())
        .trim()
        .to_owned();
    if output.status.success() {
        Ok(text)
    } else {
        Err(text)
    }
}

/// Ce qui est en cours et attend d'être terminé.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Operation {
    Merge {
        branch: String,
    },
    Rebase {
        step: usize,
        total: usize,
        onto: String,
        subject: String,
    },
    CherryPick,
    Revert,
}

impl Operation {
    pub fn title(&self) -> String {
        match self {
            Operation::Merge { branch } => format!("Fusion de {branch}"),
            Operation::Rebase {
                step, total, onto, ..
            } => {
                format!("Rebase sur {onto} — commit {step} sur {total}")
            }
            Operation::CherryPick => "Cherry-pick en cours".into(),
            Operation::Revert => "Annulation d'un commit en cours".into(),
        }
    }
}

fn git_file(root: &Path, name: &str) -> Option<std::path::PathBuf> {
    let path = run(root, &["rev-parse", "--git-path", name]).ok()?;
    Some(root.join(path.trim()))
}

fn read_git_file(root: &Path, name: &str) -> Option<String> {
    std::fs::read_to_string(git_file(root, name)?)
        .ok()
        .map(|t| t.trim().to_owned())
}

fn branch_name(root: &Path, rev: &str) -> String {
    let named = run(
        root,
        &[
            "name-rev",
            "--name-only",
            "--no-undefined",
            "--refs=refs/heads/*",
            rev,
        ],
    )
    .ok()
    .or_else(|| run(root, &["name-rev", "--name-only", "--no-undefined", rev]).ok())
    .unwrap_or_else(|| rev.chars().take(8).collect());
    named
        .split(['~', '^'])
        .next()
        .unwrap_or(&named)
        .trim_start_matches("remotes/")
        .to_owned()
}

pub fn operation(root: &Path) -> Option<Operation> {
    if let Some(dir) = ["rebase-merge", "rebase-apply"]
        .into_iter()
        .find(|name| git_file(root, name).is_some_and(|p| p.exists()))
    {
        let number = |name: &str| {
            read_git_file(root, &format!("{dir}/{name}")).and_then(|t| t.parse::<usize>().ok())
        };
        let (step, total) = if dir == "rebase-merge" {
            (number("msgnum"), number("end"))
        } else {
            (number("next"), number("last"))
        };
        let onto = read_git_file(root, &format!("{dir}/onto"))
            .map(|hash| branch_name(root, &hash))
            .unwrap_or_default();
        let subject = run(root, &["log", "-1", "--format=%s", "REBASE_HEAD"]).unwrap_or_default();
        return Some(Operation::Rebase {
            step: step.unwrap_or(1),
            total: total.unwrap_or(1),
            onto,
            subject,
        });
    }
    if merging(root) {
        let message = read_git_file(root, "MERGE_MSG").unwrap_or_default();
        let branch = message
            .lines()
            .next()
            .and_then(|l| l.split('\'').nth(1))
            .map(str::to_owned)
            .unwrap_or_else(|| branch_name(root, "MERGE_HEAD"));
        return Some(Operation::Merge { branch });
    }
    if run(root, &["rev-parse", "--verify", "-q", "CHERRY_PICK_HEAD"]).is_ok() {
        return Some(Operation::CherryPick);
    }
    if run(root, &["rev-parse", "--verify", "-q", "REVERT_HEAD"]).is_ok() {
        return Some(Operation::Revert);
    }
    None
}

/// Les noms des deux côtés d'un conflit : (le nôtre, le leur), tels qu'on les montre.
pub fn sides(root: &Path) -> (String, String) {
    let current = run(root, &["branch", "--show-current"]).unwrap_or_default();
    match operation(root) {
        Some(Operation::Merge { branch }) => (current, branch),
        // Pendant un rebase, Git inverse les rôles : « nôtre » est la branche d'accueil.
        Some(Operation::Rebase { onto, subject, .. }) => {
            (onto, format!("votre commit « {subject} »"))
        }
        Some(Operation::CherryPick) => (current, "le commit repris".into()),
        Some(Operation::Revert) => (current, "l'annulation".into()),
        None => ("nôtre".into(), "leur".into()),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConflictKind {
    /// Modifié des deux côtés : on peut résoudre bloc par bloc.
    Both,
    /// Ajouté des deux côtés.
    BothAdded,
    /// Supprimé chez nous, modifié chez eux.
    DeletedByUs,
    /// Modifié chez nous, supprimé chez eux.
    DeletedByThem,
    AddedByUs,
    AddedByThem,
    BothDeleted,
}

impl ConflictKind {
    /// Les deux côtés ont une version du fichier : le texte comporte des blocs.
    pub fn has_blocks(self) -> bool {
        matches!(self, ConflictKind::Both | ConflictKind::BothAdded)
    }

    pub fn describe(self) -> &'static str {
        match self {
            ConflictKind::Both => "modifié des deux côtés",
            ConflictKind::BothAdded => "ajouté des deux côtés",
            ConflictKind::DeletedByUs => "supprimé chez nous, modifié chez eux",
            ConflictKind::DeletedByThem => "modifié chez nous, supprimé chez eux",
            ConflictKind::AddedByUs => "ajouté chez nous",
            ConflictKind::AddedByThem => "ajouté chez eux",
            ConflictKind::BothDeleted => "supprimé des deux côtés",
        }
    }
}

/// Les fichiers qui attendent encore une résolution.
pub fn conflicts(root: &Path) -> Vec<(String, ConflictKind)> {
    let Ok(output) = crate::platform::command("git")
        .arg("-C")
        .arg(root)
        .args(["status", "--porcelain=v1", "-z", "--untracked-files=no"])
        .output()
    else {
        return Vec::new();
    };
    let text = String::from_utf8_lossy(&output.stdout);
    text.split('\0')
        .filter_map(|entry| {
            let (code, path) = (entry.get(..2)?, entry.get(3..)?);
            let kind = match code {
                "UU" => ConflictKind::Both,
                "AA" => ConflictKind::BothAdded,
                "DU" => ConflictKind::DeletedByUs,
                "UD" => ConflictKind::DeletedByThem,
                "AU" => ConflictKind::AddedByUs,
                "UA" => ConflictKind::AddedByThem,
                "DD" => ConflictKind::BothDeleted,
                _ => return None,
            };
            Some((path.to_owned(), kind))
        })
        .collect()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    Done(String),
    /// L'opération s'est arrêtée sur des conflits à résoudre.
    Conflicts,
}

fn outcome(root: &Path, result: Result<String, String>, done: &str) -> Result<Outcome, String> {
    match result {
        Ok(_) => Ok(Outcome::Done(done.to_owned())),
        Err(_) if operation(root).is_some() && !conflicts(root).is_empty() => {
            Ok(Outcome::Conflicts)
        }
        Err(error) => Err(error.lines().last().unwrap_or_default().to_owned()),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MergeMode {
    /// Avance rapide quand c'est possible, commit de fusion sinon.
    Auto,
    /// Toujours un commit de fusion.
    Commit,
    /// Refuse s'il faut un commit de fusion.
    FastForwardOnly,
    /// Tous les changements en un seul commit, à écrire soi-même.
    Squash,
}

/// Fusionne `branch` ; les conflits restent à résoudre (voir [`operation`] et [`conflicts`]).
pub fn merge_with(root: &Path, branch: &str, mode: MergeMode) -> Result<Outcome, String> {
    if branch.starts_with('-') {
        return Err("un nom de branche ne commence pas par « - »".into());
    }
    if operation(root).is_some() {
        return Err("une opération Git est déjà en cours".into());
    }
    let flag = match mode {
        MergeMode::Auto => None,
        MergeMode::Commit => Some("--no-ff"),
        MergeMode::FastForwardOnly => Some("--ff-only"),
        MergeMode::Squash => Some("--squash"),
    };
    let mut args = vec!["merge"];
    args.extend(flag);
    args.extend(["--no-edit", branch]);
    let done = match mode {
        MergeMode::Squash => "Changements repris dans l'index : écrivez le commit",
        _ => "Fusion terminée",
    };
    let result = run_full(root, &args);
    outcome(root, result, done)
}

/// Rejoue la branche courante sur `onto` ; les conflits restent à résoudre, commit par commit.
pub fn start_rebase(root: &Path, onto: &str) -> Result<Outcome, String> {
    if onto.starts_with('-') {
        return Err("nom de branche invalide".into());
    }
    if operation(root).is_some() {
        return Err("une opération Git est déjà en cours".into());
    }
    let result = run_full(root, &["rebase", "--autostash", onto]);
    outcome(root, result, &format!("Branche rejouée sur {onto}"))
}

/// Termine l'étape en cours, une fois tous les conflits résolus, puis passe à la suivante.
pub fn continue_operation(root: &Path) -> Result<Outcome, String> {
    if !conflicts(root).is_empty() {
        return Err("il reste des fichiers en conflit".into());
    }
    let (args, done): (&[&str], &str) = match operation(root).ok_or("rien n'est en cours")? {
        Operation::Merge { .. } => (&["commit", "--no-edit"], "Fusion terminée"),
        Operation::Rebase { .. } => (&["rebase", "--continue"], "Rebase terminé"),
        Operation::CherryPick => (&["cherry-pick", "--continue"], "Cherry-pick terminé"),
        Operation::Revert => (&["revert", "--continue"], "Annulation terminée"),
    };
    let result = run_full(root, args);
    outcome(root, result, done)
}

/// Passe le commit en cours (rebase, cherry-pick).
pub fn skip_operation(root: &Path) -> Result<Outcome, String> {
    let (args, done): (&[&str], &str) = match operation(root).ok_or("rien n'est en cours")? {
        Operation::Rebase { .. } => (&["rebase", "--skip"], "Rebase terminé"),
        Operation::CherryPick => (&["cherry-pick", "--skip"], "Cherry-pick terminé"),
        _ => return Err("ce commit ne peut pas être passé".into()),
    };
    let result = run_full(root, args);
    outcome(root, result, done)
}

/// Abandonne l'opération : la branche revient à son état d'avant.
pub fn abort_operation(root: &Path) -> Result<String, String> {
    let (args, done): (&[&str], &str) = match operation(root).ok_or("rien n'est en cours")? {
        Operation::Merge { .. } => (&["merge", "--abort"], "Fusion abandonnée"),
        Operation::Rebase { .. } => (&["rebase", "--abort"], "Rebase abandonné"),
        Operation::CherryPick => (&["cherry-pick", "--abort"], "Cherry-pick abandonné"),
        Operation::Revert => (&["revert", "--abort"], "Annulation abandonnée"),
    };
    run_full(root, args).map(|_| done.to_owned())
}

/// Ce que donnerait une fusion (ou un rebase) de `branch`, sans rien toucher.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Preview {
    /// Commits que `branch` apporte.
    pub incoming: usize,
    /// Commits de la branche courante que `branch` n'a pas.
    pub outgoing: usize,
    pub fast_forward: bool,
    pub up_to_date: bool,
    /// Fichiers qui entreraient en conflit.
    pub conflicts: Vec<String>,
}

pub fn preview(root: &Path, branch: &str) -> Result<Preview, String> {
    if branch.starts_with('-') {
        return Err("nom de branche invalide".into());
    }
    let count = |range: String| {
        run(root, &["rev-list", "--count", &range])
            .ok()
            .and_then(|n| n.trim().parse::<usize>().ok())
            .unwrap_or(0)
    };
    let incoming = count(format!("HEAD..{branch}"));
    let outgoing = count(format!("{branch}..HEAD"));
    let mut conflicts = Vec::new();
    if incoming > 0 && outgoing > 0 {
        // Sans `--write-tree` (Git < 2.38) la simulation n'existe pas : on n'annonce rien.
        let output = crate::platform::command("git")
            .arg("-C")
            .arg(root)
            .args([
                "merge-tree",
                "--write-tree",
                "--name-only",
                "--no-messages",
                "HEAD",
                branch,
            ])
            .output()
            .map_err(|e| e.to_string())?;
        if output.status.code() == Some(1) {
            let text = String::from_utf8_lossy(&output.stdout);
            for name in text.lines().skip(1).take_while(|l| !l.is_empty()) {
                if !conflicts.iter().any(|c| c == name) {
                    conflicts.push(name.to_owned());
                }
            }
        }
    }
    Ok(Preview {
        incoming,
        outgoing,
        fast_forward: incoming > 0 && outgoing == 0,
        up_to_date: incoming == 0,
        conflicts,
    })
}

/// Un morceau d'un fichier en conflit : du texte sûr, ou un bloc à trancher.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Segment {
    Text(String),
    Conflict(Block),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Block {
    pub ours: String,
    pub theirs: String,
    /// La version d'origine, si Git l'a donnée (style « diff3 »).
    pub base: Option<String>,
    /// Le bloc tel qu'il était dans le fichier, marques comprises.
    pub raw: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Choice {
    Ours,
    Theirs,
    OursThenTheirs,
    TheirsThenOurs,
}

/// Découpe un fichier en texte sûr et blocs de conflit.
pub fn parse(text: &str) -> Vec<Segment> {
    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    let starts = |i: usize, mark: &str| is_mark(lines[i], mark);
    let mut segments = Vec::new();
    let (mut from, mut pos) = (0, 0);
    while pos < lines.len() {
        let block = (pos..lines.len())
            .find(|&i| starts(i, "<<<<<<<"))
            .and_then(|start| {
                let middle = (start..lines.len()).find(|&i| starts(i, "======="))?;
                let end = (middle..lines.len()).find(|&i| starts(i, ">>>>>>>"))?;
                Some((start, middle, end))
            });
        let Some((start, middle, end)) = block else {
            break;
        };
        let base = (start..middle).find(|&i| starts(i, "|||||||"));
        if start > from {
            segments.push(Segment::Text(lines[from..start].concat()));
        }
        segments.push(Segment::Conflict(Block {
            ours: lines[start + 1..base.unwrap_or(middle)].concat(),
            theirs: lines[middle + 1..end].concat(),
            base: base.map(|b| lines[b + 1..middle].concat()),
            raw: lines[start..=end].concat(),
        }));
        from = end + 1;
        pos = end + 1;
    }
    if from < lines.len() {
        segments.push(Segment::Text(lines[from..].concat()));
    }
    segments
}

/// Le résultat : les blocs tranchés sont remplacés, les autres gardent leurs marques.
pub fn assemble(segments: &[Segment], choices: &[Option<Choice>]) -> String {
    assemble_custom(segments, choices, &[])
}

/// Comme [`assemble`], avec pour certains blocs un texte écrit à la main qui prend la place du choix.
pub fn assemble_custom(
    segments: &[Segment],
    choices: &[Option<Choice>],
    custom: &[Option<String>],
) -> String {
    let mut index = 0;
    let mut out = String::new();
    for segment in segments {
        match segment {
            Segment::Text(text) => out.push_str(text),
            Segment::Conflict(block) => {
                let choice = choices.get(index).copied().flatten();
                let written = custom.get(index).and_then(Option::as_deref);
                index += 1;
                if let Some(text) = written {
                    out.push_str(text);
                    continue;
                }
                match choice {
                    None => out.push_str(&block.raw),
                    Some(Choice::Ours) => out.push_str(&block.ours),
                    Some(Choice::Theirs) => out.push_str(&block.theirs),
                    Some(Choice::OursThenTheirs) => {
                        out.push_str(&block.ours);
                        out.push_str(&block.theirs);
                    }
                    Some(Choice::TheirsThenOurs) => {
                        out.push_str(&block.theirs);
                        out.push_str(&block.ours);
                    }
                }
            }
        }
    }
    out
}

fn inside(path: &str) -> Result<(), String> {
    let p = Path::new(path);
    if p.is_absolute()
        || p.components()
            .any(|c| matches!(c, std::path::Component::ParentDir))
    {
        return Err("chemin invalide".into());
    }
    Ok(())
}

/// Le fichier tel qu'il est sur le disque, pour le découper en blocs.
pub fn read_conflict(root: &Path, path: &str) -> Result<String, String> {
    inside(path)?;
    std::fs::read_to_string(root.join(path)).map_err(|e| e.to_string())
}

/// Écrit le fichier résolu et le marque comme résolu.
pub fn mark_resolved(root: &Path, path: &str, content: &str) -> Result<(), String> {
    inside(path)?;
    if has_conflict(content) {
        return Err("des marques de conflit restent dans le fichier".into());
    }
    std::fs::write(root.join(path), content).map_err(|e| e.to_string())?;
    run(root, &["add", "--", path]).map(|_| ())
}

/// Prend toute la version d'un côté (fichier entier).
pub fn take_side(root: &Path, path: &str, side: Keep) -> Result<(), String> {
    inside(path)?;
    let flag = match side {
        Keep::Ours => "--ours",
        Keep::Theirs => "--theirs",
        Keep::Both => return Err("choisissez un seul côté".into()),
    };
    run(root, &["checkout", flag, "--", path])?;
    run(root, &["add", "--", path]).map(|_| ())
}

/// Résout un conflit « supprimé d'un côté » en supprimant le fichier.
pub fn delete_file(root: &Path, path: &str) -> Result<(), String> {
    inside(path)?;
    run(root, &["rm", "-q", "--", path]).map(|_| ())
}

/// Le côté qui a encore le fichier, pour un conflit « supprimé d'un côté ».
pub fn surviving_side(kind: ConflictKind) -> Option<Keep> {
    match kind {
        ConflictKind::DeletedByUs | ConflictKind::AddedByThem => Some(Keep::Theirs),
        ConflictKind::DeletedByThem | ConflictKind::AddedByUs => Some(Keep::Ours),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    const TEXT: &str = "a\n<<<<<<< HEAD\nnous\n||||||| base\nvieux\n=======\neux\n>>>>>>> autre\nb\n<<<<<<< HEAD\n1\n=======\n2\n>>>>>>> autre\n";

    #[test]
    fn one_block_is_resolved_at_a_time() {
        let first = resolve(TEXT, 0, Keep::Both).unwrap();
        assert!(first.starts_with("a\nnous\neux\nb\n<<<<<<<"));
        let second = resolve(TEXT, 10, Keep::Theirs).unwrap();
        assert!(second.ends_with("b\n2\n") && second.contains("vieux"));
        assert!(!has_conflict("=======\n"));
    }

    #[test]
    fn title_underlines_are_not_conflict_marks() {
        // Un titre souligné de « = » (Markdown, reStructuredText) dans un côté ne coupe pas le bloc.
        let text =
            "<<<<<<< HEAD\r\nTitre\r\n=========\r\nnous\r\n=======\r\neux\r\n>>>>>>> autre\r\n";
        let segments = parse(text);
        let [Segment::Conflict(block)] = segments.as_slice() else {
            panic!("un seul bloc attendu : {segments:?}");
        };
        assert_eq!(block.ours, "Titre\r\n=========\r\nnous\r\n");
        assert_eq!(block.theirs, "eux\r\n");
        assert_eq!(
            resolve(text, 0, Keep::Ours).unwrap(),
            "Titre\r\n=========\r\nnous\r\n"
        );
        // Un fichier qui n'a que des soulignements et des flèches n'est pas en conflit.
        let doc = "Titre\n=========\n<<<<<<<<< pas une marque\n=======x\n>>>>>>>>\n";
        assert!(!has_conflict(doc));
        assert_eq!(parse(doc), [Segment::Text(doc.into())]);
    }

    #[test]
    fn a_conflicting_merge_stays_open_until_aborted() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let file = root.join("a");
        let commit = |text: &str| {
            fs::write(&file, text).unwrap();
            run(root, &["add", "a"]).unwrap();
            run(root, &["commit", "-q", "-m", text]).unwrap();
        };
        for args in [
            &["init", "-q", "-b", "main"][..],
            &["config", "user.name", "essai"],
            &["config", "user.email", "essai@example.invalid"],
            &["config", "commit.gpgsign", "false"],
            &["config", "core.hooksPath", "/dev/null"],
        ] {
            run(root, args).unwrap();
        }
        commit("base\n");
        run(root, &["switch", "-q", "-c", "autre"]).unwrap();
        commit("eux\n");
        run(root, &["switch", "-q", "main"]).unwrap();
        commit("nous\n");
        assert!(merge(root, "autre").is_err());
        assert!(merging(root));
        assert!(has_conflict(&fs::read_to_string(&file).unwrap()));
        let status = crate::git::status(root).unwrap();
        assert!(
            status
                .changes
                .values()
                .any(|c| *c == crate::git::Change::Conflict)
        );
        abort_merge(root).unwrap();
        assert!(!merging(root));

        // Garder notre côté ne change aucun fichier : la fusion doit pouvoir se conclure.
        assert!(merge(root, "autre").is_err());
        fs::write(&file, "nous\n").unwrap();
        run(root, &["add", "a"]).unwrap();
        assert!(crate::git::changed_files(root).unwrap().1.is_empty());
        crate::git::commit(root, &[], "fusion").unwrap();
        assert!(!merging(root));
        fs::write(&file, "de côté\n").unwrap();
        stash(root).unwrap();
        assert_eq!(fs::read_to_string(&file).unwrap(), "nous\n");
        unstash(root).unwrap();
        assert_eq!(fs::read_to_string(&file).unwrap(), "de côté\n");
    }

    #[test]
    fn a_conflicting_rebase_leaves_the_branch_untouched() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let git = |args: &[&str]| {
            run(root, args).unwrap();
        };
        let write = |name: &str, text: &str| std::fs::write(root.join(name), text).unwrap();
        git(&["init", "-q", "-b", "main"]);
        git(&["config", "user.name", "t"]);
        git(&["config", "user.email", "t@t"]);
        git(&["config", "commit.gpgsign", "false"]);
        write("a", "base\n");
        git(&["add", "a"]);
        git(&["commit", "-qm", "base"]);
        git(&["switch", "-qc", "autre"]);
        write("a", "autre\n");
        git(&["commit", "-qam", "autre"]);
        git(&["switch", "-q", "main"]);
        write("a", "main\n");
        git(&["commit", "-qam", "main"]);
        let head = run(root, &["rev-parse", "HEAD"]).unwrap();
        assert!(rebase(root, "autre").is_err());
        assert_eq!(run(root, &["rev-parse", "HEAD"]).unwrap(), head);
        assert!(!rebasing(root));
        assert!(rebase(root, "main").is_ok());
    }
}

#[cfg(test)]
mod flow_tests {
    use super::*;
    use std::fs;

    fn repo() -> (tempfile::TempDir, std::path::PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let root = crate::platform::canonical(dir.path()).unwrap();
        for args in [
            &["init", "-q", "-b", "main"][..],
            &["config", "user.name", "t"],
            &["config", "user.email", "t@t.invalid"],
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

    #[test]
    fn blocks_are_parsed_chosen_and_reassembled() {
        let text = "début\n<<<<<<< HEAD\nnous\n||||||| base\nvieux\n=======\neux\n>>>>>>> autre\nmilieu\n<<<<<<< HEAD\n1\n=======\n2\n>>>>>>> autre\nfin\n";
        let segments = parse(text);
        assert_eq!(segments.len(), 5);
        let Segment::Conflict(first) = &segments[1] else {
            panic!()
        };
        assert_eq!(
            (first.ours.as_str(), first.theirs.as_str()),
            ("nous\n", "eux\n")
        );
        assert_eq!(first.base.as_deref(), Some("vieux\n"));
        // Rien de tranché : le fichier est restitué à l'identique.
        assert_eq!(assemble(&segments, &[None, None]), text);
        let both = assemble(
            &segments,
            &[Some(Choice::TheirsThenOurs), Some(Choice::Ours)],
        );
        assert_eq!(both, "début\neux\nnous\nmilieu\n1\nfin\n");
        assert!(!has_conflict(&both));
        let written = assemble_custom(
            &segments,
            &[None, None],
            &[Some("à la main\n".into()), None],
        );
        assert!(
            written.contains("milieu\nà la main\n")
                || written.starts_with("début\nà la main\nmilieu\n")
        );
        assert!(
            written.contains("<<<<<<< HEAD\n1\n"),
            "le second bloc garde ses marques"
        );
        // Des marques sans fin ne sont pas un bloc.
        assert_eq!(
            parse("a\n<<<<<<< x\nb\n"),
            vec![Segment::Text("a\n<<<<<<< x\nb\n".into())]
        );
    }

    #[test]
    fn a_rebase_stops_on_each_conflict_and_continues_step_by_step() {
        let (_dir, root) = repo();
        commit(&root, "a", "1\n2\n3\n", "base");
        run(&root, &["switch", "-qc", "fonction"]).unwrap();
        commit(&root, "a", "un\n2\n3\n", "premier");
        commit(&root, "a", "un\n2\ntrois\n", "second");
        run(&root, &["switch", "-q", "main"]).unwrap();
        commit(&root, "a", "ONE\n2\n3\n", "main change");
        run(&root, &["switch", "-q", "fonction"]).unwrap();

        let preview = preview(&root, "main").unwrap();
        assert_eq!((preview.incoming, preview.outgoing), (1, 2));
        assert_eq!(preview.conflicts, ["a"]);

        assert_eq!(start_rebase(&root, "main").unwrap(), Outcome::Conflicts);
        let Some(Operation::Rebase {
            step,
            total,
            onto,
            subject,
        }) = operation(&root)
        else {
            panic!("rebase attendu")
        };
        assert_eq!(
            (step, total, onto.as_str(), subject.as_str()),
            (1, 2, "main", "premier")
        );
        assert_eq!(sides(&root).0, "main");
        assert_eq!(conflicts(&root), [("a".to_owned(), ConflictKind::Both)]);
        assert!(continue_operation(&root).is_err());

        let segments = parse(&read_conflict(&root, "a").unwrap());
        let resolved = assemble(&segments, &[Some(Choice::Theirs)]);
        mark_resolved(&root, "a", &resolved).unwrap();
        // Le second commit retouche la même zone du fichier : il peut aussi entrer en conflit.
        let next = continue_operation(&root).unwrap();
        if next == Outcome::Conflicts {
            let text = read_conflict(&root, "a").unwrap();
            let segments = parse(&text);
            mark_resolved(&root, "a", &assemble(&segments, &[Some(Choice::Theirs); 3])).unwrap();
            assert!(matches!(
                continue_operation(&root).unwrap(),
                Outcome::Done(_)
            ));
        }
        assert!(operation(&root).is_none());
        assert_eq!(
            run(&root, &["rev-list", "--count", "main..HEAD"]).unwrap(),
            "2"
        );

        // Abandonner remet la branche comme avant.
        run(&root, &["reset", "-q", "--hard", "ORIG_HEAD"]).unwrap();
        let before = run(&root, &["rev-parse", "HEAD"]).unwrap();
        assert_eq!(start_rebase(&root, "main").unwrap(), Outcome::Conflicts);
        abort_operation(&root).unwrap();
        assert_eq!(run(&root, &["rev-parse", "HEAD"]).unwrap(), before);
        assert!(operation(&root).is_none());
    }

    #[test]
    fn a_merge_is_previewed_resolved_and_a_deleted_file_is_decided() {
        let (_dir, root) = repo();
        commit(&root, "a", "base\n", "base");
        commit(&root, "b", "b\n", "b");
        run(&root, &["switch", "-qc", "autre"]).unwrap();
        commit(&root, "a", "eux\n", "eux");
        fs::remove_file(root.join("b")).unwrap();
        run(&root, &["add", "-A"]).unwrap();
        run(&root, &["commit", "-qm", "sans b"]).unwrap();
        run(&root, &["switch", "-q", "main"]).unwrap();
        commit(&root, "a", "nous\n", "nous");
        commit(&root, "b", "b modifié\n", "b change");

        let preview = preview(&root, "autre").unwrap();
        assert_eq!(preview.conflicts.len(), 2);
        assert!(merge_with(&root, "autre", MergeMode::FastForwardOnly).is_err());
        assert_eq!(
            merge_with(&root, "autre", MergeMode::Commit).unwrap(),
            Outcome::Conflicts
        );
        assert_eq!(
            operation(&root),
            Some(Operation::Merge {
                branch: "autre".into()
            })
        );
        let list = conflicts(&root);
        assert!(list.contains(&("a".into(), ConflictKind::Both)));
        assert!(list.contains(&("b".into(), ConflictKind::DeletedByThem)));
        assert_eq!(
            surviving_side(ConflictKind::DeletedByThem),
            Some(Keep::Ours)
        );
        take_side(&root, "a", Keep::Theirs).unwrap();
        assert_eq!(fs::read_to_string(root.join("a")).unwrap(), "eux\n");
        delete_file(&root, "b").unwrap();
        assert!(!root.join("b").exists());
        assert!(mark_resolved(&root, "a", "<<<<<<< x\n=======\n>>>>>>> y\n").is_err());
        assert!(read_conflict(&root, "../x").is_err());
        assert!(matches!(
            continue_operation(&root).unwrap(),
            Outcome::Done(_)
        ));
        assert!(operation(&root).is_none());
        assert_eq!(
            run(&root, &["rev-list", "--parents", "-n1", "HEAD"])
                .unwrap()
                .split(' ')
                .count(),
            3
        );
    }
}

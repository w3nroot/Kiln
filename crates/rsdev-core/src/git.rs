//! L'état Git d'un projet, lu par la commande `git`.

use std::{
    collections::HashMap,
    ops::Range,
    path::{Path, PathBuf},
    process::Stdio,
};

use crate::task::Task;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Change {
    Modified,
    New,
    Conflict,
}

#[derive(Debug, Default)]
pub struct Status {
    pub branch: String,
    /// La branche suit une branche distante.
    pub upstream: bool,
    /// Les commits à envoyer et à recevoir.
    pub ahead: u32,
    pub behind: u32,
    /// Les fichiers changés et les dossiers qui les contiennent, en chemins absolus.
    pub changes: HashMap<PathBuf, Change>,
}

fn git(root: &Path, args: &[&str]) -> Option<String> {
    let output = crate::platform::command("git")
        // Ne pas prendre le verrou de l'index : une lecture en tâche de fond ne doit pas gêner un commit.
        .arg("--no-optional-locks")
        .arg("-C")
        .arg(root)
        // Les noms de fichiers sont des noms, pas des motifs.
        .arg("--literal-pathspecs")
        .args(args)
        .output()
        .ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).into_owned())
}

fn count(tracking: &str, word: &str) -> u32 {
    let after = tracking.split_once(word).map_or("", |(_, after)| after);
    let digits: String = after.chars().take_while(char::is_ascii_digit).collect();
    digits.parse().unwrap_or(0)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Remote {
    Fetch,
    Pull,
    Push,
}

/// La commande d'un échange avec le dépôt distant, à lancer comme les autres pour voir sa sortie.
///
/// `git` n'y demande jamais de mot de passe : sans terminal, il attendrait sans fin.
pub fn remote(kind: Remote, upstream: bool) -> Task {
    let args: &[&str] = match kind {
        Remote::Fetch => &["fetch", "--all", "--prune"],
        // Une divergence se règle à la main, pas par une fusion surprise.
        Remote::Pull => &["pull", "--ff-only"],
        Remote::Push if upstream => &["push"],
        Remote::Push => &["push", "--set-upstream", "origin", "HEAD"],
    };
    Task {
        dir: None,
        label: format!("git {}", args.join(" ")),
        program: "git".into(),
        args: args.iter().map(|a| (*a).to_owned()).collect(),
    }
}

/// Abandonne les changements d'un fichier. Un fichier absent de `HEAD` va à la corbeille.
pub fn restore(top: &Path, file: &File) -> Result<(), String> {
    let tracked = |path: &str| git(top, &["cat-file", "-e", &format!("HEAD:{path}")]).is_some();
    let mut known: Vec<&str> = file.renamed_from.as_deref().into_iter().collect();
    if tracked(&file.path) {
        known.push(&file.path);
    } else {
        // Sorti de l'index sans toucher au disque, puis mis à la corbeille d'où il se reprend.
        git(
            top,
            &[
                "rm",
                "--cached",
                "--force",
                "--quiet",
                "--ignore-unmatch",
                "--",
                &file.path,
            ],
        );
        if top.join(&file.path).symlink_metadata().is_ok() {
            crate::workspace::discard(top, &top.join(&file.path)).map_err(|e| e.to_string())?;
        }
    }
    if known.is_empty() {
        return Ok(());
    }
    let output = crate::platform::command("git")
        .arg("-C")
        .arg(top)
        .args([
            "--literal-pathspecs",
            "restore",
            "--staged",
            "--worktree",
            "--source=HEAD",
            "--",
        ])
        .args(known)
        .output()
        .map_err(|e| e.to_string())?;
    match output.status.success() {
        true => Ok(()),
        false => Err(String::from_utf8_lossy(&output.stderr).trim().to_owned()),
    }
}

/// Ce que `git blame` dit d'une ligne : le commit qui l'a écrite, son auteur, sa date (secondes Unix) et son titre.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlameLine {
    /// Vide pour une ligne pas encore validée.
    pub commit: String,
    /// Le hash entier du commit (vide pour une ligne pas encore validée).
    pub hash: String,
    pub email: String,
    pub author: String,
    pub time: i64,
    /// Décalage du fuseau de l'auteur, en secondes.
    pub tz: i32,
    pub summary: String,
}

impl BlameLine {
    pub fn committed(&self) -> bool {
        !self.commit.is_empty()
    }

    /// Année, mois, jour, heure et minute au fuseau de l'auteur.
    fn local(&self) -> (String, String, String, String) {
        let local = (self.time + i64::from(self.tz)).max(0) as u64;
        let iso = crate::security::sbom::iso(local);
        (
            iso[..4].to_owned(),
            iso[5..7].to_owned(),
            iso[8..10].to_owned(),
            iso[11..16].to_owned(),
        )
    }

    /// « 15/12/26 », pour la colonne d'annotation.
    pub fn date_short(&self) -> String {
        let (year, month, day, _) = self.local();
        format!("{day}/{month}/{}", &year[2..])
    }

    /// « 15/12/2026 à 10:00 ».
    pub fn date_long(&self) -> String {
        let (year, month, day, time) = self.local();
        format!("{day}/{month}/{year} à {time}")
    }

    /// « Ada, il y a 3 j · titre », ou « Pas encore validé ».
    pub fn label(&self, now: i64) -> String {
        if self.committed() {
            format!(
                "{}, {} · {}",
                self.author,
                ago(now - self.time),
                self.summary
            )
        } else {
            "Pas encore validé".to_owned()
        }
    }
}

/// Les lignes d'un texte modifié, rattachées à ce que le blâme du texte enregistré (`old`) dit d'elles : une ligne qui n'a
/// pas bougé garde son auteur, une ligne ajoutée ou réécrite est « pas encore validée ». Sert à garder l'annotation pendant
/// que l'on tape.
pub fn remap_blame(old: &str, new: &str, lines: &[BlameLine], now: i64) -> Vec<BlameLine> {
    use similar::{ChangeTag, TextDiff};
    let fresh = || BlameLine {
        commit: String::new(),
        hash: String::new(),
        email: String::new(),
        author: "Not Committed Yet".to_owned(),
        time: now,
        tz: 0,
        summary: String::new(),
    };
    let diff = TextDiff::from_lines(old, new);
    let mut out = Vec::new();
    let mut old_index = 0;
    for change in diff.iter_all_changes() {
        match change.tag() {
            ChangeTag::Equal => {
                out.push(lines.get(old_index).cloned().unwrap_or_else(fresh));
                old_index += 1;
            }
            ChangeTag::Delete => old_index += 1,
            ChangeTag::Insert => out.push(fresh()),
        }
    }
    out
}

/// Une teinte (0 à 360) propre à un auteur, la même d'une fois sur l'autre : sert à colorer la marge par auteur.
pub fn author_hue(author: &str) -> f32 {
    // FNV-1a : simple, stable d'une exécution à l'autre (le hachage de la bibliothèque standard ne l'est pas).
    let hash = author.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
    });
    (hash % 360) as f32
}

/// Le message entier d'un commit (titre et corps).
pub fn commit_message(dir: &Path, hash: &str) -> Option<String> {
    if hash.is_empty() || !hash.bytes().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    git(dir, &["show", "-s", "--format=%B", hash]).map(|m| m.trim().to_owned())
}

/// Le commit `hash` avec ses différences, comme `file_log` le fait pour un fichier.
pub fn commit_log(dir: &Path, hash: &str) -> Vec<(Commit, String)> {
    if hash.is_empty() || !hash.bytes().all(|c| c.is_ascii_hexdigit()) {
        return Vec::new();
    }
    let format = format!("--format=%x01{FIELDS}%x02");
    let args = [
        "log",
        "-1",
        "--no-color",
        "--no-ext-diff",
        &format,
        "-p",
        hash,
    ];
    git(dir, &args)
        .unwrap_or_default()
        .split('\x01')
        .filter_map(|entry| {
            let (header, patch) = entry.split_once('\x02')?;
            Some((
                parse_commit(header)?,
                patch.trim_start_matches('\n').to_owned(),
            ))
        })
        .collect()
}

/// Les lignes d'un fichier regroupées par commit : première ligne (à partir de 1), dernière, et ce qu'on en sait.
pub fn blame_groups(lines: &[BlameLine]) -> Vec<(usize, usize, &BlameLine)> {
    let mut groups: Vec<(usize, usize, &BlameLine)> = Vec::new();
    for (ix, line) in lines.iter().enumerate() {
        match groups.last_mut() {
            Some((_, end, last)) if last.commit == line.commit && last.author == line.author => {
                *end = ix + 1
            }
            _ => groups.push((ix + 1, ix + 1, line)),
        }
    }
    groups
}

/// Qui a écrit chaque ligne d'un fichier, dans l'ordre des lignes.
pub fn blame_details(path: &Path, now: i64) -> Vec<BlameLine> {
    let (Some(dir), Some(name)) = (path.parent(), path.file_name().and_then(|n| n.to_str())) else {
        return Vec::new();
    };
    // `-w` ignore les espaces, `-M` suit les lignes déplacées dans le fichier : un reformatage ou un déplacement ne vole
    // pas la ligne à son vrai auteur. `.git-blame-ignore-revs`, s'il existe, écarte les commits de reformatage en masse.
    let mut args = vec!["blame", "--line-porcelain", "-w", "-M"];
    let ignore = git(dir, &["rev-parse", "--show-toplevel"])
        .map(|top| Path::new(top.trim_end()).join(".git-blame-ignore-revs"))
        .filter(|file| file.is_file());
    let ignore_arg = ignore.as_ref().map(|f| f.to_string_lossy().into_owned());
    if let Some(file) = &ignore_arg {
        args.extend(["--ignore-revs-file", file]);
    }
    args.extend(["--", name]);
    let output = git(dir, &args).unwrap_or_default();
    let (mut lines, mut commit, mut author, mut email, mut time, mut summary) =
        (Vec::new(), "", "", "", now, "");
    let mut tz = 0;
    for line in output.lines() {
        if let Some(value) = line.strip_prefix("author ") {
            author = value;
        } else if let Some(value) = line.strip_prefix("author-mail ") {
            email = value.trim_matches(['<', '>']);
        } else if let Some(value) = line.strip_prefix("author-time ") {
            time = value.parse().unwrap_or(now);
        } else if let Some(value) = line.strip_prefix("author-tz ") {
            // « +0130 » : heures puis minutes.
            let number: i32 = value.trim_start_matches(['+', '-']).parse().unwrap_or(0);
            let seconds = (number / 100) * 3600 + (number % 100) * 60;
            tz = if value.starts_with('-') {
                -seconds
            } else {
                seconds
            };
        } else if let Some(value) = line.strip_prefix("summary ") {
            summary = value;
        } else if line.starts_with('\t') {
            let uncommitted = author == "Not Committed Yet";
            lines.push(BlameLine {
                commit: if uncommitted {
                    String::new()
                } else {
                    commit.chars().take(7).collect()
                },
                hash: if uncommitted {
                    String::new()
                } else {
                    commit.to_owned()
                },
                email: email.to_owned(),
                tz,
                author: author.to_owned(),
                time,
                summary: summary.to_owned(),
            });
        } else {
            // L'en-tête d'une ligne : « <40 hexa> <ligne d'origine> <ligne finale> [<nombre>] ».
            let mut parts = line.split(' ');
            if let (Some(hash), Some(a), Some(b)) = (parts.next(), parts.next(), parts.next())
                && hash.len() == 40
                && hash.bytes().all(|c| c.is_ascii_hexdigit())
                && a.parse::<u32>().is_ok()
                && b.parse::<u32>().is_ok()
            {
                commit = hash;
            }
        }
    }
    lines
}

/// Qui a écrit chaque ligne d'un fichier, dans l'ordre des lignes. `now` en secondes Unix.
pub fn blame(path: &Path, now: i64) -> Vec<String> {
    blame_details(path, now)
        .iter()
        .map(|l| l.label(now))
        .collect()
}

pub fn ago(seconds: i64) -> String {
    let (count, unit) = match seconds {
        ..60 => return "à l'instant".into(),
        60..3600 => (seconds / 60, "min"),
        3600..86_400 => (seconds / 3600, "h"),
        86_400..2_592_000 => (seconds / 86_400, "j"),
        2_592_000..31_536_000 => (seconds / 2_592_000, "mois"),
        _ => (seconds / 31_536_000, "an(s)"),
    };
    format!("il y a {count} {unit}")
}

/// Le genre d'un changement d'après son code « porcelain ».
fn kind(code: &str) -> Change {
    if code.contains('U') || code == "AA" || code == "DD" {
        Change::Conflict
    } else if code == "??" || code.starts_with('A') {
        Change::New
    } else {
        Change::Modified
    }
}

/// `None` si `root` n'est pas dans un dépôt.
pub fn status(root: &Path) -> Option<Status> {
    let top = PathBuf::from(git(root, &["rev-parse", "--show-toplevel"])?.trim_end());
    let output = git(
        root,
        &[
            "status",
            "--porcelain=v1",
            "-z",
            "--branch",
            "--untracked-files=all",
        ],
    )?;
    let mut status = Status::default();
    let mut entries = output.split('\0');
    while let Some(entry) = entries.next() {
        if let Some(branch) = entry.strip_prefix("## ") {
            let branch = branch.strip_prefix("No commits yet on ").unwrap_or(branch);
            let (name, tracking) = branch.split_once("...").unwrap_or((branch, ""));
            status.branch = name.to_owned();
            status.upstream = !tracking.is_empty() && !tracking.contains("[gone]");
            status.ahead = count(tracking, "ahead ");
            status.behind = count(tracking, "behind ");
            continue;
        }
        let (Some(code), Some(path)) = (entry.get(..2), entry.get(3..)) else {
            continue;
        };
        // Un renommage est suivi de l'ancien nom.
        if code.contains('R') || code.contains('C') {
            entries.next();
        }
        let change = kind(code);
        let path = top.join(path);
        for dir in path.ancestors().skip(1).take_while(|d| *d != top) {
            status.changes.insert(dir.to_path_buf(), Change::Modified);
        }
        status.changes.insert(path, change);
    }
    Some(status)
}

/// Un fichier à valider.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct File {
    /// Relatif à la racine du dépôt.
    pub path: String,
    pub change: Change,
    /// L'ancien nom d'un fichier renommé.
    pub renamed_from: Option<String>,
}

/// La racine du dépôt et les fichiers changés.
pub fn changed_files(root: &Path) -> Option<(PathBuf, Vec<File>)> {
    let top = PathBuf::from(git(root, &["rev-parse", "--show-toplevel"])?.trim_end());
    let output = git(
        &top,
        &["status", "--porcelain=v1", "-z", "--untracked-files=all"],
    )?;
    let mut files = Vec::new();
    let mut entries = output.split('\0');
    while let Some(entry) = entries.next() {
        let (Some(code), Some(path)) = (entry.get(..2), entry.get(3..)) else {
            continue;
        };
        let renamed_from = if code.contains('R') || code.contains('C') {
            entries.next().map(str::to_owned)
        } else {
            None
        };
        let change = kind(code);
        files.push(File {
            path: path.to_owned(),
            change,
            renamed_from,
        });
    }
    Some((top, files))
}

/// Les différences d'un fichier avec le dernier commit, au format `git diff`.
pub fn diff(top: &Path, file: &File) -> String {
    diff_with(top, file, None)
}

/// Comme [`diff`], avec un nombre de lignes de contexte : 0 découpe au plus fin (un bloc par groupe de lignes).
pub fn diff_with(top: &Path, file: &File, context: Option<u32>) -> String {
    let unified = context.map(|n| format!("-U{n}"));
    let mut base = vec!["diff", "--no-color", "--no-ext-diff"];
    base.extend(unified.as_deref());
    if git(top, &["ls-files", "--error-unmatch", "--", &file.path]).is_none() {
        // Un fichier non suivi se compare au vide ; `git` sort alors avec le code 1.
        return crate::platform::command("git")
            .arg("-C")
            .arg(top)
            .args(&base)
            .args(["--no-index", "--", "/dev/null", &file.path])
            .output()
            .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
            .unwrap_or_default();
    }
    let has_head = git(top, &["rev-parse", "--verify", "-q", "HEAD"]).is_some();
    let mut args = base.clone();
    args.push(if has_head { "HEAD" } else { "--cached" });
    args.push("--");
    args.extend(file.renamed_from.as_deref());
    args.push(&file.path);
    git(top, &args).unwrap_or_default()
}

/// Valide les fichiers donnés, et eux seuls. Rend le résumé de `git`, ou son message d'erreur.
pub fn commit(top: &Path, files: &[File], message: &str) -> Result<String, String> {
    record(top, files, message, false)
}

/// Le titre et le détail du message du dernier commit.
pub fn last_message(top: &Path) -> Option<(String, String)> {
    let message = git(top, &["log", "-1", "--format=%s%x00%b"])?;
    let (subject, body) = message.split_once('\0')?;
    Some((subject.to_owned(), body.trim_end().to_owned()))
}

/// Ajoute les fichiers donnés au dernier commit et remplace son message.
///
/// Refusé s'il est déjà envoyé : le réécrire obligerait à forcer le push suivant.
pub fn amend(top: &Path, files: &[File], message: &str) -> Result<String, String> {
    can_amend(top)?;
    record(top, files, message, true)
}

/// Le dernier commit peut être corrigé : il existe, aucune fusion ne court, et il n'est pas envoyé.
pub fn can_amend(top: &Path) -> Result<(), String> {
    if git(top, &["rev-parse", "-q", "--verify", "HEAD"]).is_none() {
        return Err("il n'y a pas encore de commit".into());
    }
    if crate::merge::merging(top) {
        return Err("une fusion est en cours".into());
    }
    if git(top, &["merge-base", "--is-ancestor", "HEAD", "@{upstream}"]).is_some() {
        return Err("le dernier commit est déjà envoyé".into());
    }
    Ok(())
}

fn record(top: &Path, files: &[File], message: &str, amend: bool) -> Result<String, String> {
    // Une fusion se conclut même si la résolution n'a rien changé à notre côté.
    let merging = crate::merge::merging(top);
    if files.is_empty() && !merging && !amend {
        return Err("aucun fichier choisi".into());
    }
    if message.trim().is_empty() {
        return Err("le message est vide".into());
    }
    let run = |args: &[&str], paths: &[&str]| {
        let output = crate::platform::command("git")
            .arg("-C")
            .arg(top)
            // Les noms sont des noms, pas des motifs.
            .arg("--literal-pathspecs")
            .args(args)
            .arg("--")
            .args(paths)
            .output()
            .map_err(|e| e.to_string())?;
        if output.status.success() {
            Ok(String::from_utf8_lossy(&output.stdout).into_owned())
        } else {
            let text = [output.stderr, output.stdout].concat();
            Err(String::from_utf8_lossy(&text).trim().to_owned())
        }
    };
    let marked = |f: &File| {
        std::fs::read_to_string(top.join(&f.path)).is_ok_and(|t| crate::merge::has_conflict(&t))
    };
    if let Some(file) = files
        .iter()
        .find(|f| f.change == Change::Conflict && marked(f))
    {
        return Err(format!(
            "{} contient encore des marques de conflit",
            file.path
        ));
    }
    // Seuls les fichiers encore présents s'ajoutent ; une suppression est prise par `commit`.
    let present: Vec<&str> = files
        .iter()
        .map(|f| f.path.as_str())
        .filter(|p| top.join(p).symlink_metadata().is_ok())
        .collect();
    if !present.is_empty() {
        run(&["add"], &present)?;
    }
    let paths: Vec<&str> = files
        .iter()
        .flat_map(|f| {
            f.renamed_from
                .as_deref()
                .into_iter()
                .chain([f.path.as_str()])
        })
        .collect();
    let paths = if merging {
        let left = changed_files(top)
            .map(|(_, files)| files)
            .unwrap_or_default();
        if left.iter().any(|f| f.change == Change::Conflict) {
            return Err("des conflits restent à résoudre".into());
        }
        Vec::new()
    } else {
        paths
    };
    // `--only` sans fichier ne change que le message, quoi que contienne l'index.
    let command: &[&str] = match amend {
        true => &["commit", "--amend", "--only", "-m", message],
        false => &["commit", "-m", message],
    };
    let summary = run(command, &paths)?;
    Ok(summary.lines().next().unwrap_or_default().to_owned())
}

/// Un commit de l'historique.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Commit {
    pub hash: String,
    pub parents: Vec<String>,
    pub subject: String,
    pub author: String,
    pub when: String,
    /// Branches et étiquettes posées sur ce commit.
    pub refs: Vec<String>,
}

impl Commit {
    pub fn short(&self) -> &str {
        self.hash.get(..7).unwrap_or(&self.hash)
    }
}

/// Le nom de branche (locale ou distante) d'une référence du journal ; `None` pour une étiquette (`tag: v1`).
pub fn ref_branch(name: &str) -> Option<&str> {
    (name != "HEAD" && !name.starts_with("tag: ")).then_some(name)
}

pub(crate) const FIELDS: &str = "%H%x1f%P%x1f%s%x1f%an%x1f%at%x1f%D";

/// Un commit écrit au format `FIELDS`.
pub(crate) fn parse_commit(entry: &str) -> Option<Commit> {
    let mut fields = entry.split('\x1f').map(str::to_owned);
    Some(Commit {
        hash: fields.next()?,
        parents: fields
            .next()?
            .split_whitespace()
            .map(str::to_owned)
            .collect(),
        subject: fields.next()?,
        author: fields.next()?,
        when: {
            let written: i64 = fields.next()?.parse().ok()?;
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(written, |d| d.as_secs() as i64);
            ago(now - written)
        },
        refs: fields
            .next()?
            .split(", ")
            .filter(|r| !r.is_empty() && !r.ends_with("/HEAD"))
            .map(|r| r.trim_start_matches("HEAD -> ").to_owned())
            .collect(),
    })
}

/// Les derniers commits de toutes les branches, les enfants avant leurs parents.
pub fn log(root: &Path, limit: usize) -> Vec<Commit> {
    let count = format!("--max-count={limit}");
    let format = format!("--format={FIELDS}");
    let args = [
        "log",
        &count,
        "-z",
        "--topo-order",
        &format,
        "--branches",
        "--remotes",
        "--tags",
        "HEAD",
    ];
    git(root, &args)
        .unwrap_or_default()
        .split('\0')
        .filter_map(parse_commit)
        .collect()
}

/// Les commits qui ont touché un fichier, ou seulement certaines de ses lignes (comptées depuis 0,
/// dans sa version validée), chacun avec ses différences.
pub fn file_log(path: &Path, lines: Option<Range<usize>>) -> Vec<(Commit, String)> {
    let (Some(dir), Some(name)) = (path.parent(), path.file_name().and_then(|n| n.to_str())) else {
        return Vec::new();
    };
    // Deux caractères de contrôle encadrent l'en-tête, pour le séparer du patch qui le suit.
    let format = format!("--format=%x01{FIELDS}%x02");
    let mut args = vec![
        "log",
        "--max-count=200",
        "--no-color",
        "--no-ext-diff",
        &format,
    ];
    let range = lines.map(|l| format!("-L{},{}:{name}", l.start + 1, l.end.max(l.start + 1)));
    match &range {
        Some(range) => args.push(range),
        None => args.extend(["--follow", "-p", "--", name]),
    }
    git(dir, &args)
        .unwrap_or_default()
        .split('\x01')
        .filter_map(|entry| {
            let (header, patch) = entry.split_once('\x02')?;
            Some((
                parse_commit(header)?,
                patch.trim_start_matches('\n').to_owned(),
            ))
        })
        .collect()
}

/// Les commits d'une plage (`@{upstream}..HEAD`…), chacun avec ses différences.
pub fn range_log(top: &Path, range: &str) -> Vec<(Commit, String)> {
    if range.starts_with('-') {
        return Vec::new();
    }
    let format = format!("--format=%x01{FIELDS}%x02");
    let args = [
        "log",
        "--max-count=300",
        "--no-color",
        "--no-ext-diff",
        "-p",
        &format,
        range,
        "--",
    ];
    git(top, &args)
        .unwrap_or_default()
        .split('\x01')
        .filter_map(|entry| {
            let (header, patch) = entry.split_once('\x02')?;
            Some((
                parse_commit(header)?,
                patch.trim_start_matches('\n').to_owned(),
            ))
        })
        .collect()
}

/// La place d'un commit dans le graphe : sa colonne et les traits de sa ligne.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Row {
    pub lane: usize,
    /// Les colonnes qui passent sans toucher ce commit.
    pub through: Vec<usize>,
    /// Les colonnes qui arrivent d'au-dessus dans ce commit.
    pub above: Vec<usize>,
    /// Les colonnes qui partent de ce commit vers ses parents.
    pub below: Vec<usize>,
}

impl Row {
    /// Nombre de colonnes occupées par cette ligne.
    pub fn width(&self) -> usize {
        let lines = self.through.iter().chain(&self.above).chain(&self.below);
        lines.copied().max().unwrap_or(0).max(self.lane) + 1
    }
}

/// Range en colonnes des commits donnés des enfants vers les parents.
pub fn graph(commits: &[Commit]) -> Vec<Row> {
    fn free(lanes: &mut Vec<Option<&str>>) -> usize {
        lanes.iter().position(Option::is_none).unwrap_or_else(|| {
            lanes.push(None);
            lanes.len() - 1
        })
    }
    // Pour chaque colonne, le commit qu'elle attend.
    let mut lanes: Vec<Option<&str>> = Vec::new();
    commits
        .iter()
        .map(|commit| {
            let waiting = |lane: &Option<&str>| *lane == Some(commit.hash.as_str());
            let above: Vec<usize> = (0..lanes.len()).filter(|&i| waiting(&lanes[i])).collect();
            let through = (0..lanes.len())
                .filter(|&i| lanes[i].is_some() && !waiting(&lanes[i]))
                .collect();
            let lane = above.first().copied().unwrap_or_else(|| free(&mut lanes));
            for &i in &above {
                lanes[i] = None;
            }
            let mut below = Vec::new();
            for (n, parent) in commit.parents.iter().enumerate() {
                let to = match lanes.iter().position(|l| *l == Some(parent.as_str())) {
                    Some(to) => to,
                    None => {
                        let to = match n == 0 && lanes.get(lane) == Some(&None) {
                            true => lane,
                            false => free(&mut lanes),
                        };
                        lanes[to] = Some(parent);
                        to
                    }
                };
                below.push(to);
            }
            Row {
                lane,
                through,
                above,
                below,
            }
        })
        .collect()
}

/// Ce qu'on peut faire d'un commit de l'historique.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    CherryPick,
    Revert,
}

/// Rejoue ou annule un commit. `Ok(true)` : des conflits restent à résoudre (voir `merge::operation`).
pub fn apply_commit(top: &Path, hash: &str, action: Action) -> Result<bool, String> {
    if hash.starts_with('-') {
        return Err("commit invalide".into());
    }
    let (command, head, extra): (_, _, &[&str]) = match action {
        Action::CherryPick => ("cherry-pick", "CHERRY_PICK_HEAD", &[]),
        Action::Revert => ("revert", "REVERT_HEAD", &["--no-edit"]),
    };
    let under_way = || git(top, &["rev-parse", "-q", "--verify", head]).is_some();
    if under_way() || crate::merge::merging(top) {
        return Err("une opération Git est déjà en cours".into());
    }
    let output = crate::platform::command("git")
        .arg(command)
        .args(extra)
        .arg(hash)
        .current_dir(top)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| e.to_string())?;
    if output.status.success() {
        return Ok(false);
    }
    if under_way() && !crate::merge::conflicts(top).is_empty() {
        return Ok(true);
    }
    if under_way() {
        git(top, &[command, "--abort"]);
    }
    let error = String::from_utf8_lossy(&output.stderr);
    let line = error.lines().find(|l| !l.trim().is_empty());
    Err(line.unwrap_or("échec").trim().to_owned())
}

/// Les différences apportées par un commit, au format `git diff`.
pub fn show(root: &Path, hash: &str) -> String {
    let args = [
        "show",
        "--no-color",
        "--no-ext-diff",
        "--format=",
        "-p",
        hash,
    ];
    git(root, &args).unwrap_or_default()
}

/// Les branches locales ; le booléen désigne la branche courante.
pub fn branches(root: &Path) -> Vec<(String, bool)> {
    let args = [
        "for-each-ref",
        "--format=%(HEAD)%(refname:short)",
        "refs/heads",
    ];
    git(root, &args)
        .unwrap_or_default()
        .lines()
        .filter_map(|line| Some((line.get(1..)?.to_owned(), line.starts_with('*'))))
        .collect()
}

/// Crée la branche `name` sur `start` et s'y place.
pub fn create_branch(top: &Path, name: &str, start: &str) -> Result<(), String> {
    if name.is_empty() || name.starts_with('-') || start.starts_with('-') {
        return Err("nom de branche invalide".into());
    }
    let output = crate::platform::command("git")
        .args(["switch", "--create", name, start])
        .current_dir(top)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| e.to_string())?;
    match output.status.success() {
        true => Ok(()),
        false => Err(String::from_utf8_lossy(&output.stderr).trim().to_owned()),
    }
}

/// La commande qui clone `url` dans un nouveau dossier de `parent`, et ce dossier.
pub fn clone_task(url: &str, parent: &Path) -> Result<(Task, PathBuf), String> {
    let url = url.trim();
    let name = url
        .trim_end_matches(['/', '\\'])
        .rsplit(['/', ':', '\\'])
        .next()
        .map(|n| n.trim_end_matches(".git"))
        .filter(|n| !n.is_empty() && *n != "." && *n != "..")
        .ok_or("adresse illisible")?;
    if url.starts_with('-') {
        return Err("adresse illisible".into());
    }
    let target = parent.join(name);
    if target.symlink_metadata().is_ok() {
        return Err(format!("{} existe déjà", target.display()));
    }
    let args = [
        // Le transport « ext:: » lance une commande quelconque.
        "-c",
        "protocol.ext.allow=never",
        "clone",
        "--progress",
        "--",
        url,
        &target.to_string_lossy(),
    ];
    let task = Task {
        dir: None,
        label: format!("git clone {name}"),
        program: "git".into(),
        args: args.map(str::to_owned).to_vec(),
    };
    Ok((task, target))
}

/// Change de branche, en la créant si demandé. `git` refuse d'écraser du travail non validé.
pub fn switch(root: &Path, branch: &str, create: bool) -> Result<(), String> {
    if branch.starts_with('-') {
        return Err("un nom de branche ne commence pas par « - »".into());
    }
    let mut command = crate::platform::command("git");
    command.arg("-C").arg(root).args(["switch", "--no-guess"]);
    if create {
        command.arg("-c");
    }
    let output = command.arg(branch).output().map_err(|e| e.to_string())?;
    if output.status.success() {
        Ok(())
    } else {
        Err(String::from_utf8_lossy(&output.stderr).trim().to_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::process::Command;

    // « a* » n'est pas un nom de fichier sous Windows.
    #[cfg(unix)]
    #[test]
    fn commits_only_the_chosen_files() {
        let dir = tempfile::tempdir().unwrap();
        let root = crate::platform::canonical(dir.path()).unwrap();
        for args in [
            &["init", "-q", "-b", "main"][..],
            &["config", "user.name", "essai"],
            &["config", "user.email", "essai@example.invalid"],
            &["config", "commit.gpgsign", "false"],
            &["config", "core.hooksPath", "/dev/null"],
        ] {
            git(&root, args).unwrap();
        }
        fs::write(root.join("a*"), "un\n").unwrap();
        fs::write(root.join("ab"), "deux\n").unwrap();
        let (top, files) = changed_files(&root).unwrap();
        assert!(diff(&top, &files[0]).contains("+un"));
        assert!(commit(&top, &files[..1], " ").is_err());
        commit(&top, &files[..1], "premier").unwrap();
        let left = changed_files(&root).unwrap().1;
        assert_eq!(
            left.iter().map(|f| f.path.as_str()).collect::<Vec<_>>(),
            ["ab"]
        );

        fs::remove_file(root.join("a*")).unwrap();
        let files = changed_files(&root).unwrap().1;
        assert!(diff(&top, &files[0]).contains("-un"));
        commit(&top, &files[..1], "suppression").unwrap();
        assert_eq!(changed_files(&root).unwrap().1.len(), 1);

        let history = log(&root, 10);
        assert_eq!(
            history
                .iter()
                .map(|c| c.subject.as_str())
                .collect::<Vec<_>>(),
            ["suppression", "premier"]
        );
        assert!(show(&root, &history[1].hash).contains("+un"));
        switch(&root, "essai", true).unwrap();
        assert!(switch(&root, "essai", true).is_err());
        assert!(switch(&root, "-f", false).is_err());
        assert!(branches(&root).contains(&("essai".to_owned(), true)));
        switch(&root, "main", false).unwrap();
        assert!(branches(&root).contains(&("main".to_owned(), true)));
    }

    #[test]
    fn reports_branch_and_new_files_with_their_folders() {
        let dir = tempfile::tempdir().unwrap();
        let root = crate::platform::canonical(dir.path()).unwrap();
        assert!(status(&root).is_none());
        git(&root, &["init", "-q", "-b", "essai"]).unwrap();
        fs::create_dir(root.join("é a")).unwrap();
        fs::write(root.join("é a/x.rs"), "").unwrap();
        let status = status(&root).unwrap();
        assert_eq!(status.branch, "essai");
        assert_eq!(status.changes[&root.join("é a/x.rs")], Change::New);
        assert_eq!(status.changes[&root.join("é a")], Change::Modified);
    }

    fn repository() -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let root = crate::platform::canonical(dir.path()).unwrap();
        for args in [
            &["init", "-q", "-b", "main"][..],
            &["config", "user.name", "essai"],
            &["config", "user.email", "essai@example.invalid"],
            &["config", "commit.gpgsign", "false"],
            &["config", "core.hooksPath", "/dev/null"],
        ] {
            git(&root, args).unwrap();
        }
        (dir, root)
    }

    #[test]
    fn restore_brings_back_head_and_blame_names_the_author() {
        let (_dir, root) = repository();
        fs::write(root.join("a"), "un\n").unwrap();
        let files = changed_files(&root).unwrap().1;
        commit(&root, &files, "premier").unwrap();
        fs::write(root.join("a"), "deux\n").unwrap();
        assert_eq!(blame(&root.join("a"), 0), ["Pas encore validé"]);
        let files = changed_files(&root).unwrap().1;
        restore(&root, &files[0]).unwrap();
        assert_eq!(fs::read_to_string(root.join("a")).unwrap(), "un\n");
        let line = &blame(&root.join("a"), i64::MAX / 2)[0];
        assert!(line.starts_with("essai, il y a ") && line.ends_with("· premier"));
    }

    #[test]
    fn blame_details_group_lines_by_commit_and_flag_unsaved_ones() {
        let (_dir, root) = repository();
        fs::write(root.join("a"), "un\ndeux\ntrois\n").unwrap();
        let files = changed_files(&root).unwrap().1;
        commit(&root, &files, "premier").unwrap();
        fs::write(root.join("a"), "un\nDEUX\ntrois\nquatre\n").unwrap();
        let files = changed_files(&root).unwrap().1;
        commit(&root, &files, "deuxième").unwrap();
        fs::write(root.join("a"), "un\nDEUX\ntrois\nquatre\ncinq\n").unwrap();
        let lines = blame_details(&root.join("a"), 1_000);
        assert_eq!(lines.len(), 5);
        assert!(lines[0].committed() && lines[0].commit.len() == 7);
        assert_eq!(lines[0].summary, "premier");
        assert_eq!(lines[1].summary, "deuxième");
        assert_ne!(lines[0].commit, lines[1].commit);
        assert_eq!(lines[0].commit, lines[2].commit);
        assert!(!lines[4].committed());
        assert_eq!(lines[4].label(0), "Pas encore validé");
        // Les lignes se regroupent par commit : 1, 2, 3, 4 (même commit que 2), puis la ligne non validée.
        let groups = blame_groups(&lines);
        let spans: Vec<(usize, usize)> = groups.iter().map(|(a, b, _)| (*a, *b)).collect();
        assert_eq!(spans, [(1, 1), (2, 2), (3, 3), (4, 4), (5, 5)].map(|x| x));
        assert_eq!(blame(&root.join("a"), 0).len(), 5);
    }

    #[test]
    fn blame_survives_edits_in_the_open_text_and_reformatting_commits() {
        let (_dir, root) = repository();
        fs::write(root.join("a"), "un\ndeux\ntrois\n").unwrap();
        let files = changed_files(&root).unwrap().1;
        commit(&root, &files, "premier").unwrap();
        let lines = blame_details(&root.join("a"), 1_000);
        assert_eq!(lines[0].hash.len(), 40, "le hash entier est gardé");
        assert_eq!(lines[0].email, "essai@example.invalid");
        // On a inséré une ligne, réécrit « trois » et retiré « un » dans le texte ouvert, non enregistré.
        let old = "un\ndeux\ntrois\n";
        let new = "deux\nnouvelle\nTROIS\n";
        let mapped = remap_blame(old, new, &lines, 2_000);
        assert_eq!(mapped.len(), 3);
        assert_eq!(mapped[0].summary, "premier", "« deux » n'a pas bougé");
        assert!(
            !mapped[1].committed() && !mapped[2].committed(),
            "lignes ajoutée et réécrite"
        );
        assert_eq!(mapped[1].time, 2_000);
        // Un commit qui ne fait que réindenter ne devient pas l'auteur des lignes : `-w`.
        fs::write(root.join("a"), "  un\n  deux\n  trois\n").unwrap();
        let files = changed_files(&root).unwrap().1;
        commit(&root, &files, "indentation").unwrap();
        let after = blame_details(&root.join("a"), 1_000);
        assert!(after.iter().all(|l| l.summary == "premier"), "{after:?}");
        // …et un commit listé dans `.git-blame-ignore-revs` est écarté même s'il réécrit vraiment les lignes.
        fs::write(root.join("a"), "  un;\n  deux;\n  trois;\n").unwrap();
        let files = changed_files(&root).unwrap().1;
        commit(&root, &files, "points-virgules en masse").unwrap();
        assert!(
            blame_details(&root.join("a"), 1_000)
                .iter()
                .all(|l| l.summary == "points-virgules en masse")
        );
        let head = git(&root, &["rev-parse", "HEAD"]).unwrap();
        fs::write(
            root.join(".git-blame-ignore-revs"),
            format!("{}\n", head.trim()),
        )
        .unwrap();
        let ignored = blame_details(&root.join("a"), 1_000);
        assert!(
            ignored.iter().all(|l| l.summary == "premier"),
            "{ignored:?}"
        );
    }

    #[test]
    fn annotation_dates_use_the_authors_zone_and_the_full_message_is_read() {
        let line = BlameLine {
            commit: "abc1234".into(),
            hash: "a".repeat(40),
            email: String::new(),
            author: "Ada".into(),
            // 2026-12-15T23:30:00 UTC, auteur à +01:00 : le 16 à 00:30.
            time: 1_797_377_400,
            tz: 3600,
            summary: String::new(),
        };
        assert_eq!(line.date_short(), "16/12/26");
        assert_eq!(line.date_long(), "16/12/2026 à 00:30");

        let (_dir, root) = repository();
        fs::write(root.join("a"), "un\n").unwrap();
        git(&root, &["add", "a"]).unwrap();
        git(
            &root,
            &["commit", "-q", "-m", "titre", "-m", "le corps du message"],
        )
        .unwrap();
        let blame = blame_details(&root.join("a"), 0);
        assert_eq!(
            commit_message(&root, &blame[0].hash).as_deref(),
            Some("titre\n\nle corps du message")
        );
        assert_eq!(commit_message(&root, "zzz"), None);
    }

    #[test]
    fn a_commit_is_shown_with_its_diff_and_an_author_always_gets_the_same_hue() {
        let (_dir, root) = repository();
        fs::write(root.join("a"), "un\n").unwrap();
        let files = changed_files(&root).unwrap().1;
        commit(&root, &files, "premier").unwrap();
        let hash = blame_details(&root.join("a"), 0)[0].hash.clone();
        let shown = commit_log(&root, &hash);
        assert_eq!(shown.len(), 1);
        assert_eq!(shown[0].0.subject, "premier");
        assert!(shown[0].1.contains("+un"), "{}", shown[0].1);
        assert!(commit_log(&root, "pas un hash").is_empty() && commit_log(&root, "").is_empty());
        assert_eq!(author_hue("Ada"), author_hue("Ada"));
        assert_ne!(author_hue("Ada"), author_hue("Alan"));
        assert!((0.0..360.0).contains(&author_hue("Ada")));
    }

    #[test]
    fn tracking_counts_are_read() {
        assert_eq!(count("origin/main [ahead 2, behind 13]", "ahead "), 2);
        assert_eq!(count("origin/main [ahead 2, behind 13]", "behind "), 13);
        assert_eq!(count("origin/main", "ahead "), 0);
    }

    #[test]
    fn a_merge_draws_two_lanes_that_join_again() {
        let commit = |hash: &str, parents: &[&str]| Commit {
            hash: hash.into(),
            parents: parents.iter().map(|p| (*p).into()).collect(),
            subject: String::new(),
            author: String::new(),
            when: String::new(),
            refs: Vec::new(),
        };
        let rows = graph(&[
            commit("m", &["a", "b"]),
            commit("a", &["base"]),
            commit("b", &["base"]),
            commit("base", &[]),
        ]);
        assert_eq!(rows[0].below, [0, 1]);
        assert_eq!((rows[1].lane, rows[1].through.as_slice()), (0, &[1][..]));
        assert_eq!((rows[2].lane, rows[2].below.as_slice()), (1, &[0][..]));
        assert_eq!((rows[3].lane, rows[3].above.as_slice()), (0, &[0][..]));
    }

    #[test]
    fn a_conflicting_cherry_pick_leaves_the_tree_as_before() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let run = |args: &[&str]| {
            let status = Command::new("git")
                .args([
                    "-c",
                    "user.name=t",
                    "-c",
                    "user.email=t@t",
                    "-c",
                    "commit.gpgsign=false",
                ])
                .args(args)
                .current_dir(root)
                .status()
                .unwrap();
            assert!(status.success(), "{args:?}");
        };
        let write = |text: &str| std::fs::write(root.join("a"), text).unwrap();
        run(&["init", "-q", "-b", "main"]);
        run(&["config", "user.name", "t"]);
        run(&["config", "user.email", "t@t"]);
        run(&["config", "commit.gpgsign", "false"]);
        write("base\n");
        run(&["add", "a"]);
        run(&["commit", "-qm", "base"]);
        run(&["switch", "-qc", "autre"]);
        write("autre\n");
        run(&["commit", "-qam", "autre"]);
        run(&["switch", "-q", "main"]);
        write("main\n");
        run(&["commit", "-qam", "main"]);
        let other = log(root, 10)
            .into_iter()
            .find(|c| c.subject == "autre")
            .unwrap();
        assert_eq!(
            apply_commit(root, &other.hash, Action::CherryPick),
            Ok(true)
        );
        assert_eq!(
            crate::merge::operation(root),
            Some(crate::merge::Operation::CherryPick)
        );
        crate::merge::abort_operation(root).unwrap();
        assert_eq!(std::fs::read_to_string(root.join("a")).unwrap(), "main\n");
        assert!(changed_files(root).unwrap().1.is_empty());

        let last = log(root, 10)
            .into_iter()
            .find(|c| c.subject == "main")
            .unwrap();
        assert_eq!(apply_commit(root, &last.hash, Action::Revert), Ok(false));
        assert_eq!(std::fs::read_to_string(root.join("a")).unwrap(), "base\n");
    }

    #[test]
    fn a_bracketed_name_is_not_a_pattern() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let run = |args: &[&str]| {
            assert!(
                Command::new("git")
                    .args(args)
                    .current_dir(root)
                    .status()
                    .unwrap()
                    .success()
            );
        };
        run(&["init", "-q", "-b", "main"]);
        std::fs::write(root.join("a1"), "").unwrap();
        std::fs::write(root.join("a[1]"), "").unwrap();
        run(&["add", "-A"]);
        git(
            root,
            &["rm", "--cached", "--force", "--quiet", "--", "a[1]"],
        )
        .unwrap();
        let listed = git(root, &["ls-files"]).unwrap();
        assert_eq!(listed, "a1\n");
    }

    #[test]
    fn the_last_commit_is_amended_and_repositories_are_cloned() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("source");
        std::fs::create_dir(&root).unwrap();
        let run = |args: &[&str]| {
            assert!(
                Command::new("git")
                    .args(args)
                    .current_dir(&root)
                    .status()
                    .unwrap()
                    .success()
            );
        };
        run(&["init", "-q", "-b", "main"]);
        run(&["config", "user.name", "t"]);
        run(&["config", "user.email", "t@t"]);
        run(&["config", "commit.gpgsign", "false"]);
        std::fs::write(root.join("a"), "1").unwrap();
        run(&["add", "a"]);
        run(&["commit", "-qm", "premier"]);
        std::fs::write(root.join("b"), "2").unwrap();
        run(&["add", "b"]);
        amend(&root, &[], "corrigé\n\nLe détail.").unwrap();
        let expected = ("corrigé".to_owned(), "Le détail.".to_owned());
        assert_eq!(last_message(&root).unwrap(), expected);
        assert_eq!(log(&root, 9).len(), 1);
        assert_eq!(
            changed_files(&root).unwrap().1.len(),
            1,
            "b n'est pas entré"
        );

        let parent = dir.path().join("clones");
        std::fs::create_dir(&parent).unwrap();
        let (task, target) = clone_task(&format!("{}/", root.display()), &parent).unwrap();
        let status = Command::new(&task.program)
            .args(&task.args)
            .status()
            .unwrap();
        assert!(status.success() && target.join("a").is_file());
        assert!(clone_task(&root.display().to_string(), &parent).is_err());
        assert!(clone_task("--upload-pack=x", &parent).is_err());
        let (task, _) = clone_task("ext::sh -c true", &parent).unwrap();
        assert!(
            !Command::new(&task.program)
                .args(&task.args)
                .status()
                .unwrap()
                .success()
        );
    }

    #[test]
    fn the_history_of_a_file_and_of_its_lines_is_found() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let run = |args: &[&str]| {
            let ok = Command::new("git")
                .arg("-C")
                .arg(root)
                .args([
                    "-c",
                    "user.name=T",
                    "-c",
                    "user.email=t@t",
                    "-c",
                    "commit.gpgsign=false",
                ])
                .args(args)
                .output()
                .unwrap()
                .status
                .success();
            assert!(ok, "{args:?}");
        };
        let file = root.join("a[1].txt");
        run(&["init", "-q"]);
        for (text, message) in [
            ("un\ndeux\n", "création"),
            ("un\nDEUX\n", "deux"),
            ("UN\nDEUX\n", "un"),
        ] {
            std::fs::write(&file, text).unwrap();
            run(&["add", "-A"]);
            run(&["commit", "-qm", message]);
        }
        let subjects = |found: Vec<(Commit, String)>| {
            found
                .into_iter()
                .map(|(c, patch)| {
                    assert!(patch.contains("@@"), "{patch}");
                    c.subject
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(subjects(file_log(&file, None)), ["un", "deux", "création"]);
        assert_eq!(subjects(file_log(&file, Some(1..2))), ["deux", "création"]);
    }

    #[test]
    fn log_references_are_told_apart() {
        assert_eq!(ref_branch("main"), Some("main"));
        assert_eq!(ref_branch("origin/main"), Some("origin/main"));
        assert_eq!(ref_branch("tag: v1"), None);
        assert_eq!(ref_branch("HEAD"), None);
    }
}

//! L'historique local : les versions enregistrées d'un fichier, indépendamment de Git.

#[cfg(unix)]
use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _};
use std::{
    fs,
    io::{self, Write as _},
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

/// Versions gardées par fichier.
const KEPT: usize = 50;
const MAX_BYTES: usize = 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Version {
    /// Le fichier qui contient cette version.
    pub path: PathBuf,
    pub age: String,
    pub lines: usize,
    /// La première ligne qui diffère de la version d'avant, pour la reconnaître.
    pub change: String,
}

/// Le dossier des versions d'un fichier : une empreinte FNV-1a, stable d'une version à l'autre.
fn folder(store: &Path, file: &Path) -> PathBuf {
    let hash = file
        .as_os_str()
        .as_encoded_bytes()
        .iter()
        .fold(0xcbf2_9ce4_8422_2325_u64, |hash, &byte| {
            (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
        });
    store.join(format!("{hash:016x}"))
}

fn millis(time: SystemTime) -> u128 {
    time.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis())
}

/// Les fichiers de versions, de la plus ancienne à la plus récente.
fn saved(folder: &Path) -> Vec<(u128, PathBuf)> {
    let mut saved: Vec<(u128, PathBuf)> = fs::read_dir(folder)
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .filter_map(|entry| Some((entry.file_name().to_str()?.parse().ok()?, entry.path())))
        .collect();
    saved.sort();
    saved
}

/// Garde `text` comme version de `file`, sauf s'il répète la précédente.
///
/// Les copies ne sont lisibles que de l'utilisateur : un fichier peut contenir des secrets.
pub fn record(store: &Path, file: &Path, text: &str) -> io::Result<()> {
    if text.len() > MAX_BYTES {
        return Ok(());
    }
    let folder = folder(store, file);
    let versions = saved(&folder);
    if let Some((_, last)) = versions.last()
        && fs::read_to_string(last).is_ok_and(|previous| previous == text)
    {
        return Ok(());
    }
    let mut folders = fs::DirBuilder::new();
    folders.recursive(true);
    #[cfg(unix)]
    folders.mode(0o700);
    folders.create(&folder)?;
    let now = millis(SystemTime::now());
    // Deux enregistrements dans la même milliseconde restent dans l'ordre.
    let stamp = versions.last().map_or(now, |(last, _)| now.max(last + 1));
    let mut file = fs::OpenOptions::new();
    file.write(true).create_new(true);
    #[cfg(unix)]
    file.mode(0o600);
    file.open(folder.join(stamp.to_string()))?
        .write_all(text.as_bytes())?;
    let excess = (versions.len() + 1).saturating_sub(KEPT);
    for (_, old) in &versions[..excess] {
        fs::remove_file(old)?;
    }
    Ok(())
}

/// Les versions de `file`, la plus récente d'abord.
pub fn versions(store: &Path, file: &Path) -> Vec<Version> {
    let now = millis(SystemTime::now());
    let mut previous = String::new();
    let mut found: Vec<Version> = saved(&folder(store, file))
        .into_iter()
        .filter_map(|(stamp, path)| {
            let text = fs::read_to_string(&path).ok()?;
            let change = first_change(&previous, &text);
            let lines = text.lines().count();
            previous = text;
            let age = match now.saturating_sub(stamp) / 1000 {
                seconds @ ..60 => format!("il y a {seconds} s"),
                seconds => crate::git::ago(seconds as i64),
            };
            Some(Version {
                path,
                age,
                lines,
                change,
            })
        })
        .collect();
    found.reverse();
    found
}

fn first_change(before: &str, after: &str) -> String {
    let mut old = before.lines();
    after
        .lines()
        .find(|line| old.next() != Some(*line))
        .map_or_else(String::new, |line| line.trim().chars().take(80).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_are_kept_once_and_capped() {
        let dir = tempfile::tempdir().unwrap();
        let file = Path::new("/projet/a");
        record(dir.path(), file, "un").unwrap();
        record(dir.path(), file, "un").unwrap();
        record(dir.path(), file, "deux\nlignes").unwrap();
        let found = versions(dir.path(), file);
        assert_eq!(found.iter().map(|v| v.lines).collect::<Vec<_>>(), [2, 1]);
        assert_eq!(found[0].change, "deux");
        for n in 0..KEPT + 5 {
            record(dir.path(), file, &n.to_string()).unwrap();
        }
        assert_eq!(versions(dir.path(), file).len(), KEPT);
        assert!(versions(dir.path(), Path::new("/projet/b")).is_empty());
    }
}

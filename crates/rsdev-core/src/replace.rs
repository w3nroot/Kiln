//! Chercher et remplacer dans tous les fichiers du projet.

use std::{
    fs,
    path::{Path, PathBuf},
};

use regex::{NoExpand, Regex, RegexBuilder};

use crate::search::{self, Match};

const MAX_BYTES: u64 = 2 * 1024 * 1024;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Options {
    pub case: bool,
    pub word: bool,
    /// Le texte est une expression régulière, et `$1` reprend ses groupes au remplacement.
    pub regex: bool,
}

/// Le motif d'une saisie. `Err` porte ce qui ne va pas dans l'expression.
pub fn pattern(query: &str, options: Options) -> Result<Regex, String> {
    if query.is_empty() {
        return Err("Rien à chercher".into());
    }
    let mut source = match options.regex {
        true => query.to_owned(),
        false => regex::escape(query),
    };
    if options.word {
        source = format!(r"\b(?:{source})\b");
    }
    let regex = RegexBuilder::new(&source)
        .case_insensitive(!options.case)
        .multi_line(true)
        .build()
        .map_err(|error| format!("Expression invalide : {error}"))?;
    if regex.is_match("") {
        return Err("Cette expression correspond à du vide".into());
    }
    Ok(regex)
}

fn read(path: &Path) -> Option<String> {
    let small = fs::metadata(path).is_ok_and(|m| m.len() <= MAX_BYTES);
    small.then(|| fs::read_to_string(path).ok())?
}

/// Les lignes du projet où le motif apparaît, au plus `limit`.
pub fn find(root: &Path, pattern: &Regex, limit: usize) -> Vec<Match> {
    let mut matches = Vec::new();
    for file in search::files(root) {
        let path = root.join(file);
        let Some(content) = read(&path) else {
            continue;
        };
        for (line, text) in content.lines().enumerate() {
            let Some(found) = pattern.find(text) else {
                continue;
            };
            matches.push(Match {
                path: path.clone(),
                line: line as u32,
                column: text[..found.start()].chars().count() as u32,
                text: text.trim().chars().take(200).collect(),
            });
            if matches.len() >= limit {
                return matches;
            }
        }
    }
    matches
}

/// Remplace dans les fichiers donnés, et rend le nombre d'occurrences remplacées.
///
/// Ligne par ligne, comme [`find`] : les fins de ligne restent telles quelles.
pub fn apply(
    files: &[PathBuf],
    pattern: &Regex,
    with: &str,
    options: Options,
) -> Result<usize, String> {
    let mut count = 0;
    for path in files {
        let Some(content) = read(path) else {
            continue;
        };
        let mut changed = String::with_capacity(content.len());
        let mut here = 0;
        for line in content.split_inclusive('\n') {
            let text = line.trim_end_matches(['\n', '\r']);
            here += pattern.find_iter(text).count();
            let replaced = match options.regex {
                true => pattern.replace_all(text, with),
                false => pattern.replace_all(text, NoExpand(with)),
            };
            changed.push_str(&replaced);
            changed.push_str(&line[text.len()..]);
        }
        if here > 0 {
            fs::write(path, changed).map_err(|e| format!("{} : {e}", path.display()))?;
            count += here;
        }
    }
    Ok(count)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn project(content: &str) -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.txt");
        fs::write(&path, content).unwrap();
        (dir, path)
    }

    #[test]
    fn replaces_whole_words_and_keeps_line_endings() {
        let (dir, path) = project("aire Aire\r\nairelle $1\n");
        let options = Options {
            word: true,
            ..Options::default()
        };
        let pattern = pattern("aire", options).unwrap();
        assert_eq!(find(dir.path(), &pattern, 10).len(), 1);
        let count = apply(std::slice::from_ref(&path), &pattern, "$1", options).unwrap();
        assert_eq!(count, 2);
        assert_eq!(fs::read_to_string(path).unwrap(), "$1 $1\r\nairelle $1\n");
    }

    #[test]
    fn expressions_reuse_their_groups() {
        let (_dir, path) = project("f(a, b)");
        let options = Options {
            regex: true,
            ..Options::default()
        };
        let re = pattern(r"f\((\w), (\w)\)", options).unwrap();
        apply(std::slice::from_ref(&path), &re, "g($2, $1)", options).unwrap();
        assert_eq!(fs::read_to_string(path).unwrap(), "g(b, a)");
        assert!(pattern("a*", options).is_err());
        assert!(pattern("(", options).is_err());
    }
}

//! Ce qui a changé dans un texte depuis sa dernière version validée, pour les marques de la marge.

use std::{ops::Range, path::Path};

use similar::{Algorithm, DiffOp, capture_diff_slices_deadline};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Added,
    Modified,
    Removed,
}

/// Une zone du texte actuel, en octets ; vide à l'endroit où des lignes ont disparu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mark {
    pub kind: Kind,
    pub range: Range<usize>,
    /// Les lignes concernées dans le texte actuel, et celles qu'elles remplacent.
    pub lines: Range<usize>,
    pub old_lines: Range<usize>,
}

/// La marque d'une ligne (comptée depuis 0). Une suppression se prend de la ligne qui la suit ou
/// qui la précède.
pub fn at_line(marks: &[Mark], line: usize) -> Option<&Mark> {
    marks.iter().find(|m| m.lines.contains(&line)).or_else(|| {
        marks
            .iter()
            .find(|m| m.lines.is_empty() && (m.lines.start == line || m.lines.start == line + 1))
    })
}

/// La première ligne de la modification suivante ou précédente, en repartant du bout du fichier.
pub fn next_line(marks: &[Mark], line: usize, forward: bool) -> Option<usize> {
    let starts = marks.iter().map(|m| m.lines.start);
    if forward {
        let mut after = starts.clone().filter(|&s| s > line);
        after.next().or_else(|| starts.clone().next())
    } else {
        let mut before = starts.clone().filter(|&s| s < line);
        before.next_back().or_else(|| starts.clone().next_back())
    }
}

/// Les lignes du commit qui correspondent à des lignes du texte actuel ; `None` si aucune n'y est.
pub fn committed_lines(marks: &[Mark], lines: Range<usize>) -> Option<Range<usize>> {
    // Où tombe, dans le commit, le début d'une ligne actuelle.
    let map = |line: usize, end: bool| {
        let mut shift = 0isize;
        for mark in marks {
            if mark.lines.end <= line && !(mark.lines.is_empty() && mark.lines.start == line) {
                shift += mark.old_lines.len() as isize - mark.lines.len() as isize;
            } else if mark.lines.start < line {
                return if end {
                    mark.old_lines.end
                } else {
                    mark.old_lines.start
                };
            }
        }
        line.saturating_add_signed(shift)
    };
    let found = map(lines.start, false)..map(lines.end, true);
    (!found.is_empty()).then_some(found)
}

/// Le remplacement, en octets du texte actuel, qui remet les lignes d'une marque comme au commit.
///
/// Les lignes remises prennent les fins de ligne du texte actuel : sous Windows, `git show` rend `\n` là où le fichier
/// a `\r\n`.
pub fn revert(old: &str, new: &str, mark: &Mark) -> (Range<usize>, String) {
    let offset = |text: &str, line: usize| {
        text.split_inclusive('\n')
            .take(line)
            .map(str::len)
            .sum::<usize>()
    };
    let nl = if new.contains("\r\n") { "\r\n" } else { "\n" };
    let converted;
    let old = if nl == "\r\n" && !old.contains("\r\n") {
        converted = old.replace('\n', "\r\n");
        converted.as_str()
    } else {
        old
    };
    let mut range = offset(new, mark.lines.start)..offset(new, mark.lines.end);
    let mut text =
        old[offset(old, mark.old_lines.start)..offset(old, mark.old_lines.end)].to_owned();
    // La dernière ligne d'un fichier n'a pas toujours de fin de ligne.
    if !text.is_empty() && !text.ends_with('\n') && range.end < new.len() {
        text.push_str(nl);
    }
    if !text.is_empty() && range.start == new.len() && !new.is_empty() && !new.ends_with('\n') {
        text.insert_str(0, nl);
    }
    // Retirer les dernières lignes retire aussi la fin de ligne qui les précède, si le commit n'en avait pas.
    if range.end == new.len() && mark.old_lines.is_empty() && !old.ends_with('\n') {
        range.start -= match &new[..range.start] {
            head if head.ends_with("\r\n") => 2,
            head if head.ends_with('\n') => 1,
            _ => 0,
        };
    }
    (range, text)
}

/// Le fichier tel qu'il est dans le dernier commit ; `None` s'il n'y est pas.
pub fn committed(path: &Path) -> Option<String> {
    let name = path.file_name()?.to_str()?;
    let output = crate::platform::command("git")
        .args(["--no-optional-locks", "show", &format!("HEAD:./{name}")])
        .current_dir(path.parent()?)
        .output()
        .ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8(output.stdout).ok())?
}

pub fn marks(old: &str, new: &str) -> Vec<Mark> {
    let lines: Vec<&str> = new.split_inclusive('\n').collect();
    let before: Vec<&str> = old.lines().collect();
    let after: Vec<&str> = new.lines().collect();
    // Le début de chaque ligne du nouveau texte, et sa fin.
    let mut starts = vec![0];
    for line in &lines {
        starts.push(starts[starts.len() - 1] + line.len());
    }
    let span = |from: usize, len: usize| {
        let end = starts[from + len];
        let end = end - usize::from(new[..end].ends_with('\n'));
        starts[from]..end.max(starts[from])
    };
    // Sur un fichier entièrement réécrit, mieux vaut des marques grossières qu'une interface figée.
    let deadline = std::time::Instant::now() + std::time::Duration::from_millis(30);
    capture_diff_slices_deadline(Algorithm::Myers, &before, &after, Some(deadline))
        .into_iter()
        .filter_map(|op| {
            let (kind, old_lines, lines) = match op {
                DiffOp::Equal { .. } => return None,
                DiffOp::Insert {
                    old_index,
                    new_index,
                    new_len,
                } => (
                    Kind::Added,
                    old_index..old_index,
                    new_index..new_index + new_len,
                ),
                DiffOp::Delete {
                    old_index,
                    old_len,
                    new_index,
                } => (
                    Kind::Removed,
                    old_index..old_index + old_len,
                    new_index..new_index,
                ),
                DiffOp::Replace {
                    old_index,
                    old_len,
                    new_index,
                    new_len,
                } => (
                    Kind::Modified,
                    old_index..old_index + old_len,
                    new_index..new_index + new_len,
                ),
            };
            let range = match kind {
                Kind::Removed => starts[lines.start]..starts[lines.start],
                _ => span(lines.start, lines.len()),
            };
            Some(Mark {
                kind,
                range,
                lines,
                old_lines,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn added_modified_and_removed_lines_are_marked() {
        let found = marks("a\nb\nc\nd\n", "a\nB\nc\nx\ny\nd\n");
        let kinds: Vec<_> = found.iter().map(|m| (m.kind, m.range.clone())).collect();
        assert_eq!(kinds, [(Kind::Modified, 2..3), (Kind::Added, 6..9)]);
        assert_eq!(marks("a\nb\nc\n", "a\nc\n")[0].range, 2..2);
        assert!(marks("a\r\nb\r\n", "a\nb\n").is_empty());
    }

    #[test]
    fn reverting_every_mark_restores_the_committed_text() {
        for (old, new) in [
            ("a\nb\nc\nd\n", "a\nB\nc\nx\ny\nd\n"),
            ("a\nb\nc\n", "a\nc\n"),
            ("a\nb", "a"),
            ("a", "a\nb"),
            ("a\nb\n", ""),
        ] {
            let mut text = new.to_owned();
            // De la fin vers le début, les lignes des marques précédentes ne bougent pas.
            for mark in marks(old, new).iter().rev() {
                let (range, put) = revert(old, &text, mark);
                text.replace_range(range, &put);
            }
            assert!(marks(old, &text).is_empty(), "{old:?} {new:?} → {text:?}");
        }
    }

    #[test]
    fn reverting_keeps_the_windows_line_endings_of_the_file() {
        // Le commit (lu par `git show`) a des `\n`, le fichier ouvert des `\r\n`.
        for (old, new, expected) in [
            ("a\nb\nc\n", "a\r\nB\r\nc\r\n", "a\r\nb\r\nc\r\n"),
            ("a\nb\nc\n", "a\r\nc\r\n", "a\r\nb\r\nc\r\n"),
            ("a\nb", "a\r\nb\r\nx", "a\r\nb"),
            ("a\nb", "a\r\nB", "a\r\nb"),
        ] {
            let mut text = new.to_owned();
            for mark in marks(old, new).iter().rev() {
                let (range, put) = revert(old, &text, mark);
                text.replace_range(range, &put);
            }
            assert_eq!(text, expected, "{old:?} {new:?}");
        }
    }

    #[test]
    fn the_change_under_and_around_a_line_is_found() {
        let found = marks("a\nb\nc\nd\n", "A\nb\nd\n");
        assert_eq!(at_line(&found, 0).unwrap().kind, Kind::Modified);
        assert_eq!(at_line(&found, 2).unwrap().kind, Kind::Removed);
        assert_eq!(next_line(&found, 0, true), Some(2));
        assert_eq!(next_line(&found, 0, false), Some(2));
    }

    #[test]
    fn current_lines_are_found_again_in_the_commit() {
        let found = marks("a\nb\nc\n", "x\ny\na\nB\nc\n");
        assert_eq!(committed_lines(&found, 2..3), Some(0..1));
        assert_eq!(committed_lines(&found, 3..5), Some(1..3));
        assert_eq!(committed_lines(&found, 0..2), None);
    }
}

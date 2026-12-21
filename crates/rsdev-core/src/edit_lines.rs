//! Les gestes sur des lignes entières : commenter, dupliquer, déplacer, supprimer.
//!
//! Tout est en octets. Une sélection qui finit au début d'une ligne ne prend pas cette ligne. Les fins de ligne
//! Windows (`\r\n`) sont gardées : le `\r` n'appartient jamais au contenu d'une ligne.

use std::{ops::Range, path::Path};

/// Ce qu'il faut remplacer, par quoi, et la sélection à poser ensuite.
#[derive(Debug, PartialEq, Eq)]
pub struct Change {
    pub range: Range<usize>,
    pub text: String,
    pub selection: Range<usize>,
}

/// Les lignes entières touchées par la sélection, sans la fin de ligne finale (`\r` compris).
fn block(text: &str, selection: &Range<usize>) -> Range<usize> {
    let start = text[..selection.start].rfind('\n').map_or(0, |i| i + 1);
    let mut last = selection.end;
    if last > selection.start && text[..last].ends_with('\n') {
        last -= 1;
    }
    let mut end = text[last..].find('\n').map_or(text.len(), |i| last + i);
    if end > start && text[..end].ends_with('\r') && text[end..].starts_with('\n') {
        end -= 1;
    }
    start..end
}

/// La fin de ligne du fichier : `\r\n` s'il en a, sinon `\n`.
fn newline(text: &str) -> &'static str {
    if text.contains("\r\n") { "\r\n" } else { "\n" }
}

/// La longueur de la fin de ligne qui commence à `at` (0 en fin de texte).
fn ending_after(text: &str, at: usize) -> usize {
    match &text[at..] {
        rest if rest.starts_with("\r\n") => 2,
        rest if rest.starts_with('\n') => 1,
        _ => 0,
    }
}

/// La longueur de la fin de ligne qui finit juste avant `at`.
fn ending_before(text: &str, at: usize) -> usize {
    match &text[..at] {
        head if head.ends_with("\r\n") => 2,
        head if head.ends_with('\n') => 1,
        _ => 0,
    }
}

/// Ce qui ouvre et ferme un commentaire de ligne pour ce fichier.
pub fn comment_marks(path: &Path) -> Option<(&'static str, &'static str)> {
    let name = path.file_name()?.to_str()?;
    let extension = path.extension().and_then(|e| e.to_str()).unwrap_or(name);
    Some(match extension {
        "rs" | "ts" | "tsx" | "js" | "jsx" | "mjs" | "cjs" | "java" | "kt" | "go" | "c" | "h"
        | "cpp" | "hpp" | "cc" | "swift" | "scss" | "less" | "proto" => ("//", ""),
        "py" | "sh" | "zsh" | "bash" | "toml" | "yaml" | "yml" | "rb" | "Makefile"
        | "Dockerfile" | "env" | "properties" | ".gitignore" | ".env" => ("#", ""),
        "sql" | "lua" => ("--", ""),
        "html" | "htm" | "xml" | "svg" | "md" | "vue" => ("<!--", "-->"),
        "css" => ("/*", "*/"),
        _ => return None,
    })
}

/// Commente les lignes, ou les décommente si toutes le sont déjà.
pub fn toggle_comment(text: &str, selection: Range<usize>, (open, close): (&str, &str)) -> Change {
    let range = block(text, &selection);
    let nl = newline(text);
    let lines: Vec<&str> = text[range.clone()].split(nl).collect();
    let written = || lines.iter().filter(|l| !l.trim().is_empty());
    let indent = written()
        .map(|l| l.len() - l.trim_start().len())
        .min()
        .unwrap_or(0);
    let commented = written().count() > 0
        && written().all(|l| l.trim_start().starts_with(open) && l.trim_end().ends_with(close));
    let changed: Vec<String> = lines
        .iter()
        .map(|line| {
            if line.trim().is_empty() {
                return (*line).to_owned();
            }
            if commented {
                let at = line.len() - line.trim_start().len();
                let inner = &line[at + open.len()..];
                let inner = inner.strip_prefix(' ').unwrap_or(inner);
                let inner = match close {
                    "" => inner,
                    close => {
                        let inner = inner.trim_end();
                        let inner = inner.strip_suffix(close).unwrap_or(inner);
                        inner.strip_suffix(' ').unwrap_or(inner)
                    }
                };
                format!("{}{inner}", &line[..at])
            } else {
                let end = match close {
                    "" => String::new(),
                    close => format!(" {close}"),
                };
                format!("{}{open} {}{end}", &line[..indent], &line[indent..])
            }
        })
        .collect();
    let new = changed.join(nl);
    let selection = if selection.is_empty() {
        // Sans sélection, le curseur passe à la ligne suivante : on commente en série.
        let next = range.start + new.len() + ending_after(text, range.end);
        next..next
    } else {
        range.start..range.start + new.len()
    };
    Change {
        range,
        text: new,
        selection,
    }
}

pub fn duplicate(text: &str, selection: Range<usize>) -> Change {
    let range = block(text, &selection);
    let lines = &text[range.clone()];
    let nl = newline(text);
    let by = lines.len() + nl.len();
    Change {
        range: range.end..range.end,
        text: format!("{nl}{lines}"),
        selection: selection.start + by..selection.end + by,
    }
}

pub fn delete(text: &str, selection: Range<usize>) -> Change {
    let mut range = block(text, &selection);
    if range.end < text.len() {
        range.end += ending_after(text, range.end);
    } else if range.start > 0 {
        range.start -= ending_before(text, range.start);
    }
    let at = range.start;
    Change {
        range,
        text: String::new(),
        selection: at..at,
    }
}

/// Échange les lignes avec leur voisine du dessus ou du dessous ; `None` au bord du fichier.
pub fn move_lines(text: &str, selection: Range<usize>, down: bool) -> Option<Change> {
    let range = block(text, &selection);
    let moved = &text[range.clone()];
    let nl = newline(text);
    let (whole, new, start) = if down {
        // Le dernier saut de ligne du fichier ne fait pas une ligne à échanger.
        let next = range.end + ending_after(text, range.end);
        if next == range.end || next >= text.len() {
            return None;
        }
        let after = block(text, &(next..next));
        let other = &text[after.clone()];
        (
            range.start..after.end,
            format!("{other}{nl}{moved}"),
            range.start + other.len() + nl.len(),
        )
    } else {
        if range.start == 0 {
            return None;
        }
        let previous = range.start - ending_before(text, range.start);
        let before = block(text, &(previous..previous));
        let other = &text[before.clone()];
        (
            before.start..range.end,
            format!("{moved}{nl}{other}"),
            before.start,
        )
    };
    let shift = |at: usize| (at + start).saturating_sub(range.start);
    Some(Change {
        range: whole,
        text: new,
        selection: shift(selection.start)..shift(selection.end),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn apply(text: &str, change: &Change) -> String {
        let mut out = text.to_owned();
        out.replace_range(change.range.clone(), &change.text);
        out
    }

    #[test]
    fn comments_go_and_come_back() {
        let text = "fn a() {\n    x();\n\n        y();\n}\n";
        let range = 9..text.len() - 2;
        let on = toggle_comment(text, range, ("//", ""));
        let commented = apply(text, &on);
        assert_eq!(commented, "fn a() {\n    // x();\n\n    //     y();\n}\n");
        let off = toggle_comment(&commented, on.selection, ("//", ""));
        assert_eq!(apply(&commented, &off), text);

        let html = toggle_comment("  <p/>", 0..0, ("<!--", "-->"));
        assert_eq!(html.text, "  <!-- <p/> -->");
        assert_eq!(
            toggle_comment(&html.text, 0..0, ("<!--", "-->")).text,
            "  <p/>"
        );
    }

    #[test]
    fn lines_are_duplicated_moved_and_deleted() {
        let text = "un\ndeux\ntrois\n";
        let change = duplicate(text, 4..4);
        assert_eq!(apply(text, &change), "un\ndeux\ndeux\ntrois\n");
        assert_eq!(change.selection, 9..9);

        let down = move_lines(text, 4..4, true).unwrap();
        assert_eq!(apply(text, &down), "un\ntrois\ndeux\n");
        assert_eq!(down.selection, 10..10);
        let up = move_lines(text, 4..4, false).unwrap();
        assert_eq!(apply(text, &up), "deux\nun\ntrois\n");
        assert_eq!(up.selection, 1..1);
        assert_eq!(move_lines(text, 0..0, false), None);
        assert_eq!(move_lines(text, 9..9, true), None);

        assert_eq!(apply(text, &delete(text, 4..4)), "un\ntrois\n");
        assert_eq!(apply("un\ndeux", &delete("un\ndeux", 4..4)), "un");
    }

    #[test]
    fn windows_line_endings_are_kept() {
        let html = "<p>a</p>\r\n<p>b</p>\r\n";
        let on = toggle_comment(html, 0..0, ("<!--", "-->"));
        let commented = apply(html, &on);
        assert_eq!(commented, "<!-- <p>a</p> -->\r\n<p>b</p>\r\n");
        assert_eq!(on.selection, 19..19);
        let off = toggle_comment(&commented, 0..0, ("<!--", "-->"));
        assert_eq!(apply(&commented, &off), html);
        let both = toggle_comment(html, 0..html.len(), ("//", ""));
        assert_eq!(apply(html, &both), "// <p>a</p>\r\n// <p>b</p>\r\n");

        let text = "a\r\nb\r\nc";
        assert_eq!(
            apply(text, &move_lines(text, 3..3, true).unwrap()),
            "a\r\nc\r\nb"
        );
        assert_eq!(
            apply(text, &move_lines(text, 3..3, false).unwrap()),
            "b\r\na\r\nc"
        );
        assert_eq!(
            apply(text, &move_lines(text, 6..6, false).unwrap()),
            "a\r\nc\r\nb"
        );
        assert_eq!(move_lines(text, 6..6, true), None);
        assert_eq!(move_lines("a\r\nb\r\n", 3..3, true), None);
        let down = move_lines(text, 3..4, true).unwrap();
        assert_eq!(&apply(text, &down)[down.selection], "b");

        let dup = duplicate(text, 6..6);
        assert_eq!(apply(text, &dup), "a\r\nb\r\nc\r\nc");
        assert_eq!(dup.selection, 9..9);
        assert_eq!(apply(text, &delete(text, 3..3)), "a\r\nc");
        assert_eq!(apply(text, &delete(text, 6..6)), "a\r\nb");
    }
}

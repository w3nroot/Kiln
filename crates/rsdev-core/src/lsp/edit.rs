//! Application des modifications proposées par un serveur de langage.

use std::path::{Component, Path, PathBuf};

use lsp_types::{
    DocumentChangeOperation, DocumentChanges, OneOf, Position, ResourceOp, TextDocumentEdit,
    TextEdit, WorkspaceEdit,
};

use super::{Encoding, uri};

/// La position en octets ; la colonne, dans l'unité du serveur, est bornée à la fin de la ligne.
fn offset(text: &str, position: Position, encoding: Encoding) -> usize {
    let mut start = 0;
    for _ in 0..position.line {
        match text[start..].find('\n') {
            Some(i) => start += i + 1,
            None => return text.len(),
        }
    }
    let line = &text[start..];
    let line = &line[..line.find('\n').unwrap_or(line.len())];
    let mut units = 0;
    let column = line.char_indices().find(|(_, c)| {
        let found = units >= position.character as usize;
        units += match encoding {
            Encoding::Utf16 => c.len_utf16(),
            Encoding::Utf32 => 1,
        };
        found
    });
    start + column.map_or(line.len(), |(i, _)| i)
}

/// Applique des modifications dont les positions visent toutes le texte d'origine.
pub fn apply(text: &str, edits: &[TextEdit], encoding: Encoding) -> Result<String, String> {
    let mut ranges: Vec<_> = edits
        .iter()
        .map(|e| {
            (
                offset(text, e.range.start, encoding),
                offset(text, e.range.end, encoding),
                &e.new_text,
            )
        })
        .collect();
    // Tri stable : deux insertions au même point gardent leur ordre.
    ranges.sort_by_key(|r| (r.0, r.1));
    let mut result = String::with_capacity(text.len());
    let mut done = 0;
    for (start, end, new_text) in ranges {
        if start < done || end < start {
            return Err("modifications qui se chevauchent".into());
        }
        result.push_str(&text[done..start]);
        result.push_str(new_text);
        done = end;
    }
    result.push_str(&text[done..]);
    Ok(result)
}

/// Une étape d'une modification proposée, à faire dans l'ordre.
#[derive(Debug, PartialEq)]
pub enum Step {
    Edit(PathBuf, Vec<TextEdit>),
    /// Un fichier vide ; `keep` accepte qu'il existe déjà.
    Create {
        path: PathBuf,
        keep: bool,
    },
    Rename {
        from: PathBuf,
        to: PathBuf,
    },
    Delete(PathBuf),
}

fn path_of(target: &lsp_types::Uri) -> Result<PathBuf, String> {
    uri::to_path(target.as_str()).ok_or_else(|| "fichier hors du disque".into())
}

fn document(edit: TextDocumentEdit) -> Result<Step, String> {
    let edits = edit.edits.into_iter().map(|e| match e {
        OneOf::Left(edit) => edit,
        OneOf::Right(annotated) => annotated.text_edit,
    });
    Ok(Step::Edit(
        path_of(&edit.text_document.uri)?,
        edits.collect(),
    ))
}

fn operation(change: DocumentChangeOperation) -> Result<Step, String> {
    Ok(match change {
        DocumentChangeOperation::Edit(edit) => return document(edit),
        DocumentChangeOperation::Op(ResourceOp::Create(create)) => Step::Create {
            path: path_of(&create.uri)?,
            keep: create
                .options
                .is_some_and(|o| o.ignore_if_exists == Some(true)),
        },
        DocumentChangeOperation::Op(ResourceOp::Rename(rename)) => Step::Rename {
            from: path_of(&rename.old_uri)?,
            to: path_of(&rename.new_uri)?,
        },
        DocumentChangeOperation::Op(ResourceOp::Delete(delete)) => {
            Step::Delete(path_of(&delete.uri)?)
        }
    })
}

pub fn steps(edit: WorkspaceEdit) -> Result<Vec<Step>, String> {
    match edit.document_changes {
        Some(DocumentChanges::Edits(documents)) => documents.into_iter().map(document).collect(),
        Some(DocumentChanges::Operations(changes)) => changes.into_iter().map(operation).collect(),
        None => edit
            .changes
            .into_iter()
            .flatten()
            .map(|(target, edits)| Ok(Step::Edit(path_of(&target)?, edits)))
            .collect(),
    }
}

/// Refuse, avant de toucher à quoi que ce soit, ce qui sortirait du projet ou écraserait un fichier.
///
/// Les modifications de texte restent permises partout : elles s'ouvrent sans être enregistrées.
pub fn check(steps: &[Step], root: &Path) -> Result<(), String> {
    let inside = |path: &Path| {
        let plain = path.components().all(|c| c != Component::ParentDir);
        match plain && path.starts_with(root) && path != root {
            true => Ok(()),
            false => Err(format!("{} est hors du projet", path.display())),
        }
    };
    let free = |path: &Path| match path.symlink_metadata() {
        Ok(_) => Err(format!("{} existe déjà", path.display())),
        Err(_) => Ok(()),
    };
    for step in steps {
        match step {
            Step::Edit(..) => {}
            Step::Create { path, keep } => {
                inside(path)?;
                if !keep {
                    free(path)?;
                }
            }
            Step::Rename { from, to } => {
                inside(from)?;
                inside(to)?;
                free(to)?;
            }
            Step::Delete(path) => inside(path)?,
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use lsp_types::Range;

    fn edit(from: (u32, u32), to: (u32, u32), text: &str) -> TextEdit {
        let range = Range::new(Position::new(from.0, from.1), Position::new(to.0, to.1));
        TextEdit::new(range, text.into())
    }

    #[test]
    fn utf16_columns_count_surrogate_pairs() {
        let edits = [edit((0, 3), (0, 4), "b")];
        assert_eq!(apply("😀 a", &edits, Encoding::Utf16).unwrap(), "😀 b");
    }

    #[test]
    fn positions_refer_to_the_original_text() {
        let text = "été a\nb a\n";
        let edits = [edit((1, 2), (1, 3), "x"), edit((0, 4), (0, 5), "long")];
        assert_eq!(
            apply(text, &edits, Encoding::Utf32).unwrap(),
            "été long\nb x\n"
        );
        let inserts = [
            edit((0, 0), (0, 0), "1"),
            edit((0, 0), (0, 0), "2"),
            edit((9, 0), (9, 0), "3"),
        ];
        assert_eq!(apply("a", &inserts, Encoding::Utf32).unwrap(), "12a3");
        assert!(
            apply(
                text,
                &[edit((0, 0), (0, 3), ""), edit((0, 1), (0, 2), "")],
                Encoding::Utf32
            )
            .is_err()
        );
    }

    #[test]
    fn files_are_created_only_inside_the_project() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::write(root.join("a"), "").unwrap();
        let create = |path: PathBuf| [Step::Create { path, keep: false }];
        assert!(check(&create(root.join("b")), root).is_ok());
        assert!(check(&create(root.join("a")), root).is_err());
        assert!(check(&create(root.join("../b")), root).is_err());
        assert!(check(&[Step::Delete(root.to_path_buf())], root).is_err());
        assert!(check(&[Step::Delete("/etc/hosts".into())], root).is_err());
    }
}

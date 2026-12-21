//! Commenter, dupliquer, déplacer et supprimer des lignes, plusieurs curseurs et extraits de code dans l'éditeur actif.

use rsdev_core::edit_lines::{self, Change};

use super::gitmore::GitChoice;
use super::*;

#[derive(Clone, Copy)]
pub(super) enum LineEdit {
    Comment,
    Duplicate,
    Delete,
    Up,
    Down,
}

impl Workspace {
    /// Plusieurs curseurs : ajoute l'occurrence suivante du mot ou du texte sélectionné (⌃G), ou toutes (⌃⌘G).
    pub(super) fn select_occurrences(&mut self, all: bool, cx: &mut Context<Self>) {
        let Some(tab) = self.tabs.get(self.active) else {
            return;
        };
        let editor = tab.editor.clone();
        let (text, current) = {
            let state = editor.read(cx);
            (
                state.text().to_string(),
                state
                    .selections()
                    .into_iter()
                    .map(|(range, _)| range)
                    .collect::<Vec<_>>(),
            )
        };
        // L'active est en premier ; l'ordre d'ajout est celui du texte, la dernière posée en dernier.
        let mut ordered = current.clone();
        ordered.sort_by_key(|r| r.start);
        let found = if all {
            let first = current.first().cloned().unwrap_or(0..0);
            rsdev_core::occurrence::every(&text, &first)
        } else {
            rsdev_core::occurrence::next(&text, &ordered)
                .into_iter()
                .collect()
        };
        if found.is_empty() {
            return self.report("Aucune autre occurrence", cx);
        }
        editor.update(cx, |state, cx| {
            if all {
                state.set_selections(found.iter().map(|r| (r.clone(), false)).collect(), cx);
            } else {
                for range in found {
                    if ordered.len() == 1 && ordered[0].is_empty() {
                        // Le premier appui choisit le mot sous le curseur.
                        state.set_selected_range(range, cx);
                    } else {
                        state.add_selection(range, cx);
                    }
                }
            }
        });
    }

    /// ⌃J : développe l'extrait dont le préfixe vient d'être tapé, sinon propose les extraits du langage du fichier.
    pub(super) fn snippet_command(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.tabs.get(self.active) else {
            return;
        };
        let language = rsdev_core::language::language_for(tab.document.path());
        let snippets = rsdev_core::snippets::available_with(
            language,
            self.root.as_deref(),
            &self.plugin_snippet_files(),
        );
        if snippets.is_empty() {
            return self.report("Aucun extrait de code pour ce type de fichier", cx);
        }
        let (text, selection) = {
            let state = tab.editor.read(cx);
            (state.text().to_string(), state.selected_range())
        };
        if let Some((snippet, start)) = selection
            .is_empty()
            .then(|| rsdev_core::snippets::prefix_before(&text, selection.start, &snippets))
            .flatten()
        {
            let prefix = snippet.prefix.clone();
            return self.insert_snippet(&prefix, Some(start..selection.start), window, cx);
        }
        let items = snippets
            .iter()
            .map(|s| (s.prefix.clone(), s.prefix.clone(), s.description.clone()))
            .collect();
        self.choose_from(
            GitChoice::Snippet,
            "Insérer un extrait de code…",
            items,
            "Aucun extrait de code",
            window,
            cx,
        );
    }

    /// Insère l'extrait de préfixe `prefix` à la place de `replace` (le préfixe tapé) ou de la sélection. Les arrêts de
    /// même numéro deviennent autant de curseurs, le texte proposé y étant sélectionné.
    pub(super) fn insert_snippet(
        &mut self,
        prefix: &str,
        replace: Option<std::ops::Range<usize>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(tab) = self.tabs.get(self.active) else {
            return;
        };
        let language = rsdev_core::language::language_for(tab.document.path());
        let Some(snippet) = rsdev_core::snippets::available_with(
            language,
            self.root.as_deref(),
            &self.plugin_snippet_files(),
        )
        .into_iter()
        .find(|s| s.prefix == prefix) else {
            return;
        };
        let editor = tab.editor.clone();
        let tab_size = self.tab_size();
        let tab_text = if tab_size.hard_tabs {
            "\t".to_owned()
        } else {
            " ".repeat(tab_size.tab_size)
        };
        let (text, selection) = {
            let state = editor.read(cx);
            (state.text().to_string(), state.selected_range())
        };
        let range = replace.unwrap_or(selection);
        // L'indentation de la ligne où l'on insère, reprise sur les lignes suivantes.
        let line_start = text[..range.start].rfind('\n').map_or(0, |i| i + 1);
        let indent: String = text[line_start..range.start]
            .chars()
            .take_while(|c| *c == ' ' || *c == '\t')
            .collect();
        let expansion = rsdev_core::snippets::expand(&snippet.body, &indent, &tab_text);
        let start = range.start;
        let tab_index = self.active;
        editor.update(cx, |state, cx| {
            // Passer par la saisie garde l'annulation (⌘Z).
            state.set_selected_range(range, cx);
            state.replace(expansion.text.clone(), window, cx);
            let cursors: Vec<_> = expansion
                .cursors
                .iter()
                .map(|r| (start + r.start..start + r.end, false))
                .collect();
            state.set_selections(cursors, cx);
        });
        // Tab passe à l'arrêt suivant tant qu'il en reste ; la longueur sert à suivre ce que l'on tape.
        let length = editor.read(cx).text().len();
        self.snippet_session =
            rsdev_core::snippets::Session::new(&expansion, start, length).map(|s| (tab_index, s));
        cx.notify();
    }

    /// Tab pendant la visite d'un extrait : passe au groupe d'arrêts suivant.
    pub(super) fn snippet_next(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        let Some((tab_index, mut session)) = self.snippet_session.take() else {
            return;
        };
        let Some(tab) = self
            .tabs
            .get(tab_index)
            .filter(|_| tab_index == self.active)
        else {
            return cx.notify();
        };
        let editor = tab.editor.clone();
        let length = editor.read(cx).text().len();
        let Some((ranges, last)) = session.advance(length) else {
            return cx.notify();
        };
        editor.update(cx, |state, cx| {
            state.set_selections(ranges.into_iter().map(|r| (r, false)).collect(), cx);
        });
        if !last {
            self.snippet_session = Some((tab_index, session));
        }
        cx.notify();
    }

    /// Échap pendant la visite d'un extrait : on s'arrête là, le curseur reste où il est.
    pub(super) fn snippet_end(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.snippet_session = None;
        cx.notify();
    }

    pub(super) fn edit_lines(
        &mut self,
        kind: LineEdit,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(tab) = self.tabs.get(self.active) else {
            return;
        };
        let path = tab.document.path().to_path_buf();
        let editor = tab.editor.clone();
        let change = {
            let state = editor.read(cx);
            let text = state.text().to_string();
            let selection = state.selected_range();
            match kind {
                LineEdit::Comment => match edit_lines::comment_marks(&path) {
                    Some(marks) => Some(edit_lines::toggle_comment(&text, selection, marks)),
                    None => return self.report("Pas de commentaire pour ce type de fichier", cx),
                },
                LineEdit::Duplicate => Some(edit_lines::duplicate(&text, selection)),
                LineEdit::Delete => Some(edit_lines::delete(&text, selection)),
                LineEdit::Up => edit_lines::move_lines(&text, selection, false),
                LineEdit::Down => edit_lines::move_lines(&text, selection, true),
            }
        };
        let Some(Change {
            range,
            text,
            selection,
        }) = change
        else {
            return;
        };
        // Passer par la saisie garde l'annulation (⌘Z).
        editor.update(cx, |editor, cx| {
            editor.set_selected_range(range, cx);
            editor.replace(text, window, cx);
            editor.set_selected_range(selection, cx);
        });
    }
}

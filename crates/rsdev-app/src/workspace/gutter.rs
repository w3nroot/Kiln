//! Les lignes ajoutées, modifiées et retirées depuis le dernier commit, dans la marge.

use gpui_kit::component::input::GutterDecoration;
use rsdev_core::changes::{self, Kind};

use super::*;

impl Workspace {
    /// Les modifications du fichier actif, avec son texte et la ligne du curseur.
    fn changes_here(&self, cx: &App) -> Option<(Vec<changes::Mark>, &str, SharedString, u32)> {
        let tab = self.tabs.get(self.active)?;
        let old = self.committed.get(tab.document.path())?;
        let editor = tab.editor.read(cx);
        let text = editor.value();
        let line = editor.cursor_position().line;
        Some((changes::marks(old, &text), old, text, line))
    }

    /// L'historique Git du fichier actif, ou des lignes sélectionnées.
    pub(super) fn show_file_history(
        &mut self,
        selection: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(tab) = self.tabs.get(self.active) else {
            return self.report("Ouvrez un fichier pour voir son historique", cx);
        };
        let path = tab.document.path().to_path_buf();
        let lines = if selection {
            let editor = tab.editor.read(cx);
            let text = editor.value();
            let chosen = editor.selected_range();
            let line = |offset: usize| text[..offset].matches('\n').count();
            // Une sélection qui finit en début de ligne ne prend pas cette ligne.
            let last = line(chosen.end.saturating_sub(usize::from(!chosen.is_empty())));
            let old = self.committed.get(&path);
            let found = old.and_then(|old| {
                changes::committed_lines(&changes::marks(old, &text), line(chosen.start)..last + 1)
            });
            match found {
                Some(found) => Some(found),
                None => return self.report("Ces lignes ne sont encore dans aucun commit", cx),
            }
        } else {
            None
        };
        if self.commit.is_none() {
            self.toggle_commit(window, cx);
        }
        if let Some((view, _)) = &self.commit {
            view.update(cx, |view, cx| view.show_file_history(path, lines, cx));
        }
    }

    pub(super) fn go_to_change(
        &mut self,
        forward: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let target = self
            .changes_here(cx)
            .and_then(|(marks, _, _, line)| changes::next_line(&marks, line as usize, forward));
        let (Some(line), Some(tab)) = (target, self.tabs.get(self.active)) else {
            return self.report("Aucune modification depuis le dernier commit", cx);
        };
        tab.editor.update(cx, |editor, cx| {
            editor.set_cursor_position(Position::new(line as u32, 0), window, cx)
        });
        cx.notify();
    }

    /// Remet les lignes sous le curseur comme dans le dernier commit ; ⌘Z les rend.
    pub(super) fn revert_change(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let change = self.changes_here(cx).and_then(|(marks, old, text, line)| {
            let mark = changes::at_line(&marks, line as usize)?;
            Some(changes::revert(old, &text, mark))
        });
        let (Some((range, text)), Some(tab)) = (change, self.tabs.get(self.active)) else {
            return self.report("Aucune modification sur cette ligne", cx);
        };
        tab.editor.update(cx, |editor, cx| {
            let start = range.start;
            editor.set_selected_range(range, cx);
            editor.replace(text, window, cx);
            editor.set_selected_range(start..start, cx);
        });
    }

    pub(super) fn mark_changes(&mut self, path: &Path, cx: &mut Context<Self>) {
        let Some(tab) = self.tabs.iter().find(|t| t.document.path() == path) else {
            return;
        };
        let decorations = match self.committed.get(path) {
            Some(old) => changes::marks(old, &tab.editor.read(cx).value())
                .into_iter()
                .map(|mark| {
                    let color = match mark.kind {
                        Kind::Added => cx.theme().success,
                        Kind::Modified => cx.theme().info,
                        Kind::Removed => cx.theme().danger,
                    };
                    GutterDecoration::new(mark.range).with_color(color)
                })
                .collect(),
            None => Vec::new(),
        };
        tab.changes.set(decorations, cx);
    }
}

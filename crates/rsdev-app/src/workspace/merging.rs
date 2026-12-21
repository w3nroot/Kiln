//! Fusionner, mettre de côté, et résoudre les conflits dans l'éditeur.

use rsdev_core::merge::{self, Keep};

use super::*;

impl Workspace {
    /// La racine, si le dépôt peut être modifié sans écraser une saisie en cours.
    pub(super) fn repository(&mut self, cx: &mut Context<Self>) -> Option<PathBuf> {
        if self.git.branch.is_empty() {
            self.report("Ce dossier n'est pas un dépôt Git", cx);
            return None;
        }
        if self.tabs.iter().any(|t| t.modified) {
            self.report("Enregistrez d'abord les fichiers modifiés (⌥⌘S)", cx);
            return None;
        }
        self.root.clone()
    }

    pub(super) fn after_git(
        &mut self,
        result: Result<String, String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Les fichiers disparus ne restent pas ouverts.
        while let Some(ix) = self.tabs.iter().position(|t| !t.document.path().exists()) {
            self.close(ix, window, cx);
        }
        self.refresh_from_disk(window, cx);
        match result {
            Ok(summary) => self.report(summary, cx),
            Err(error) => {
                let first = error.lines().find(|l| l.starts_with("CONFLICT"));
                let line = first.or_else(|| error.lines().next()).unwrap_or_default();
                self.report(format!("Git : {line}"), cx);
            }
        }
    }

    pub(super) fn choose_merge(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(root) = self.repository(cx) else {
            return;
        };
        let others: Vec<_> = git::branches(&root)
            .into_iter()
            .filter(|(_, current)| !current)
            .collect();
        if others.is_empty() {
            return self.report("Il n'y a pas d'autre branche à fusionner", cx);
        }
        self.show_palette(Palette::merge, others, window, cx);
    }

    pub(super) fn choose_rebase(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(root) = self.repository(cx) else {
            return;
        };
        let others: Vec<_> = git::branches(&root)
            .into_iter()
            .filter(|(_, current)| !current)
            .collect();
        if others.is_empty() {
            return self.report("Il n'y a pas d'autre branche", cx);
        }
        self.show_palette(Palette::rebase, others, window, cx);
    }

    /// Crée une branche sur le commit choisi dans le journal, et s'y place.
    pub(super) fn branch_at(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(hash), Some(root)) = (self.branch_from.take(), self.repository(cx)) else {
            return;
        };
        let result = git::create_branch(&root, name, &hash).map(|()| format!("Branche {name}"));
        self.after_git(result, window, cx);
    }

    pub(super) fn stash(&mut self, pop: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(root) = self.repository(cx) else {
            return;
        };
        let result = if pop {
            merge::unstash(&root).map(|_| "Travail repris".to_owned())
        } else {
            merge::stash(&root)
        };
        self.after_git(result, window, cx);
    }

    /// Le fichier actif porte des marques de conflit.
    pub(super) fn conflicted(&self, cx: &App) -> bool {
        self.tabs
            .get(self.active)
            .is_some_and(|tab| merge::has_conflict(&tab.editor.read(cx).value()))
    }

    /// Garde un côté du conflit sous le curseur. Le fichier reste à enregistrer.
    pub(super) fn resolve_conflict(
        &mut self,
        keep: Keep,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(editor) = self.active_editor() else {
            return;
        };
        let (text, line) = {
            let editor = editor.read(cx);
            (editor.value(), editor.cursor_position().line)
        };
        let Some(resolved) = merge::resolve(&text, line as usize, keep) else {
            return self.report("Aucun conflit à partir de cette ligne", cx);
        };
        editor.update(cx, |editor, cx| {
            let cursor = editor.cursor_position();
            editor.set_selected_range(0..editor.text().len(), cx);
            editor.replace(resolved, window, cx);
            editor.set_cursor_position(cursor, window, cx);
        });
        self.on_edit(&editor, cx);
    }

    /// Les boutons montrés au-dessus d'un fichier en conflit.
    pub(super) fn render_conflict_bar(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        if !self.conflicted(cx) {
            return None;
        }
        let button = |id: &'static str, label: &'static str, keep, cx: &mut Context<Self>| {
            Button::new(id).label(label).xsmall().on_click(
                cx.listener(move |this, _, window, cx| this.resolve_conflict(keep, window, cx)),
            )
        };
        Some(
            h_flex()
                .flex_shrink_0()
                .px_2()
                .py_1()
                .gap_2()
                .text_xs()
                .bg(cx.theme().warning.opacity(0.15))
                .child("Conflit sous le curseur :")
                .child(button("keep-ours", "Garder le nôtre", Keep::Ours, cx))
                .child(button("keep-theirs", "Garder le leur", Keep::Theirs, cx))
                .child(button("keep-both", "Garder les deux", Keep::Both, cx)),
        )
    }
}

//! Remplacer dans le projet sans écraser ce qui n'est pas enregistré.

use super::*;

impl Workspace {
    pub(super) fn show_replace(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.root.is_none() {
            return self.report("Ouvrez d'abord un dossier", cx);
        }
        self.commit = None;
        self.palette = None;
        self.panel = Some(Panel::Replace);
        self.replace.update(cx, |view, cx| {
            view.refresh(cx);
            view.focus(window, cx);
        });
        cx.notify();
    }

    pub(super) fn replace_in(
        &mut self,
        files: &[PathBuf],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let unsaved = self
            .tabs
            .iter()
            .any(|t| t.modified && files.iter().any(|f| f == t.document.path()));
        if unsaved {
            return self.report(
                "Enregistrez d'abord les fichiers ouverts concernés (⌥⌘S)",
                cx,
            );
        }
        // Le remplacement écrit directement : l'historique local garde de quoi revenir.
        for file in files {
            if let Ok(text) = std::fs::read_to_string(file) {
                self.keep_version(file, &text, cx);
            }
        }
        let message = match self.replace.update(cx, |view, cx| view.apply(files, cx)) {
            Ok(count) => format!("{count} occurrence(s) remplacée(s)"),
            Err(error) => error,
        };
        self.refresh_from_disk(window, cx);
        self.replace.update(cx, |view, cx| view.refresh(cx));
        self.report(message, cx);
    }
}

//! Garder les versions enregistrées et en reprendre une.

use rsdev_core::history;

use super::*;

impl Workspace {
    /// À côté du fichier d'état ; les tests, sans état, n'écrivent rien.
    fn history_store(&self) -> Option<PathBuf> {
        Some(self.store.as_ref()?.parent()?.join("history"))
    }

    pub(super) fn keep_version(&mut self, path: &Path, text: &str, cx: &mut Context<Self>) {
        let Some(store) = self.history_store() else {
            return;
        };
        if let Err(error) = history::record(&store, path, text) {
            self.report(format!("Historique local : {error}"), cx);
        }
    }

    pub(super) fn show_local_history(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(store), Some(tab)) = (self.history_store(), self.tabs.get(self.active)) else {
            return self.report("Ouvrez un fichier pour voir son historique", cx);
        };
        let versions = history::versions(&store, tab.document.path());
        if versions.is_empty() {
            return self.report("Aucune version gardée pour ce fichier", cx);
        }
        self.show_palette(Palette::history, versions, window, cx);
    }

    /// Met une ancienne version dans l'éditeur, sans l'enregistrer : ⌘Z revient en arrière.
    pub(super) fn load_version(
        &mut self,
        version: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(editor) = self.active_editor() else {
            return;
        };
        let text = match std::fs::read_to_string(version) {
            Ok(text) => text,
            Err(error) => return self.report(format!("Historique local : {error}"), cx),
        };
        editor.update(cx, |editor, cx| {
            let cursor = editor.cursor_position();
            editor.set_selected_range(0..editor.text().len(), cx);
            editor.replace(text, window, cx);
            editor.set_cursor_position(cursor, window, cx);
        });
        self.on_edit(&editor, cx);
        self.report("Version reprise, non enregistrée (⌘Z pour revenir)", cx);
    }
}

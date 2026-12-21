//! L'éditeur scindé : deux fichiers côte à côte.
//!
//! Le volet actif est toujours `self.active`, sur lequel portent les actions. L'autre volet est
//! retenu par son chemin ; y cliquer échange les rôles sans déplacer les fichiers à l'écran.

use super::*;

pub(super) struct Split {
    path: PathBuf,
    /// L'autre volet est à droite de l'actif.
    on_right: bool,
}

impl Workspace {
    pub(super) fn active_path(&self) -> Option<PathBuf> {
        Some(self.tabs.get(self.active)?.document.path().to_path_buf())
    }

    /// Scinde en envoyant le fichier actif à droite, ou réunit les deux volets.
    pub(super) fn toggle_split(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.split.take().is_some() {
            return cx.notify();
        }
        let active = self.active_path();
        // À gauche reste le fichier consulté juste avant.
        let other = self
            .recent_files
            .iter()
            .find(|path| {
                Some(*path) != active.as_ref()
                    && self.tabs.iter().any(|t| t.document.path() == *path)
            })
            .cloned();
        match other {
            Some(path) => {
                self.split = Some(Split {
                    path,
                    on_right: false,
                });
                self.focus_editor(window, cx);
            }
            None => self.report("Ouvrez un second fichier pour scinder l'éditeur", cx),
        }
    }

    /// Fermer le fichier de l'autre volet réunit les deux.
    pub(super) fn forget_pane(&mut self, closed: &Path) {
        if self
            .split
            .as_ref()
            .is_some_and(|split| split.path == closed)
        {
            self.split = None;
        }
    }

    /// Avant que `next` devienne actif : s'il était dans l'autre volet, les rôles s'échangent.
    pub(super) fn keep_panes(&mut self, next: &Path) {
        let previous = self.active_path();
        if let (Some(split), Some(previous)) = (&mut self.split, previous)
            && split.path == next
            && previous != next
        {
            split.path = previous;
            split.on_right = !split.on_right;
        }
    }

    /// Le volet qui reçoit le clavier devient l'actif.
    pub(super) fn focus_pane(
        &mut self,
        editor: &Entity<EditorState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(split) = &self.split else { return };
        if let Some(ix) = self.tabs.iter().position(|t| &t.editor == editor)
            && ix != self.active
            && self.tabs[ix].document.path() == split.path
        {
            self.activate(ix, window, cx);
        }
    }

    /// Les deux éditeurs côte à côte, si la vue est scindée.
    pub(super) fn render_panes(&self, code: AnyElement) -> AnyElement {
        let other = self.split.as_ref().and_then(|split| {
            let tab = self
                .tabs
                .iter()
                .enumerate()
                .find(|(ix, t)| *ix != self.active && t.document.path() == split.path)?;
            Some((tab.1.editor.clone(), split.on_right))
        });
        let Some((editor, on_right)) = other else {
            return code;
        };
        let other = Editor::new(&editor)
            .h_full()
            .bordered(false)
            .into_any_element();
        let (left, right) = match on_right {
            true => (code, other),
            false => (other, code),
        };
        h_resizable("split-editor")
            .child(resizable_panel().child(left))
            .child(resizable_panel().child(right))
            .into_any_element()
    }
}

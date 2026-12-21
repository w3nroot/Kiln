//! Créer et déplacer des fichiers du projet.

use rsdev_core::workspace;

use super::*;

impl Workspace {
    /// Demande un chemin, prérempli avec le dossier ou le nom du fichier actif.
    pub(super) fn ask_path(&mut self, mode: Mode, window: &mut Window, cx: &mut Context<Self>) {
        let Some(root) = self.root.clone() else {
            return self.report("Ouvrez d'abord un dossier (⌘O)", cx);
        };
        self.moving = None;
        let active = self
            .tabs
            .get(self.active)
            .and_then(|t| t.document.path().strip_prefix(&root).ok())
            .map(|p| p.to_string_lossy().into_owned());
        let value = match (mode, active) {
            (Mode::MoveFile, Some(path)) => path,
            (Mode::MoveFile, None) => {
                return self.report("Ouvrez le fichier à renommer", cx);
            }
            (_, Some(path)) => path
                .rfind('/')
                .map_or_else(String::new, |i| path[..=i].to_owned()),
            (_, None) => String::new(),
        };
        self.show_palette(Palette::path, (mode, value), window, cx);
    }

    pub(super) fn use_path(
        &mut self,
        mode: Mode,
        name: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(root) = self.root.clone() else {
            return;
        };
        if mode == Mode::MoveFile {
            let active = self.tabs.get(self.active).map(|t| t.document.path());
            let from = self.moving.take().or(active.map(Path::to_path_buf));
            if let Some(from) = from {
                self.move_path(from, name, window, cx);
            }
        } else {
            match workspace::create(&root, name) {
                Ok(path) if path.is_file() => self.open_at(path, None, window, cx),
                Ok(_) => self.report(format!("Dossier {name} créé"), cx),
                Err(error) => self.report(format!("{name} : {error}"), cx),
            }
        }
        self.refresh_tree(cx);
        self.refresh_git(cx);
    }
}

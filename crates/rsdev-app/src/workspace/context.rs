//! Le menu contextuel de l'arbre, l'aperçu Markdown et la liste des TODO.

use rsdev_core::{search, workspace};

use super::*;

impl Workspace {
    fn relative(&self, path: &Path) -> String {
        self.root
            .as_ref()
            .and_then(|r| path.strip_prefix(r).ok())
            .unwrap_or(path)
            .to_string_lossy()
            .into_owned()
    }

    /// Nouveau fichier dans le dossier visé par le menu.
    pub(super) fn tree_new_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(target) = self.target.clone() else {
            return;
        };
        let dir = match target.is_dir() {
            true => target.as_path(),
            false => target.parent().unwrap_or(&target),
        };
        let mut value = self.relative(dir);
        if !value.is_empty() {
            value.push('/');
        }
        self.show_palette(Palette::path, (Mode::NewFile, value), window, cx);
    }

    pub(super) fn tree_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(target) = self.target.clone() else {
            return;
        };
        self.moving = Some(target.clone());
        let value = self.relative(&target);
        self.show_palette(Palette::path, (Mode::MoveFile, value), window, cx);
    }

    pub(super) fn tree_copy_path(&mut self, cx: &mut Context<Self>) {
        if let Some(target) = &self.target {
            let text = target.display().to_string();
            cx.write_to_clipboard(ClipboardItem::new_string(text));
            self.report("Chemin copié", cx);
        }
    }

    pub(super) fn tree_reveal(&mut self, cx: &mut Context<Self>) {
        if let Some(target) = &self.target {
            cx.reveal_path(target);
        }
    }

    /// Les onglets ouverts sous `path` (ou `path` lui-même).
    fn tabs_under(&self, path: &Path) -> Vec<PathBuf> {
        self.tabs
            .iter()
            .map(|t| t.document.path())
            .filter(|p| p.starts_with(path))
            .map(Path::to_path_buf)
            .collect()
    }

    fn has_unsaved_under(&self, path: &Path) -> bool {
        self.tabs
            .iter()
            .any(|t| t.modified && t.document.path().starts_with(path))
    }

    pub(super) fn close_path(&mut self, path: &Path, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(ix) = self.tabs.iter().position(|t| t.document.path() == path) {
            self.close(ix, window, cx);
        }
        self.recent_files.retain(|p| p != path);
        for server in self.servers.values_mut() {
            server.diagnostics.remove(path);
        }
    }

    /// Déplace un fichier ou un dossier, et rouvre ses onglets à leur nouvelle place.
    pub(super) fn move_path(
        &mut self,
        from: PathBuf,
        name: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(root) = self.root.clone() else {
            return;
        };
        if self.has_unsaved_under(&from) {
            return self.report("Enregistrez avant de renommer", cx);
        }
        let open = self.tabs_under(&from);
        match workspace::rename(&root, &from, name) {
            Ok(to) => {
                for path in open {
                    self.close_path(&path, window, cx);
                    let moved = match path.strip_prefix(&from) {
                        Ok(rest) if rest.as_os_str().is_empty() => to.clone(),
                        Ok(rest) => to.join(rest),
                        Err(_) => continue,
                    };
                    self.open_file(moved, window, cx);
                }
            }
            Err(error) => self.report(format!("{name} : {error}"), cx),
        }
    }

    pub(super) fn tree_delete(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(root), Some(target)) = (self.root.clone(), self.target.clone()) else {
            return;
        };
        if self.has_unsaved_under(&target) {
            return self.report("Des fichiers à supprimer ne sont pas enregistrés", cx);
        }
        let answer = window.prompt(
            PromptLevel::Warning,
            &format!("Mettre « {} » à la corbeille ?", self.relative(&target)),
            None,
            &["Mettre à la corbeille", "Annuler"],
            cx,
        );
        cx.spawn_in(window, async move |this, cx| {
            if answer.await != Ok(0) {
                return;
            }
            this.update_in(cx, |this, window, cx| {
                let open = this.tabs_under(&target);
                match workspace::discard(&root, &target) {
                    Ok(()) => {
                        for path in open {
                            this.close_path(&path, window, cx);
                        }
                    }
                    Err(error) => this.report(format!("Suppression impossible : {error}"), cx),
                }
                this.refresh_tree(cx);
                this.refresh_git(cx);
            })
            .ok();
        })
        .detach();
    }

    pub(super) fn find_todos(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(root) = self.root.clone() else {
            return;
        };
        let found = search::todos(&root, 200);
        if found.is_empty() {
            return self.report("Aucun TODO ni FIXME dans le projet", cx);
        }
        self.show_palette(Palette::usages, found, window, cx);
    }

    pub(super) fn toggle_preview(&mut self, cx: &mut Context<Self>) {
        self.preview = !self.preview;
        cx.notify();
    }
}

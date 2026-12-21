//! Aller de problème en problème, enregistrer en quittant la fenêtre, ouvrir un brouillon.

use lsp_types::DiagnosticSeverity as Severity;

use super::*;

impl Workspace {
    /// Les erreurs et avertissements du projet, dans l'ordre des fichiers et des lignes.
    fn problems(&self) -> Vec<(PathBuf, u32, u32, String)> {
        let mut found: Vec<_> = self
            .servers
            .values()
            .flat_map(|s| &s.diagnostics)
            .flat_map(|(path, diagnostics)| {
                diagnostics
                    .iter()
                    .filter(|d| matches!(d.severity, Some(Severity::ERROR | Severity::WARNING)))
                    .map(move |d| {
                        let at = d.range.start;
                        (path.clone(), at.line, at.character, d.message.clone())
                    })
            })
            .collect();
        found.sort();
        found
    }

    /// Le problème suivant (ou précédent) à partir du curseur, en revenant au début à la fin.
    pub(super) fn jump_to_problem(
        &mut self,
        forward: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let problems = self.problems();
        let here = self.tabs.get(self.active).map(|tab| {
            let at = tab.editor.read(cx).cursor_position();
            (tab.document.path().to_path_buf(), at.line, at.character)
        });
        let after = |p: &&(PathBuf, u32, u32, String)| {
            here.as_ref().is_none_or(|h| {
                let position = (&p.0, p.1, p.2);
                match forward {
                    true => position > (&h.0, h.1, h.2),
                    false => position < (&h.0, h.1, h.2),
                }
            })
        };
        let next = match forward {
            true => problems.iter().find(after).or(problems.first()),
            false => problems.iter().rev().find(after).or(problems.last()),
        };
        let Some((path, line, column, message)) = next.cloned() else {
            return self.report("Aucun problème signalé", cx);
        };
        self.open_at(path, Some((line, column)), window, cx);
        self.report(message.lines().next().unwrap_or_default().to_owned(), cx);
    }

    /// Enregistre ce qui peut l'être sans écraser une version plus récente du disque.
    pub(super) fn autosave(&mut self, cx: &mut Context<Self>) {
        self.sync_settings();
        if !self.state.autosave {
            return;
        }
        for ix in 0..self.tabs.len() {
            if !self.tabs[ix].modified {
                continue;
            }
            let text = self.tabs[ix].editor.read(cx).value();
            let path = self.tabs[ix].document.path().to_path_buf();
            let before = self.tabs[ix].document.saved_text().to_owned();
            match self.tabs[ix].document.save(&text, false) {
                Ok(()) => {
                    self.tabs[ix].modified = false;
                    self.keep_version(&path, &before, cx);
                    self.keep_version(&path, &text, cx);
                    self.sync_saved(&path);
                }
                Err(error) => self.report(format!("{} : {error}", path.display()), cx),
            }
        }
        self.refresh_git(cx);
    }

    pub(super) fn remember_closed(&mut self, path: PathBuf) {
        self.closed.retain(|p| *p != path);
        self.closed.push(path);
        let excess = self.closed.len().saturating_sub(20);
        self.closed.drain(..excess);
    }

    /// Rouvre le dernier fichier fermé qui existe encore et n'est pas déjà ouvert.
    pub(super) fn reopen_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        while let Some(path) = self.closed.pop() {
            if path.is_file() && !self.tabs.iter().any(|t| t.document.path() == path) {
                return self.open_file(path, window, cx);
            }
        }
        self.report("Aucun fichier à rouvrir", cx);
    }

    /// Ferme tous les onglets, sauf le courant si `keep`. Un fichier non enregistré reste ouvert.
    pub(super) fn close_others(&mut self, keep: bool, window: &mut Window, cx: &mut Context<Self>) {
        let kept = self
            .tabs
            .get(self.active)
            .filter(|_| keep)
            .map(|t| t.document.path().to_path_buf());
        let closing: Vec<PathBuf> = self
            .tabs
            .iter()
            .filter(|t| !t.modified && Some(t.document.path()) != kept.as_deref())
            .map(|t| t.document.path().to_path_buf())
            .collect();
        for path in closing {
            self.close_path(&path, window, cx);
        }
        if let Some(ix) = self
            .tabs
            .iter()
            .position(|t| Some(t.document.path()) == kept.as_deref())
        {
            self.activate(ix, window, cx);
        }
        if self.tabs.iter().any(|t| t.modified) {
            self.report("Les fichiers non enregistrés restent ouverts", cx);
        }
    }

    /// Du composant à son gabarit, son style, son test, et retour.
    pub(super) fn open_related(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.tabs.get(self.active) else {
            return;
        };
        match rsdev_core::related::next(tab.document.path()) {
            Some(path) => self.open_file(path, window, cx),
            None => self.report("Aucun fichier lié", cx),
        }
    }

    /// Un brouillon : un fichier hors du projet, pour essayer quelque chose.
    pub(super) fn new_scratch(
        &mut self,
        extension: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let extension = extension.trim_start_matches('.');
        if extension.is_empty() || !extension.chars().all(|c| c.is_ascii_alphanumeric()) {
            return self.report("Indiquez une extension : rs, ts, md, http…", cx);
        }
        let Some(folder) = self
            .store
            .as_ref()
            .and_then(|s| s.parent())
            .map(|p| p.join("scratches"))
        else {
            return;
        };
        let created = std::fs::create_dir_all(&folder).and_then(|()| {
            for n in 1.. {
                let path = folder.join(format!("brouillon-{n}.{extension}"));
                match std::fs::File::create_new(&path) {
                    Ok(_) => return Ok(path),
                    Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
                    Err(error) => return Err(error),
                }
            }
            unreachable!("la suite des numéros ne s'épuise pas")
        });
        match created {
            Ok(path) => self.open_file(path, window, cx),
            Err(error) => self.report(format!("Brouillon : {error}"), cx),
        }
    }
}

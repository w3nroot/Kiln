//! Ce que le serveur de langage sait faire du code : usages, renommage, formatage, modifications.

use gpui_kit::component::input::ToggleCodeActions;
use lsp_types::{
    CallHierarchyIncomingCall, CallHierarchyItem, GotoDefinitionResponse, Location, TextEdit,
    WorkspaceEdit,
};
use rsdev_core::{
    lsp::{
        Encoding,
        edit::{self, Step},
    },
    search::Match,
};
use serde::de::DeserializeOwned;
use serde_json::Value;

use super::*;

impl Workspace {
    /// Le client, le document actif et la position du curseur, si le serveur connaît ce fichier.
    pub(super) fn cursor_target(
        &mut self,
        cx: &mut Context<Self>,
    ) -> Option<(Arc<Client>, String, Position)> {
        let tab = self.tabs.get(self.active)?;
        let path = tab.document.path();
        let position = tab.editor.read(cx).cursor_position();
        match self.server_for(path).filter(|s| s.ready) {
            Some(server) => Some((server.client.clone(), uri::from_path(path), position)),
            None => {
                self.report("Aucun serveur de langage prêt pour ce fichier", cx);
                None
            }
        }
    }

    /// Envoie une demande et traite la réponse, sauf si le texte a changé entre-temps.
    pub(super) fn ask<T: DeserializeOwned + 'static>(
        &mut self,
        method: &'static str,
        params: Value,
        window: &mut Window,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, T, &mut Window, &mut Context<Self>) + 'static,
    ) {
        let Some(tab) = self.tabs.get(self.active) else {
            return;
        };
        let path = tab.document.path().to_path_buf();
        let Some(server) = self.server_for(&path).filter(|s| s.ready) else {
            return;
        };
        let name = server.spec.name;
        let response = server.client.request(method, params);
        let version = server.version;
        cx.spawn_in(window, async move |this, cx| {
            let result = response.await;
            this.update_in(cx, |this, window, cx| {
                if this.server_for(&path).is_none_or(|s| s.version != version) {
                    return this.report("Le texte a changé pendant la demande : recommencez", cx);
                }
                match result {
                    Ok(Ok(value)) => match serde_json::from_value(value) {
                        Ok(value) => then(this, value, window, cx),
                        Err(error) => this.report(format!("{name} : {error}"), cx),
                    },
                    Ok(Err(error)) => this.report(format!("{name} : {error}"), cx),
                    Err(_) => this.report(format!("{name} s'est arrêté"), cx),
                }
            })
            .ok();
        })
        .detach();
    }

    pub(super) fn find_usages(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((_, uri, position)) = self.cursor_target(cx) else {
            return;
        };
        let params = json!({"textDocument": {"uri": uri}, "position": position,
            "context": {"includeDeclaration": true}});
        self.ask(
            "textDocument/references",
            params,
            window,
            cx,
            |this, locations: Option<Vec<Location>>, window, cx| {
                let locations = locations.unwrap_or_default();
                this.show_locations(locations, "Aucun usage trouvé", window, cx);
            },
        );
    }

    pub(super) fn find_implementations(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((_, uri, position)) = self.cursor_target(cx) else {
            return;
        };
        self.ask(
            "textDocument/implementation",
            json!({"textDocument": {"uri": uri}, "position": position}),
            window,
            cx,
            |this, found: Option<GotoDefinitionResponse>, window, cx| {
                let locations = match found {
                    Some(GotoDefinitionResponse::Scalar(location)) => vec![location],
                    Some(GotoDefinitionResponse::Array(locations)) => locations,
                    Some(GotoDefinitionResponse::Link(links)) => links
                        .into_iter()
                        .map(|l| Location::new(l.target_uri, l.target_selection_range))
                        .collect(),
                    None => Vec::new(),
                };
                this.show_locations(locations, "Aucune implémentation trouvée", window, cx);
            },
        );
    }

    /// Va au type de ce qui est sous le curseur.
    pub(super) fn go_to_type(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((_, uri, position)) = self.cursor_target(cx) else {
            return;
        };
        self.ask(
            "textDocument/typeDefinition",
            json!({"textDocument": {"uri": uri}, "position": position}),
            window,
            cx,
            |this, found: Option<GotoDefinitionResponse>, window, cx| {
                let target = match found {
                    Some(GotoDefinitionResponse::Scalar(location)) => Some(location),
                    Some(GotoDefinitionResponse::Array(locations)) => locations.into_iter().next(),
                    Some(GotoDefinitionResponse::Link(links)) => links
                        .into_iter()
                        .next()
                        .map(|l| Location::new(l.target_uri, l.target_selection_range)),
                    None => None,
                };
                let Some((location, path)) =
                    target.and_then(|l| uri::to_path(l.uri.as_str()).map(|p| (l, p)))
                else {
                    return this.report("Aucun type à ouvrir ici", cx);
                };
                let start = location.range.start;
                this.open_at(path, Some((start.line, start.character)), window, cx);
            },
        );
    }

    /// Les endroits qui appellent la fonction sous le curseur.
    pub(super) fn find_callers(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((_, uri, position)) = self.cursor_target(cx) else {
            return;
        };
        self.ask(
            "textDocument/prepareCallHierarchy",
            json!({"textDocument": {"uri": uri}, "position": position}),
            window,
            cx,
            |this, items: Option<Vec<CallHierarchyItem>>, window, cx| {
                let Some(item) = items.into_iter().flatten().next() else {
                    return this.report("Placez le curseur sur une fonction", cx);
                };
                this.ask(
                    "callHierarchy/incomingCalls",
                    json!({"item": item}),
                    window,
                    cx,
                    |this, calls: Option<Vec<CallHierarchyIncomingCall>>, window, cx| {
                        let locations = calls
                            .into_iter()
                            .flatten()
                            .flat_map(|call| {
                                let uri = call.from.uri;
                                call.from_ranges
                                    .into_iter()
                                    .map(move |range| Location::new(uri.clone(), range))
                            })
                            .collect();
                        this.show_locations(locations, "Aucun appelant trouvé", window, cx);
                    },
                );
            },
        );
    }

    fn show_locations(
        &mut self,
        locations: Vec<Location>,
        none: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let matches = self.matches(locations, cx);
        if matches.is_empty() {
            return self.report(none, cx);
        }
        self.show_palette(Palette::usages, matches, window, cx);
    }

    /// Les emplacements avec le texte de leur ligne : celui de l'onglet s'il est ouvert.
    fn matches(&self, locations: Vec<Location>, cx: &App) -> Vec<Match> {
        let mut files = HashMap::<PathBuf, String>::new();
        locations
            .into_iter()
            .filter_map(|location| {
                let path = uri::to_path(location.uri.as_str())?;
                let content = files.entry(path.clone()).or_insert_with(|| {
                    match self.tabs.iter().find(|t| t.document.path() == path) {
                        Some(tab) => tab.editor.read(cx).value().to_string(),
                        None => std::fs::read_to_string(&path).unwrap_or_default(),
                    }
                });
                let line = location.range.start.line;
                let text = content.lines().nth(line as usize).unwrap_or_default();
                Some(Match {
                    line,
                    column: location.range.start.character,
                    text: text.trim().to_owned(),
                    path,
                })
            })
            .collect()
    }

    pub(super) fn start_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.cursor_target(cx).is_none() {
            return;
        }
        let Some(editor) = self.active_editor() else {
            return;
        };
        let editor = editor.read(cx);
        let text = editor.text().to_string();
        let cursor = editor.cursor();
        let is_word = |c: char| c.is_alphanumeric() || c == '_';
        let start = text[..cursor].rfind(|c| !is_word(c)).map_or(0, |i| {
            i + text[i..].chars().next().map_or(1, char::len_utf8)
        });
        let end = text[cursor..]
            .find(|c| !is_word(c))
            .map_or(text.len(), |i| cursor + i);
        let name = text[start..end].to_owned();
        if name.is_empty() {
            return self.report("Placez le curseur sur un nom", cx);
        }
        self.show_palette(Palette::rename, name, window, cx);
    }

    pub(crate) fn rename_to(&mut self, name: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some((_, uri, position)) = self.cursor_target(cx) else {
            return;
        };
        let params = json!({"textDocument": {"uri": uri}, "position": position, "newName": name});
        self.ask(
            "textDocument/rename",
            params,
            window,
            cx,
            |this, edit: Option<WorkspaceEdit>, window, cx| match edit {
                Some(edit) => this.apply_edit(edit, window, cx),
                None => this.report("Rien à renommer ici", cx),
            },
        );
    }

    pub(super) fn format(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.quality_format(window, cx) {
            return;
        }
        let Some((_, uri, _)) = self.cursor_target(cx) else {
            return;
        };
        let params = json!({"textDocument": {"uri": uri},
            "options": {"tabSize": 4, "insertSpaces": true}});
        self.ask(
            "textDocument/formatting",
            params,
            window,
            cx,
            |this, edits: Option<Vec<TextEdit>>, window, cx| {
                let Some(tab) = this.tabs.get(this.active) else {
                    return;
                };
                let path = tab.document.path().to_path_buf();
                match edits {
                    Some(edits) if !edits.is_empty() => {
                        this.apply_files(vec![(path, edits)], window, cx)
                    }
                    _ => this.report("Rien à reformater", cx),
                }
            },
        );
    }

    pub(super) fn show_actions(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        window.dispatch_action(Box::new(ToggleCodeActions), cx);
    }

    pub(crate) fn apply_edit(
        &mut self,
        edit: WorkspaceEdit,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let steps = match edit::steps(edit) {
            Ok(steps) => steps,
            Err(error) => return self.report(error, cx),
        };
        if steps.iter().all(|s| matches!(s, Step::Edit(..))) {
            let files = steps.into_iter().filter_map(|step| match step {
                Step::Edit(path, edits) => Some((path, edits)),
                _ => None,
            });
            return self.apply_files(files.collect(), window, cx);
        }
        self.apply_steps(steps, window, cx);
    }

    /// Une modification qui crée, renomme ou supprime des fichiers, dans l'ordre demandé.
    fn apply_steps(&mut self, steps: Vec<Step>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(root) = self.root.clone() else {
            return;
        };
        if let Err(error) = edit::check(&steps, &root) {
            return self.report(error, cx);
        }
        let touched = steps.iter().any(|step| match step {
            Step::Rename { from: path, .. } | Step::Delete(path) => self
                .tabs
                .iter()
                .any(|t| t.modified && t.document.path().starts_with(path)),
            _ => false,
        });
        if touched {
            return self.report("Enregistrez d'abord les fichiers concernés (⌥⌘S)", cx);
        }
        for step in steps {
            let done = match step {
                Step::Edit(path, edits) => {
                    self.apply_files(vec![(path, edits)], window, cx);
                    Ok(())
                }
                Step::Create { path, .. } => create_empty(&path),
                Step::Rename { from, to } => self.rename_open(&from, &to, window, cx),
                Step::Delete(path) => {
                    self.close_under(&path, window, cx);
                    rsdev_core::workspace::discard(&root, &path)
                }
            };
            if let Err(error) = done {
                self.report(format!("Refactoring interrompu : {error}"), cx);
                break;
            }
        }
        self.refresh_tree(cx);
        self.refresh_git(cx);
    }

    fn close_under(&mut self, path: &Path, window: &mut Window, cx: &mut Context<Self>) {
        while let Some(ix) = self
            .tabs
            .iter()
            .position(|t| t.document.path().starts_with(path))
        {
            self.close(ix, window, cx);
        }
    }

    fn rename_open(
        &mut self,
        from: &Path,
        to: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> std::io::Result<()> {
        let open: Vec<PathBuf> = self
            .tabs
            .iter()
            .map(|t| t.document.path())
            .filter(|p| p.starts_with(from))
            .map(Path::to_path_buf)
            .collect();
        if let Some(parent) = to.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::rename(from, to)?;
        self.close_under(from, window, cx);
        for path in open {
            if let Ok(rest) = path.strip_prefix(from) {
                let moved = match rest.as_os_str().is_empty() {
                    true => to.to_path_buf(),
                    false => to.join(rest),
                };
                self.open_file(moved, window, cx);
            }
        }
        Ok(())
    }

    /// Modifie les fichiers dans leurs onglets, sans enregistrer : tout reste annulable et relisible.
    fn apply_files(
        &mut self,
        files: Vec<(PathBuf, Vec<TextEdit>)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let active = self
            .tabs
            .get(self.active)
            .map(|t| t.document.path().to_path_buf());
        // Tout préparer avant de modifier quoi que ce soit.
        let mut changes = Vec::new();
        for (path, edits) in files {
            self.open_file(path.clone(), window, cx);
            let Some(tab) = self.tabs.iter().find(|t| t.document.path() == path) else {
                return;
            };
            let text = tab.editor.read(cx).value();
            let encoding = self
                .server_for(&path)
                .map_or(Encoding::Utf32, |s| s.encoding);
            match edit::apply(&text, &edits, encoding) {
                Ok(new_text) => changes.push((tab.editor.clone(), new_text)),
                Err(error) => return self.report(error, cx),
            }
        }
        let count = changes.len();
        for (editor, new_text) in changes {
            editor.update(cx, |editor, cx| {
                let cursor = editor.cursor_position();
                editor.set_selected_range(0..editor.text().len(), cx);
                editor.replace(new_text, window, cx);
                editor.set_cursor_position(cursor, window, cx);
            });
            self.on_edit(&editor, cx);
        }
        if let Some(ix) = active.and_then(|p| self.tabs.iter().position(|t| t.document.path() == p))
        {
            self.activate(ix, window, cx);
        }
        self.report(
            format!("{count} fichier(s) modifié(s) — ⌥⌘S pour tout enregistrer"),
            cx,
        );
    }
}

/// Crée un fichier vide et ses dossiers, sans jamais écraser.
fn create_empty(path: &Path) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    match std::fs::File::create_new(path) {
        Err(error) if error.kind() != std::io::ErrorKind::AlreadyExists => Err(error),
        _ => Ok(()),
    }
}

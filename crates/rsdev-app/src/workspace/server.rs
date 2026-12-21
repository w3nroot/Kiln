//! Le serveur de langage du projet : démarrage, synchronisation des onglets, diagnostics.

use super::*;

impl Workspace {
    // — Serveur de langage —

    /// Le serveur chargé d'un fichier, s'il a été lancé.
    pub(super) fn server_for(&self, path: &Path) -> Option<&Server> {
        let (spec, _) = lsp::server_for(path)?;
        self.servers.get(spec.name)
    }

    /// Lance le serveur du fichier d'un onglet au premier besoin.
    pub(super) fn start_server(&mut self, ix: usize, cx: &mut Context<Self>) {
        let (Some(root), Some(tab)) = (self.root.clone(), self.tabs.get(ix)) else {
            return;
        };
        let Some((spec, _)) = lsp::server_for(tab.document.path()) else {
            return;
        };
        if self.servers.contains_key(spec.name) {
            return;
        }
        let file = tab.document.path().to_path_buf();
        // Le serveur travaille dans le dossier du projet, qui peut être un sous-dossier de celui ouvert.
        let root = match spec.marker {
            Some(marker) => match rsdev_core::lsp::project_dir(&root, &file, marker) {
                Some(dir) => dir,
                None => return,
            },
            None => root,
        };
        let name = spec.name;
        let Some(program) = spec.find_in(&root) else {
            return self.report(format!("{name} introuvable : {}", spec.install), cx);
        };
        let mut args: Vec<String> = spec.args.iter().map(|a| (*a).to_owned()).collect();
        if name == "angular" {
            let probes = rsdev_core::lsp::angular_probes(&root).join(",");
            args.extend([
                "--tsProbeLocations".into(),
                probes.clone(),
                "--ngProbeLocations".into(),
                probes,
            ]);
        }
        let effort = rsdev_core::lsp::effort::Effort::chosen(&self.state.server_effort);
        let cores = rsdev_core::lsp::effort::cores();
        let limits = rsdev_core::settings::limits_for(&self.state, name);
        args.extend(effort.args(name, cores, limits));
        let environment = effort.environment(name, cores, limits, &|variable| {
            std::env::var(variable).ok()
        });
        let (client, mut events) = match Client::spawn_with(
            &program,
            &args.iter().map(String::as_str).collect::<Vec<_>>(),
            &root,
            effort.priority(),
            &environment,
        ) {
            Ok(spawned) => spawned,
            Err(error) => return self.report(format!("{name} : {error}"), cx),
        };
        let server = client.clone();
        // typescript-language-server renomme sinon par un alias d'import (`add as plus`).
        let options = match name {
            "typescript" => {
                let mut options =
                    json!({"preferences": {"providePrefixAndSuffixTextForRename": false}});
                // Dans un projet Angular, les modèles en ligne des `.ts` passent par le greffon.
                let angular = rsdev_core::lsp::project_dir(&root, &file, "angular.json");
                if let Some(location) =
                    rsdev_core::lsp::angular_plugin(angular.as_deref().unwrap_or(&root))
                {
                    options["plugins"] =
                        json!([{"name": "@angular/language-service", "location": location}]);
                }
                options
            }
            "vue" => match rsdev_core::lsp::vue_options(&root, &program) {
                Some(options) => options,
                None => {
                    return self.report(
                        "vue : TypeScript introuvable (npm install -g typescript@5)",
                        cx,
                    );
                }
            },
            _ => json!(null),
        };
        let options = rsdev_core::lsp::effort::merged(options, effort.options(name, cores, limits));
        let task = cx.spawn(async move |this, cx| {
            let encoding = match server.initialize(&root, options).await {
                Ok(encoding) => encoding,
                Err(error) => {
                    this.update(cx, |this, cx| this.report(format!("{name} : {error}"), cx))
                        .ok();
                    return;
                }
            };
            let ready = this.update(cx, |this, cx| {
                if let Some(server) = this.servers.get_mut(name) {
                    server.ready = true;
                    server.encoding = encoding;
                    server.activity = None;
                }
                for ix in 0..this.tabs.len() {
                    let path = this.tabs[ix].document.path();
                    if lsp::server_for(path).is_some_and(|(s, _)| s.name == name) {
                        this.sync_open(ix, cx);
                    }
                }
                cx.notify();
            });
            if ready.is_err() {
                return;
            }
            while let Some(event) = events.next().await {
                if this
                    .update(cx, |this, cx| this.on_server_event(name, event, cx))
                    .is_err()
                {
                    break;
                }
            }
        });
        self.servers.insert(
            name,
            Server {
                spec,
                client,
                ready: false,
                encoding: lsp::Encoding::Utf16,
                version: 0,
                diagnostics: HashMap::new(),
                activity: Some("démarrage".into()),
                _events: task,
            },
        );
    }

    /// Annonce un onglet à son serveur et branche l'éditeur dessus.
    pub(super) fn sync_open(&mut self, ix: usize, cx: &mut Context<Self>) {
        let Some(tab) = self.tabs.get(ix) else { return };
        let path = tab.document.path();
        let Some((_, language)) = lsp::server_for(path) else {
            return;
        };
        let Some(server) = self.server_for(path).filter(|s| s.ready) else {
            return;
        };
        let uri = uri::from_path(path);
        server.client.notify(
            "textDocument/didOpen",
            json!({"textDocument": {
                "uri": uri, "languageId": language, "version": server.version,
                "text": tab.editor.read(cx).value().as_str(),
            }}),
        );
        let client = server.client.clone();
        let workspace = cx.weak_entity();
        tab.editor.update(cx, |editor, _| {
            Provider::attach(workspace, client, uri, editor)
        });
        self.apply_diagnostics(ix, cx);
    }

    /// Envoie au serveur le texte entier d'un fichier.
    pub(super) fn sync_changed(&mut self, path: &Path, text: &str) {
        let Some((spec, _)) = lsp::server_for(path) else {
            return;
        };
        if let Some(server) = self.servers.get_mut(spec.name).filter(|s| s.ready) {
            server.version = rsdev_core::lsp::next_version();
            server.client.notify(
                "textDocument/didChange",
                json!({
                    "textDocument": {"uri": uri::from_path(path), "version": server.version},
                    "contentChanges": [{"text": text}],
                }),
            );
        }
    }

    /// Les diagnostics d'un document qui touchent une plage.
    pub(crate) fn diagnostics_on(
        &self,
        uri: &str,
        range: lsp_types::Range,
    ) -> Vec<lsp_types::Diagnostic> {
        let Some(diagnostics) =
            uri::to_path(uri).and_then(|path| self.server_for(&path)?.diagnostics.get(&path))
        else {
            return Vec::new();
        };
        diagnostics
            .iter()
            .filter(|d| d.range.start <= range.end && range.start <= d.range.end)
            .cloned()
            .collect()
    }

    pub(super) fn sync_saved(&self, path: &Path) {
        if let Some(server) = self.server_for(path).filter(|s| s.ready) {
            server.client.notify(
                "textDocument/didSave",
                json!({"textDocument": {"uri": uri::from_path(path)}}),
            );
        }
    }

    /// Affiche dans un onglet les diagnostics de son serveur et ses points d'arrêt.
    pub(super) fn apply_diagnostics(&mut self, ix: usize, cx: &mut Context<Self>) {
        let Some(tab) = self.tabs.get(ix) else { return };
        let path = tab.document.path();
        let mut diagnostics = self
            .server_for(path)
            .and_then(|s| s.diagnostics.get(path).cloned())
            .unwrap_or_default();
        let text = tab.editor.read(cx).value();
        diagnostics.extend(self.breakpoint_marks(path, &text));
        tab.breakpoints
            .set(self.breakpoints.get(path).into_iter().flatten().copied());
        if self.state.security_marks {
            diagnostics.extend(self.security.read(cx).marks(path, &text));
        }
        diagnostics.extend(self.lint_marks(path));
        tab.editor.update(cx, |editor, cx| {
            let text = editor.text().clone();
            if let Some(set) = editor.diagnostics_mut() {
                set.reset(&text);
                set.extend(diagnostics);
                cx.notify();
            }
        });
    }

    /// Redessine les constats de sécurité dans tous les onglets ouverts.
    pub(super) fn refresh_security_marks(&mut self, cx: &mut Context<Self>) {
        for ix in 0..self.tabs.len() {
            self.apply_diagnostics(ix, cx);
        }
    }

    fn on_server_event(&mut self, name: &str, event: lsp::Event, cx: &mut Context<Self>) {
        let Some(server) = self.servers.get_mut(name) else {
            return;
        };
        match event {
            lsp::Event::Diagnostics(params) => {
                let Some(path) = uri::to_path(params.uri.as_str()) else {
                    return;
                };
                server.diagnostics.insert(path.clone(), params.diagnostics);
                if let Some(ix) = self.tabs.iter().position(|t| t.document.path() == path) {
                    self.apply_diagnostics(ix, cx);
                }
            }
            lsp::Event::Progress(activity) => {
                let done = activity.is_none();
                server.activity = activity;
                // Tant que le serveur indexe, ses indications de types sont incomplètes.
                if done {
                    self.refresh_hints(name, cx);
                    if let Some(tab) = self.tabs.get(self.active) {
                        self.load_outline(tab.document.path().to_path_buf(), cx);
                    }
                }
            }
            lsp::Event::HintsChanged => self.refresh_hints(name, cx),
            lsp::Event::Exited => {
                server.ready = false;
                server.activity = Some("arrêté".into());
            }
        }
        cx.notify();
    }

    pub(super) fn refresh_hints(&self, name: &str, cx: &mut Context<Self>) {
        for tab in &self.tabs {
            if lsp::server_for(tab.document.path()).is_some_and(|(s, _)| s.name == name) {
                tab.editor.update(cx, |editor, cx| editor.refresh(cx));
            }
        }
    }

    /// « Aller à la définition » vers un autre fichier.
    pub(super) fn wire_definitions(
        &self,
        editor: &Entity<EditorState>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let workspace = cx.weak_entity();
        editor.update(cx, |editor, _| {
            editor.lsp_mut().show_document = Some(Rc::new(move |params, window, cx| {
                let Some(path) = uri::to_path(params.uri.as_str()) else {
                    return false;
                };
                let at = params.selection.map(|r| (r.start.line, r.start.character));
                let workspace = workspace.clone();
                // L'éditeur est en cours de mise à jour : ouvrir après lui.
                window.defer(cx, move |window, cx| {
                    workspace
                        .update(cx, |this, cx| this.open_at(path, at, window, cx))
                        .ok();
                });
                true
            }));
        });
    }

    /// Les erreurs et les avertissements du serveur de langage et du linter, tous fichiers confondus.
    pub(super) fn diagnostic_counts(&self) -> (usize, usize) {
        let all = self
            .servers
            .values()
            .flat_map(|s| s.diagnostics.values().flatten())
            .chain(self.lint.values().flatten());
        let count = |severity| all.clone().filter(|d| d.severity == Some(severity)).count();
        (
            count(lsp_types::DiagnosticSeverity::ERROR),
            count(lsp_types::DiagnosticSeverity::WARNING),
        )
    }

    /// Le serveur est-il en train de travailler (indexation, analyse) ? Alors on affiche son activité, pas les comptes.
    pub(super) fn server_activity(&self) -> Option<String> {
        let tab = self.tabs.get(self.active)?;
        let server = self.server_for(tab.document.path())?;
        Some(format!(
            "{} : {}",
            server.spec.name,
            server.activity.as_ref()?
        ))
    }
}

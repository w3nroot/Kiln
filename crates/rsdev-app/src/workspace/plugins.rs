//! Les greffons : des dossiers `kiln-plugin.json` qui ajoutent des commandes, des actions à l'enregistrement, des serveurs
//! de langage et des extraits (voir `rsdev_core::plugins`).

use std::process::Stdio;

use rsdev_core::plugins::{self, MANIFEST};

use super::gitmore::{GitAsk, GitChoice};
use super::*;

const TRUST: &str = "\u{1}confiance";
const CREATE: &str = "\u{1}creer";
const RELOAD: &str = "\u{1}recharger";
const FOLDER: &str = "\u{1}dossier";
const ERROR: &str = "\u{1}erreur";

impl Workspace {
    /// Relit les greffons de l'utilisateur et, si on lui fait confiance, ceux du projet.
    pub(super) fn load_plugins(&mut self) {
        let trusted = self
            .root
            .as_ref()
            .is_some_and(|root| self.state.trusted_plugins.contains(root));
        let (plugins, errors) = plugins::load(self.root.as_deref(), trusted);
        plugins::register_servers(&plugins);
        self.plugins = plugins;
        self.plugin_errors = errors;
    }

    /// Les commandes de greffons qu'on peut lancer pour le fichier ouvert.
    pub(super) fn plugin_tasks(&self) -> Vec<plugins::PluginTask> {
        let Some(project) = self.root.clone() else {
            return Vec::new();
        };
        let ctx = plugins::Context {
            project,
            file: self.active_path(),
        };
        plugins::tasks(&self.plugins, &ctx)
    }

    pub(super) fn plugin_snippet_files(&self) -> Vec<PathBuf> {
        plugins::snippet_files(&self.plugins)
    }

    /// Après l'enregistrement de `path` : les actions des greffons, en arrière-plan. Un échec est signalé ; un greffon qui
    /// réécrit le fichier (`reload`) le fait relire.
    pub(super) fn plugin_hooks(
        &mut self,
        path: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(root) = self.root.clone() else {
            return;
        };
        let ctx = plugins::Context {
            project: root.clone(),
            file: Some(path.to_path_buf()),
        };
        let mut jobs = Vec::new();
        let mut failures = Vec::new();
        for (plugin, hook) in plugins::hooks(&self.plugins, path) {
            match plugins::resolve(plugin, &hook.run, &ctx) {
                Ok((program, args)) => {
                    jobs.push((plugin.manifest.name.clone(), program, args, hook.reload))
                }
                Err(error) => failures.push(format!("Greffon {} : {error}", plugin.manifest.name)),
            }
        }
        for failure in failures {
            self.report(failure, cx);
        }
        for (name, program, args, reload) in jobs {
            let dir = root.clone();
            cx.spawn_in(window, async move |this, cx| {
                let output = cx
                    .background_spawn(async move {
                        rsdev_core::platform::command(&program)
                            .args(&args)
                            .current_dir(&dir)
                            .stdin(Stdio::null())
                            .output()
                    })
                    .await;
                this.update_in(cx, |this, window, cx| match output {
                    Ok(out) if out.status.success() => {
                        if reload {
                            this.refresh_from_disk(window, cx);
                        }
                    }
                    Ok(out) => {
                        let text = String::from_utf8_lossy(&[out.stderr, out.stdout].concat())
                            .lines()
                            .find(|l| !l.trim().is_empty())
                            .unwrap_or("échec sans message")
                            .to_owned();
                        this.report(format!("Greffon {name} : {text}"), cx);
                    }
                    Err(error) => this.report(format!("Greffon {name} : {error}"), cx),
                })
                .ok();
            })
            .detach();
        }
    }

    // — Gestion —

    pub(super) fn plugins_manage(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut items = Vec::new();
        for error in &self.plugin_errors {
            items.push((
                ERROR.to_owned(),
                "Manifeste illisible".to_owned(),
                error.clone(),
            ));
        }
        for plugin in &self.plugins {
            let manifest = &plugin.manifest;
            let origin = if plugin.project {
                "projet"
            } else {
                "utilisateur"
            };
            let contents = format!(
                "{} commande(s), {} action(s) à l'enregistrement, {} serveur(s)",
                manifest.commands.len(),
                manifest.on_save.len(),
                manifest.servers.len()
            );
            items.push((
                plugin.dir.join(MANIFEST).to_string_lossy().into_owned(),
                format!("{} {}", manifest.name, manifest.version)
                    .trim()
                    .to_owned(),
                format!("{origin} · {contents} · {}", manifest.description),
            ));
        }
        if let Some(root) = &self.root {
            let count = plugins::project_count(root);
            if count > 0 {
                let (title, detail) = if self.state.trusted_plugins.contains(root) {
                    (
                        "Ne plus faire confiance aux greffons de ce projet".to_owned(),
                        format!("{count} dans .kiln/plugins"),
                    )
                } else {
                    (
                        format!("Faire confiance aux {count} greffon(s) de ce projet"),
                        "ils lancent des programmes sur votre machine : lisez-les d'abord"
                            .to_owned(),
                    )
                };
                items.push((TRUST.to_owned(), title, detail));
            }
        }
        items.push((
            CREATE.to_owned(),
            "Créer un greffon…".to_owned(),
            "un dossier et son kiln-plugin.json d'exemple".to_owned(),
        ));
        items.push((
            RELOAD.to_owned(),
            "Recharger les greffons".to_owned(),
            String::new(),
        ));
        items.push((
            FOLDER.to_owned(),
            "Afficher le dossier des greffons".to_owned(),
            String::new(),
        ));
        self.choose_from(GitChoice::Plugin, "Greffons", items, "", window, cx);
    }

    pub(super) fn plugin_chosen(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        match key {
            ERROR => {}
            TRUST => {
                let Some(root) = self.root.clone() else {
                    return;
                };
                if self.state.trusted_plugins.contains(&root) {
                    self.state.trusted_plugins.retain(|p| *p != root);
                } else {
                    self.state.trusted_plugins.push(root);
                }
                self.persist(cx);
                self.load_plugins();
                self.report(format!("{} greffon(s) actif(s)", self.plugins.len()), cx);
            }
            CREATE => self.ask_text(
                GitAsk::PluginName,
                "Nom du greffon",
                String::new(),
                window,
                cx,
            ),
            RELOAD => {
                self.load_plugins();
                let message = match self.plugin_errors.len() {
                    0 => format!("{} greffon(s) actif(s)", self.plugins.len()),
                    n => format!(
                        "{} greffon(s) actif(s), {n} manifeste(s) illisible(s)",
                        self.plugins.len()
                    ),
                };
                self.report(message, cx);
            }
            FOLDER => match plugins::user_dir() {
                Some(dir) => {
                    let _ = std::fs::create_dir_all(&dir);
                    cx.reveal_path(&dir);
                }
                None => self.report("Dossier des greffons introuvable", cx),
            },
            manifest => self.open_at(PathBuf::from(manifest), None, window, cx),
        }
    }

    /// « Greffons : créer un greffon » : un dossier d'utilisateur avec un manifeste d'exemple, ouvert dans l'éditeur.
    pub(super) fn plugin_named(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        let name = name.trim();
        let slug: String = name
            .chars()
            .map(|c| {
                if c.is_alphanumeric() {
                    c.to_ascii_lowercase()
                } else {
                    '-'
                }
            })
            .collect::<String>()
            .trim_matches('-')
            .to_owned();
        if slug.is_empty() {
            return self.report("Donnez un nom au greffon", cx);
        }
        let Some(dir) = plugins::user_dir().map(|d| d.join(&slug)) else {
            return self.report("Dossier des greffons introuvable", cx);
        };
        let manifest = dir.join(MANIFEST);
        if manifest.exists() {
            return self.report(format!("Le greffon « {slug} » existe déjà"), cx);
        }
        let written = std::fs::create_dir_all(&dir)
            .and_then(|()| std::fs::write(&manifest, plugins::template(name)));
        match written {
            Ok(()) => {
                self.load_plugins();
                self.open_at(manifest, None, window, cx);
            }
            Err(error) => self.report(format!("Greffon non créé : {error}"), cx),
        }
    }

    pub(super) fn plugins_run(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let items = self
            .plugin_tasks()
            .into_iter()
            .map(|t| (t.task.label.clone(), t.task.label, String::new()))
            .collect();
        self.choose_from(
            GitChoice::PluginRun,
            "Lancer une commande de greffon…",
            items,
            "Aucune commande de greffon pour ce fichier (« Greffons : gérer… »)",
            window,
            cx,
        );
    }

    pub(super) fn run_plugin_chosen(&mut self, label: &str, cx: &mut Context<Self>) {
        match self
            .plugin_tasks()
            .into_iter()
            .find(|p| p.task.label == label)
        {
            Some(plugin_task) => self.run_chosen(plugin_task.task, cx),
            None => self.report("Cette commande n'est plus disponible", cx),
        }
    }
}

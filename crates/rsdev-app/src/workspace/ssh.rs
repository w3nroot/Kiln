//! SSH : un terminal sur un serveur, et les dossiers distants, ouverts comme des projets (miroir local synchronisé).

use rsdev_core::remote::{self, Remote};

use super::gitmore::{GitAsk, GitChoice};
use super::*;

/// Le choix qui propose de saisir une adresse à la main plutôt que de prendre un hôte du fichier de configuration SSH.
const MANUAL: &str = "\u{1}manuel";

impl Workspace {
    /// Le dossier distant que le projet ouvert reflète, s'il en reflète un.
    pub(super) fn remote_here(&self) -> Option<Remote> {
        remote::load(self.root.as_ref()?)
    }

    fn host_items() -> Vec<(String, String, String)> {
        let mut items: Vec<(String, String, String)> = remote::hosts()
            .into_iter()
            .map(|h| (h.alias.clone(), h.alias, h.detail))
            .collect();
        items.push((
            MANUAL.to_owned(),
            "Autre hôte…".to_owned(),
            "saisir utilisateur@machine".to_owned(),
        ));
        items
    }

    // — Terminal sur un serveur —

    pub(super) fn ssh_terminal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let items = Self::host_items();
        self.choose_from(
            GitChoice::SshTerminal,
            "Ouvrir un terminal SSH sur…",
            items,
            "",
            window,
            cx,
        );
    }

    pub(super) fn ssh_terminal_chosen(
        &mut self,
        host: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if host == MANUAL {
            return self.ask_text(
                GitAsk::SshManualTerminal,
                "utilisateur@machine",
                String::new(),
                window,
                cx,
            );
        }
        if host.is_empty() {
            return;
        }
        self.open_ssh_terminal(host, None, window, cx);
    }

    /// Un terminal sur le serveur, dans `path` si on le donne ; il s'ajoute aux terminaux du projet.
    fn open_ssh_terminal(
        &mut self,
        host: &str,
        path: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (program, args) = remote::terminal(host, path);
        let dir = self
            .root
            .clone()
            .or_else(rsdev_core::platform::home)
            .unwrap_or_else(std::env::temp_dir);
        match TerminalView::spawn_program(&dir, &program, args) {
            Ok(spawned) => {
                self.terminals
                    .push(cx.new(|cx| TerminalView::new(spawned, cx)));
                self.panel = Some(Panel::Terminal);
                self.select_terminal(self.terminals.len() - 1, window, cx);
                self.report(format!("Terminal SSH sur {host}"), cx);
            }
            Err(error) => self.report(format!("SSH : {error}"), cx),
        }
    }

    /// Un terminal sur le serveur, dans le dossier du projet distant ouvert.
    pub(super) fn remote_terminal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.remote_here() {
            Some(remote) => self.open_ssh_terminal(&remote.host, Some(&remote.path), window, cx),
            None => self.report(
                "Ce projet n'est pas un dossier distant (SSH : ouvrir un dossier distant…)",
                cx,
            ),
        }
    }

    // — Ouvrir un dossier distant —

    pub(super) fn ssh_open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let items = Self::host_items();
        self.choose_from(
            GitChoice::SshHost,
            "Ouvrir un dossier distant sur…",
            items,
            "",
            window,
            cx,
        );
    }

    pub(super) fn ssh_host_chosen(
        &mut self,
        host: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if host == MANUAL {
            return self.ask_text(
                GitAsk::SshManualOpen,
                "utilisateur@machine",
                String::new(),
                window,
                cx,
            );
        }
        if host.is_empty() {
            return;
        }
        self.ssh_browse(host.to_owned(), "~".to_owned(), window, cx);
    }

    /// Liste un dossier du serveur pour le parcourir : on descend, on remonte, ou on ouvre celui-ci.
    fn ssh_browse(
        &mut self,
        host: String,
        path: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.report(format!("SSH : connexion à {host}…"), cx);
        let work = {
            let (host, path) = (host.clone(), path);
            cx.background_spawn(async move {
                let resolved = remote::resolve(&host, &path)?;
                let entries = remote::list_dir(&host, &resolved)?;
                Ok::<_, String>((resolved, entries))
            })
        };
        cx.spawn_in(window, async move |this, cx| {
            let result = work.await;
            this.update_in(cx, |this, window, cx| match result {
                Ok((path, entries)) => this.show_remote_dir(host, path, entries, window, cx),
                Err(error) => this.report(format!("SSH : {error}"), cx),
            })
            .ok();
        })
        .detach();
    }

    fn show_remote_dir(
        &mut self,
        host: String,
        path: String,
        entries: Vec<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut items = vec![(
            format!("open\t{path}"),
            format!("Ouvrir ce dossier : {path}"),
            "copier ici et ouvrir comme projet".to_owned(),
        )];
        items.push((
            "typed\t".to_owned(),
            "Saisir un chemin…".to_owned(),
            "par exemple /srv/mon-app".to_owned(),
        ));
        if path != "/" {
            let parent = path
                .rsplit_once('/')
                .map_or("/", |(p, _)| if p.is_empty() { "/" } else { p });
            items.push((
                format!("dir\t{parent}"),
                "..  dossier parent".to_owned(),
                parent.to_owned(),
            ));
        }
        let base = path.trim_end_matches('/');
        items.extend(
            entries
                .iter()
                .filter_map(|e| e.strip_suffix('/'))
                .map(|name| {
                    (
                        format!("dir\t{base}/{name}"),
                        format!("{name}/"),
                        String::new(),
                    )
                }),
        );
        self.ssh_host = Some(host);
        self.choose_from(
            GitChoice::SshDir,
            "Choisir un dossier distant…",
            items,
            "Dossier vide",
            window,
            cx,
        );
    }

    pub(super) fn ssh_dir_chosen(
        &mut self,
        key: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (Some(host), Some((action, path))) = (self.ssh_host.clone(), key.split_once('\t'))
        else {
            return;
        };
        match action {
            "dir" => self.ssh_browse(host, path.to_owned(), window, cx),
            "typed" => self.ask_text(
                GitAsk::RemotePath,
                "Chemin du dossier sur le serveur",
                String::new(),
                window,
                cx,
            ),
            "open" => self.ssh_clone(
                Remote {
                    host,
                    path: path.to_owned(),
                    exclude: Vec::new(),
                },
                window,
                cx,
            ),
            _ => {}
        }
    }

    pub(super) fn ssh_path_typed(
        &mut self,
        path: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(host) = self.ssh_host.clone().filter(|_| !path.is_empty()) {
            self.ssh_browse(host, path.to_owned(), window, cx);
        }
    }

    /// Copie le dossier distant dans son miroir, puis l'ouvre comme un projet.
    fn ssh_clone(&mut self, remote: Remote, window: &mut Window, cx: &mut Context<Self>) {
        self.report(format!("SSH : copie de {}…", remote.label()), cx);
        let work = {
            let remote = remote.clone();
            cx.background_spawn(async move { remote::pull(&remote) })
        };
        cx.spawn_in(window, async move |this, cx| {
            let result = work.await;
            this.update_in(cx, |this, window, cx| match result {
                Ok(count) => {
                    this.report(
                        format!("SSH : {count} fichier(s) reçus de {}", remote.label()),
                        cx,
                    );
                    this.place(remote.mirror(), window, cx);
                }
                Err(error) => this.report(format!("SSH : {error}"), cx),
            })
            .ok();
        })
        .detach();
    }

    // — Dans un projet distant —

    /// Renvoie un fichier enregistré au serveur, un instant après : un formateur peut encore le réécrire.
    pub(super) fn remote_push_saved(&mut self, path: &Path, cx: &mut Context<Self>) {
        let (Some(remote), Some(root)) = (self.remote_here(), self.root.clone()) else {
            return;
        };
        let Ok(relative) = path.strip_prefix(&root) else {
            return;
        };
        let relative = relative.to_string_lossy().replace('\\', "/");
        if relative.starts_with(".kiln/") {
            return;
        }
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(1200))
                .await;
            let (host, name) = (remote.host.clone(), relative.clone());
            let result = cx
                .background_executor()
                .spawn(async move { remote::push_file(&remote, &relative) })
                .await;
            this.update(cx, |this, cx| match result {
                Ok(()) => this.report(format!("SSH : {name} envoyé à {host}"), cx),
                Err(error) => {
                    this.report(format!("SSH : l'envoi de {name} a échoué : {error}"), cx)
                }
            })
            .ok();
        })
        .detach();
    }

    /// Reçoit les changements du serveur dans le miroir (ce qui est modifié ici n'est pas supprimé).
    pub(super) fn remote_pull(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(remote) = self.remote_here() else {
            return self.report("Ce projet n'est pas un dossier distant", cx);
        };
        if !self.save_all(cx) {
            return;
        }
        self.report(format!("SSH : réception depuis {}…", remote.label()), cx);
        let work = cx.background_spawn(async move { remote::pull(&remote) });
        cx.spawn_in(window, async move |this, cx| {
            let result = work.await;
            this.update_in(cx, |this, window, cx| match result {
                Ok(count) => {
                    this.refresh_from_disk(window, cx);
                    this.report(format!("SSH : {count} fichier(s) reçus"), cx);
                }
                Err(error) => this.report(format!("SSH : {error}"), cx),
            })
            .ok();
        })
        .detach();
    }

    /// Envoie tout le miroir au serveur.
    pub(super) fn remote_push_all(&mut self, cx: &mut Context<Self>) {
        let Some(remote) = self.remote_here() else {
            return self.report("Ce projet n'est pas un dossier distant", cx);
        };
        if !self.save_all(cx) {
            return;
        }
        self.report(format!("SSH : envoi vers {}…", remote.label()), cx);
        let work = cx.background_spawn(async move { remote::push_all(&remote) });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            this.update(cx, |this, cx| match result {
                Ok(count) => this.report(format!("SSH : {count} fichier(s) envoyés"), cx),
                Err(error) => this.report(format!("SSH : {error}"), cx),
            })
            .ok();
        })
        .detach();
    }

    pub(super) fn remote_command(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.remote_here().is_none() {
            return self.report("Ce projet n'est pas un dossier distant", cx);
        }
        self.ask_text(
            GitAsk::RemoteCommand,
            "Commande à lancer sur le serveur (dans le dossier du projet)",
            String::new(),
            window,
            cx,
        );
    }

    pub(super) fn remote_run(&mut self, command: &str, cx: &mut Context<Self>) {
        let Some(remote) = self.remote_here() else {
            return;
        };
        if command.trim().is_empty() {
            return;
        }
        self.run_chosen(remote::task(&remote, command.trim()), cx);
    }
}

//! Les mises à jour : au démarrage (ou à la demande), la dernière publication GitHub est comparée à la version en
//! cours ; plus récente, elle est téléchargée et vérifiée, puis « Installer » remplace Kiln et le relance.

use std::sync::atomic::{AtomicBool, Ordering};

use rsdev_core::update;

use super::gitmore::GitChoice;
use super::*;

const DOWNLOAD: &str = "telecharger";
const PAGE: &str = "page";
const NOTES: &str = "notes";

/// Où les mises à jour sont téléchargées : à côté des réglages.
fn updates_dir(store: Option<&Path>) -> PathBuf {
    store
        .and_then(Path::parent)
        .map_or_else(|| std::env::temp_dir().join("kiln"), Path::to_path_buf)
        .join("updates")
}

impl Workspace {
    /// Une fois par lancement, sans rien dire tant qu'il n'y a rien de prêt.
    pub(super) fn check_update_quietly(&mut self, cx: &mut Context<Self>) {
        static DONE: AtomicBool = AtomicBool::new(false);
        if self.state.no_update_check
            || update::current_app().is_none()
            || DONE.swap(true, Ordering::Relaxed)
        {
            return;
        }
        let dir = updates_dir(self.store.as_deref());
        let found = cx.background_spawn(async move {
            let release = update::latest().ok().flatten()?;
            if !release.newer_than_current() {
                return None;
            }
            update::download(&release, &dir).ok()
        });
        cx.spawn(async move |this, cx| {
            let Some(package) = found.await else { return };
            this.update(cx, |this, cx| this.offer_install(package, cx))
                .ok();
        })
        .detach();
    }

    fn offer_install(&mut self, package: update::Package, cx: &mut Context<Self>) {
        let installable = update::current_app()
            .ok_or_else(|| {
                "Kiln ne tourne pas depuis une installation qu'il peut remplacer".to_owned()
            })
            .and_then(|app| update::installable(&package, &app));
        match installable {
            Ok(()) => {
                self.report(
                    format!(
                        "Kiln {} est prêt : « installer » dans la barre d'état",
                        package.version
                    ),
                    cx,
                );
                self.ready_update = Some(package);
            }
            Err(why) => {
                cx.reveal_path(&package.file);
                self.report(
                    format!("Kiln {} téléchargé et vérifié — {why}", package.version),
                    cx,
                );
            }
        }
        cx.notify();
    }

    /// Ferme Kiln après avoir confié le remplacement à l'aide, qui le relancera.
    pub(super) fn install_update(&mut self, cx: &mut Context<Self>) {
        let (Some(package), Some(app)) = (self.ready_update.clone(), update::current_app()) else {
            return self.report("Aucune mise à jour prête : cherchez-en d'abord une", cx);
        };
        let mut ready = self.confirm_quit(cx);
        let this = cx.entity().entity_id();
        for other in crate::frame::workspaces(cx) {
            if other.entity_id() != this {
                ready &= other.update(cx, |other, cx| other.confirm_quit(cx));
            }
        }
        if !ready {
            return;
        }
        self.persist(cx);
        match update::install(&package, &app) {
            Ok(()) => cx.quit(),
            Err(error) => self.report(format!("Mise à jour : {error}"), cx),
        }
    }

    pub(super) fn toggle_update_check(&mut self, cx: &mut Context<Self>) {
        self.state.no_update_check = !self.state.no_update_check;
        self.persist(cx);
        let state = if self.state.no_update_check {
            "coupée"
        } else {
            "activée"
        };
        self.report(format!("Recherche de mise à jour au démarrage {state}"), cx);
    }

    pub(super) fn check_update(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.report("Recherche d'une mise à jour…", cx);
        cx.spawn_in(window, async move |this, cx| {
            let result = cx.background_spawn(async { update::latest() }).await;
            this.update_in(cx, |this, window, cx| match result {
                Err(error) => this.report(format!("Mise à jour : {error}"), cx),
                Ok(None) => this.report(
                    format!(
                        "Kiln {} : aucune publication trouvée (dépôt privé : `gh auth login` donne accès)",
                        update::CURRENT
                    ),
                    cx,
                ),
                Ok(Some(release)) if !release.newer_than_current() => this.report(
                    format!("Kiln {} est à jour (dernière publication : {})", update::CURRENT, release.tag),
                    cx,
                ),
                Ok(Some(release)) => this.offer_update(release, window, cx),
            })
            .ok();
        })
        .detach();
    }

    fn offer_update(
        &mut self,
        release: update::Release,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let first_line = release
            .notes
            .lines()
            .find(|l| !l.trim().is_empty())
            .unwrap_or("")
            .to_owned();
        let mut items = Vec::new();
        if release.archive.is_some() {
            items.push((
                DOWNLOAD.to_owned(),
                format!("Télécharger et vérifier Kiln {}", release.tag),
                format!("vous avez {}", update::CURRENT),
            ));
        }
        if !release.url.is_empty() {
            items.push((
                PAGE.to_owned(),
                "Ouvrir la page de la publication".to_owned(),
                first_line,
            ));
        }
        if !release.notes.is_empty() {
            items.push((
                NOTES.to_owned(),
                "Lire les notes de la publication".to_owned(),
                String::new(),
            ));
        }
        self.update_release = Some(release);
        self.choose_from(
            GitChoice::Update,
            "Une mise à jour de Kiln est disponible",
            items,
            "La publication n'a rien pour ce système",
            window,
            cx,
        );
    }

    pub(super) fn update_chosen(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(release) = self.update_release.clone() else {
            return;
        };
        match key {
            PAGE => cx.open_url(&release.url),
            NOTES => {
                self.panel = Some(Panel::Output);
                let title = format!("Kiln {} — notes de la publication", release.tag);
                self.runner
                    .update(cx, |runner, cx| runner.show(&title, &release.notes, cx));
                cx.notify();
            }
            DOWNLOAD => {
                let dir = updates_dir(self.store.as_deref());
                self.report(format!("Téléchargement de Kiln {}…", release.tag), cx);
                cx.spawn_in(window, async move |this, cx| {
                    let result = cx
                        .background_spawn(async move { update::download(&release, &dir) })
                        .await;
                    this.update_in(cx, |this, _, cx| match result {
                        Ok(package) => this.offer_install(package, cx),
                        Err(error) => this.report(format!("Mise à jour : {error}"), cx),
                    })
                    .ok();
                })
                .detach();
            }
            _ => {}
        }
    }
}

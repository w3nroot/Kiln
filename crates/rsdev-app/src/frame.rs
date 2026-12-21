//! La fenêtre et ses projets : chacun a son onglet, comme dans WebStorm. Un dossier s'ouvre
//! dans un nouvel onglet, dans une nouvelle fenêtre ou à la place du projet affiché.

use std::path::{Path, PathBuf};

use gpui_kit::component::TitleBar;
use gpui_kit::*;
use rsdev_core::state::State;

use crate::{
    demo,
    workspace::{ProjectTab, Workspace, WorkspaceEvent},
};

#[derive(Default)]
struct Frames(Vec<WeakEntity<Frame>>);

impl Global for Frames {}

/// Tous les projets ouverts, toutes fenêtres confondues.
pub fn workspaces(cx: &App) -> Vec<Entity<Workspace>> {
    cx.try_global::<Frames>()
        .map(|frames| {
            frames
                .0
                .iter()
                .filter_map(WeakEntity::upgrade)
                .flat_map(|frame| {
                    let projects = &frame.read(cx).projects;
                    projects.iter().map(|(w, _)| w.clone()).collect::<Vec<_>>()
                })
                .collect()
        })
        .unwrap_or_default()
}

pub struct Frame {
    projects: Vec<(Entity<Workspace>, Subscription)>,
    active: usize,
    store: Option<PathBuf>,
}

pub fn open_window(
    root: Option<PathBuf>,
    store: Option<PathBuf>,
    script: Option<String>,
    cx: &mut App,
) {
    open_tabs(root.into_iter().collect(), 0, store, script, cx);
}

/// Une fenêtre avec un onglet par dossier de `roots`, `active` devant.
pub fn open_tabs(
    roots: Vec<PathBuf>,
    active: usize,
    store: Option<PathBuf>,
    script: Option<String>,
    cx: &mut App,
) {
    let count = cx
        .try_global::<Frames>()
        .map_or(0, |f| f.0.iter().filter(|w| w.upgrade().is_some()).count());
    let mut bounds = WindowBounds::centered(None, size(px(1440.), px(900.)), cx);
    // Chaque fenêtre est décalée de la précédente, pour ne pas la masquer.
    if let WindowBounds::Windowed(rect) = &mut bounds {
        let shift = px(28. * count as f32);
        rect.origin.x += shift;
        rect.origin.y += shift;
    }
    let options = WindowOptions {
        // La barre dessine tout elle-même, mais le système garde le titre pour la barre des tâches, Alt+Tab et les lecteurs d'écran.
        titlebar: Some(TitlebarOptions {
            title: Some("Kiln".into()),
            ..TitleBar::title_bar_options()
        }),
        window_bounds: Some(bounds),
        // Sous Linux, relie la fenêtre à son lanceur (`com.skolln.Kiln.desktop`), donc à son icône.
        app_id: Some("com.skolln.Kiln".into()),
        ..Default::default()
    };
    gpui_kit::open_window(options, cx, move |window, cx| {
        let frame = cx.new(|cx| {
            let mut roots = roots.into_iter();
            let mut frame = Frame::new(roots.next(), store, window, cx);
            for root in roots {
                frame.add(Some(root), window, cx);
            }
            frame.activate(active, window, cx);
            frame
        });
        if let Some(script) = script {
            demo::start(script, frame.clone(), window, cx);
        } else if count == 0 {
            // Au lancement : les outils manquants la première fois, puis les mises à jour.
            let workspace = frame.read(cx).active();
            workspace.update(cx, |workspace, cx| workspace.started(cx));
        }
        frame
    })
    .detach_and_log_err(cx);
}

impl Frame {
    pub fn new(
        root: Option<PathBuf>,
        store: Option<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let frames = &mut cx.default_global::<Frames>().0;
        frames.retain(|f| f.upgrade().is_some());
        let weak = cx.weak_entity();
        cx.global_mut::<Frames>().0.push(weak.clone());
        window.on_window_should_close(cx, move |_, cx| {
            weak.update(cx, |this, cx| this.confirm_close(cx))
                .unwrap_or(true)
        });
        let mut this = Self {
            projects: Vec::new(),
            active: 0,
            store,
        };
        this.add(root, window, cx);
        this
    }

    pub fn active(&self) -> Entity<Workspace> {
        self.projects[self.active].0.clone()
    }

    /// Fermer la fenêtre ne doit perdre le travail d'aucun de ses projets.
    fn confirm_close(&mut self, cx: &mut Context<Self>) -> bool {
        let mut ready = true;
        for (workspace, _) in &self.projects {
            ready &= workspace.update(cx, |w, cx| w.confirm_quit(cx));
        }
        ready
    }

    /// Ouvre `root` dans un nouvel onglet, ou montre l'onglet qui l'a déjà.
    pub fn add(&mut self, root: Option<PathBuf>, window: &mut Window, cx: &mut Context<Self>) {
        let canonical = root
            .as_deref()
            .and_then(|r| rsdev_core::platform::canonical(r).ok());
        if let Some(ix) = canonical.as_deref().and_then(|r| self.position(r, cx)) {
            return self.activate(ix, window, cx);
        }
        let workspace = cx.new(|cx| Workspace::new(root, window, cx));
        if let Some(store) = self.store.clone() {
            workspace.update(cx, |w, cx| w.use_store(store, window, cx));
        }
        let subscription = cx.subscribe_in(&workspace, window, Self::on_event);
        self.projects.push((workspace, subscription));
        self.activate(self.projects.len() - 1, window, cx);
    }

    fn position(&self, root: &Path, cx: &App) -> Option<usize> {
        self.projects
            .iter()
            .position(|(w, _)| w.read(cx).root() == Some(root))
    }

    fn activate(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.active = ix.min(self.projects.len() - 1);
        self.label(cx);
        self.active()
            .update(cx, |w, cx| w.focus_project(window, cx));
        cx.notify();
    }

    /// Donne à chaque projet les onglets à dessiner, et retient ce qui est ouvert.
    fn label(&self, cx: &mut Context<Self>) {
        let tabs: Vec<ProjectTab> = self
            .projects
            .iter()
            .map(|(w, _)| ProjectTab::new(w.read(cx).root()))
            .collect();
        for (workspace, _) in &self.projects {
            workspace.update(cx, |w, cx| w.set_projects(tabs.clone(), self.active, cx));
        }
        self.remember(cx);
    }

    fn remember(&self, cx: &mut Context<Self>) {
        let Some(store) = &self.store else {
            return;
        };
        let roots = |frame: &Frame, cx: &App| -> Vec<PathBuf> {
            frame
                .projects
                .iter()
                .filter_map(|(w, _)| w.read(cx).root().map(Path::to_path_buf))
                .collect()
        };
        let mut open = roots(self, cx);
        let active = self.projects[self.active].0.read(cx).root();
        let open_active = open
            .iter()
            .position(|p| Some(p.as_path()) == active)
            .unwrap_or(0);
        // Les projets des autres fenêtres reviendront aussi.
        let this = cx.entity().entity_id();
        for frame in cx.global::<Frames>().0.clone() {
            if let Some(frame) = frame.upgrade().filter(|f| f.entity_id() != this) {
                open.extend(roots(frame.read(cx), cx));
            }
        }
        if open.is_empty() {
            return;
        }
        let mut state = State::load(store);
        (state.open, state.open_active) = (open, open_active);
        // La mémoire des projets rouverts n'est qu'un confort : `persist` signale déjà un échec.
        state.save(store).ok();
    }

    fn close(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        if self.projects.len() < 2 || ix >= self.projects.len() {
            return;
        }
        let workspace = self.projects[ix].0.clone();
        if !workspace.update(cx, |w, cx| w.confirm_quit(cx)) {
            return self.activate(ix, window, cx);
        }
        drop(self.projects.remove(ix));
        let active = self.active - usize::from(ix < self.active);
        self.activate(active, window, cx);
    }

    fn on_event(
        &mut self,
        _: &Entity<Workspace>,
        event: &WorkspaceEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            WorkspaceEvent::OpenTab(path) => self.add(Some(path.clone()), window, cx),
            WorkspaceEvent::OpenWindow(path) => {
                let (path, store) = (path.clone(), self.store.clone());
                window.defer(cx, move |_, cx| open_window(Some(path), store, None, cx));
            }
            WorkspaceEvent::Activate(ix) => self.activate(*ix, window, cx),
            WorkspaceEvent::Cycle(step) => {
                let count = self.projects.len() as isize;
                let next = (self.active as isize + step).rem_euclid(count);
                self.activate(next as usize, window, cx);
            }
            WorkspaceEvent::Close(ix) => self.close(*ix, window, cx),
            WorkspaceEvent::Renamed => self.label(cx),
        }
    }
}

impl Render for Frame {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_full().child(self.active())
    }
}

#[cfg(test)]
mod tests {
    use super::Frame;
    use gpui_kit::TestAppContext;

    #[gpui_kit::test]
    fn projects_open_in_tabs_and_keep_their_unsaved_work(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let (one, two) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let first = rsdev_core::platform::canonical(one.path()).unwrap();
        let second = rsdev_core::platform::canonical(two.path()).unwrap();
        std::fs::write(second.join("a.txt"), "un").unwrap();
        let (frame, cx) =
            cx.add_window_view(|window, cx| Frame::new(Some(first.clone()), None, window, cx));
        frame.update_in(cx, |frame, window, cx| {
            frame.add(Some(second.clone()), window, cx);
            assert_eq!((frame.projects.len(), frame.active), (2, 1));
            // Rouvrir un dossier déjà là montre son onglet.
            frame.add(Some(first.clone()), window, cx);
            assert_eq!((frame.projects.len(), frame.active), (2, 0));
        });
        let other = frame.read_with(cx, |frame, _| frame.projects[1].0.clone());
        other.update_in(cx, |workspace, window, cx| {
            workspace.open_file(second.join("a.txt"), window, cx);
            let editor = workspace.active_editor().unwrap();
            editor.update(cx, |editor, cx| {
                gpui_kit::EntityInputHandler::replace_text_in_range(editor, None, "x", window, cx)
            });
        });
        cx.run_until_parked();
        frame.update_in(cx, |frame, window, cx| {
            frame.close(1, window, cx);
            assert_eq!((frame.projects.len(), frame.active), (2, 1), "il prévient");
            frame.close(1, window, cx);
            assert_eq!((frame.projects.len(), frame.active), (1, 0));
            // Le dernier projet ne se ferme pas : la fenêtre resterait vide.
            frame.close(0, window, cx);
            assert_eq!(frame.projects.len(), 1);
        });
    }
}

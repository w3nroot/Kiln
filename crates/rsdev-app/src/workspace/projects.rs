//! Ce qu'un projet demande à sa fenêtre : onglets et ouverture d'autres dossiers.

use super::*;

/// Un projet ouvert, tel que son onglet le montre.
#[derive(Clone)]
pub struct ProjectTab {
    pub name: SharedString,
    pub path: SharedString,
}

impl ProjectTab {
    pub fn new(root: Option<&Path>) -> Self {
        // Un dossier distant porte le nom du serveur et de son dossier, pas celui de son miroir.
        let remote = root.and_then(rsdev_core::remote::load).map(|r| {
            let folder = r
                .path
                .trim_end_matches('/')
                .rsplit('/')
                .next()
                .unwrap_or_default();
            format!("{} : {folder}", r.host)
        });
        let name = remote.unwrap_or_else(|| {
            root.and_then(Path::file_name)
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| "Nouveau projet".into())
        });
        Self {
            name: name.into(),
            path: root
                .map(|r| r.display().to_string())
                .unwrap_or_default()
                .into(),
        }
    }

    /// Deux lettres pour la pastille.
    pub fn initials(&self) -> String {
        self.name
            .chars()
            .filter(|c| c.is_alphanumeric())
            .take(2)
            .collect::<String>()
            .to_uppercase()
    }

    /// La couleur de la pastille : toujours la même pour un même nom.
    pub fn color(&self) -> Hsla {
        const COLORS: [u32; 7] = [
            0x3574F0, 0x2E9E6B, 0xC9752E, 0x9355C9, 0xC94F6D, 0x1F93A8, 0x8A8F2A,
        ];
        let hash = self
            .name
            .bytes()
            .fold(0usize, |h, b| h.wrapping_mul(31).wrapping_add(b.into()));
        rgb(COLORS[hash % COLORS.len()]).into()
    }
}

pub enum WorkspaceEvent {
    OpenTab(PathBuf),
    OpenWindow(PathBuf),
    Activate(usize),
    /// Projet suivant (1) ou précédent (-1).
    Cycle(isize),
    Close(usize),
    /// Le dossier du projet a changé.
    Renamed,
}

impl EventEmitter<WorkspaceEvent> for Workspace {}

/// Où ouvrir un dossier quand la fenêtre a déjà un projet.
const CHOICES: [&str; 4] = [
    "Nouvel onglet",
    "Nouvelle fenêtre",
    "Cette fenêtre",
    "Annuler",
];

impl Workspace {
    pub(crate) fn set_projects(
        &mut self,
        tabs: Vec<ProjectTab>,
        active: usize,
        cx: &mut Context<Self>,
    ) {
        self.projects = (tabs, active);
        cx.notify();
    }

    /// Reprend le clavier quand l'onglet du projet revient devant.
    pub(crate) fn focus_project(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.tabs.is_empty() {
            self.focus.focus(window, cx);
        } else {
            self.focus_editor(window, cx);
        }
        self.refresh_from_disk(window, cx);
    }

    pub(super) fn open_folder(
        &mut self,
        _: &OpenFolder,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: None,
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = paths.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            this.update_in(cx, |this, window, cx| this.place(path, window, cx))
                .ok();
        })
        .detach();
    }

    /// Ouvre `path` ici si la place est libre, sinon demande où.
    pub(super) fn place(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        if self.root.is_none() {
            return self.set_root(path, cx);
        }
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let answer = window.prompt(
            PromptLevel::Info,
            &format!("Où ouvrir « {name} » ?"),
            None,
            &CHOICES,
            cx,
        );
        cx.spawn(async move |this, cx| {
            let Ok(choice) = answer.await else {
                return;
            };
            this.update(cx, |this, cx| match choice {
                0 => cx.emit(WorkspaceEvent::OpenTab(path)),
                1 => cx.emit(WorkspaceEvent::OpenWindow(path)),
                2 => this.set_root(path, cx),
                _ => {}
            })
            .ok();
        })
        .detach();
    }

    /// Les dossiers des projets de la fenêtre.
    pub(super) fn project_roots(&self) -> Vec<PathBuf> {
        let tabs = &self.projects.0;
        match tabs.is_empty() {
            // Avant que la fenêtre ait nommé ses onglets (tests), seul ce projet est connu.
            true => self.root.iter().cloned().collect(),
            false => tabs
                .iter()
                .filter(|t| !t.path.is_empty())
                .map(|t| PathBuf::from(t.path.as_ref()))
                .collect(),
        }
    }

    pub(super) fn show_repositories(&mut self, cx: &mut Context<Self>) {
        if self.panel == Some(Panel::Repositories) {
            self.panel = None;
            return cx.notify();
        }
        self.commit = None;
        self.panel = Some(Panel::Repositories);
        let roots = self.project_roots();
        self.repositories
            .update(cx, |view, cx| view.refresh(roots, cx));
        cx.notify();
    }

    /// Clone à côté du projet ouvert, puis ouvre le résultat dans un onglet.
    pub(super) fn clone_repository(&mut self, url: &str, cx: &mut Context<Self>) {
        let Some(parent) = self.root.as_ref().and_then(|r| r.parent()) else {
            return self.report("Ouvrez d'abord un dossier : le clone se place à côté", cx);
        };
        match git::clone_task(url, parent) {
            Ok((task, target)) => {
                self.cloning = Some(target);
                self.run_task(task, cx);
            }
            Err(error) => self.report(format!("Clonage : {error}"), cx),
        }
    }

    /// Un clonage qui a échoué ne laisse pas de dépôt : rien ne s'ouvre.
    pub(super) fn open_clone(&mut self, cx: &mut Context<Self>) {
        if let Some(target) = self.cloning.take_if(|t| t.join(".git").is_dir()) {
            self.open_repository(target, cx);
        }
    }

    pub(super) fn show_docker(&mut self, cx: &mut Context<Self>) {
        if self.panel == Some(Panel::Docker) {
            self.panel = None;
            return cx.notify();
        }
        self.commit = None;
        self.panel = Some(Panel::Docker);
        let root = self.root.clone();
        self.docker.update(cx, |view, cx| view.refresh(root, cx));
        cx.notify();
    }

    pub(super) fn show_kube(&mut self, cx: &mut Context<Self>) {
        if self.panel == Some(Panel::Kube) {
            self.panel = None;
            return cx.notify();
        }
        self.commit = None;
        self.panel = Some(Panel::Kube);
        self.kube.update(cx, |view, cx| view.refresh(cx));
        cx.notify();
    }

    pub(super) fn show_github(&mut self, cx: &mut Context<Self>) {
        if self.panel == Some(Panel::Github) {
            self.panel = None;
            return cx.notify();
        }
        self.commit = None;
        self.panel = Some(Panel::Github);
        let root = self.root.clone();
        self.github.update(cx, |view, cx| view.refresh(root, cx));
        cx.notify();
    }

    pub(super) fn open_repository(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        if Some(&path) != self.root.as_ref() {
            cx.emit(WorkspaceEvent::OpenTab(path));
        }
    }

    /// Le « + » de la barre de titre : un dossier de plus, en onglet.
    pub(super) fn add_project(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: true,
            prompt: None,
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = paths.await else {
                return;
            };
            this.update(cx, |this, cx| {
                for path in paths {
                    // Un onglet encore vide reçoit le premier dossier.
                    match this.root {
                        None => this.set_root(path, cx),
                        Some(_) => cx.emit(WorkspaceEvent::OpenTab(path)),
                    }
                }
            })
            .ok();
        })
        .detach();
    }

    pub(super) fn new_window(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: true,
            prompt: None,
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = paths.await else {
                return;
            };
            this.update(cx, |_, cx| {
                for path in paths {
                    cx.emit(WorkspaceEvent::OpenWindow(path));
                }
            })
            .ok();
        })
        .detach();
    }
}

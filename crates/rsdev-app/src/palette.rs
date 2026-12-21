//! La palette : chercher un fichier (⌘P) ou un texte dans le projet (⇧⌘F).

use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

use gpui_kit::component::{
    ActiveTheme as _, h_flex,
    input::{Escape, Input, InputEvent, InputState, MoveDown, MoveUp},
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use rsdev_core::search;
use rsdev_core::search::fold;

const LIMIT: usize = 200;
const NEW_BRANCH: &str = "créer la branche";

#[derive(Clone, Copy, PartialEq)]
pub enum Mode {
    Files,
    Text,
    /// Le même texte, dans tous les projets de la fenêtre.
    AllText,
    /// Une liste d'usages, que la saisie filtre.
    Usages,
    /// Les symboles du projet, que le serveur de langage cherche.
    Symbols,
    /// Le chemin d'un fichier à créer.
    NewFile,
    /// Le nouveau chemin du fichier actif.
    MoveFile,
    /// Les branches locales ; un nom inconnu en crée une.
    Branches,
    /// La branche à fusionner dans la courante.
    Merge,
    /// Les serveurs PostgreSQL à explorer.
    Connect,
    /// Les commandes du projet à lancer.
    Run,
    /// Les versions gardées du fichier actif.
    History,
    /// « Chercher partout » : les actions, puis les fichiers.
    Commands,
    /// Les fichiers consultés récemment.
    Recent,
    /// Un numéro de ligne.
    Line,
    /// La branche sur laquelle rejouer la courante.
    Rebase,
    /// Le nom d'une branche à créer sur un commit.
    BranchAt,
    /// L'adresse d'un dépôt à cloner.
    Clone,
    /// L'extension d'un brouillon à créer.
    Scratch,
    /// La condition d'un point d'arrêt ; vide, elle l'enlève.
    Condition,
    /// Une simple saisie : le nouveau nom.
    Rename,
    /// Un choix dans une liste, que la saisie filtre : le workspace sait pourquoi.
    Choose,
    /// Un texte libre, dont le workspace sait pourquoi on le demande.
    Ask,
}

/// Une action proposée par « Chercher partout ».
pub struct Command {
    pub name: &'static str,
    pub keys: &'static str,
}

pub enum PaletteEvent {
    /// Ouvrir un fichier, éventuellement à une ligne et une colonne (à partir de 0).
    Open(PathBuf, Option<(u32, u32)>),
    Dismiss,
    Rename(String),
    /// La saisie a changé et les résultats viennent d'ailleurs.
    Query(String),
    /// Lancer l'action de ce rang.
    Command(usize),
    /// Aller à « ligne:colonne ».
    Line(String),
    /// Un chemin saisi, pour créer ou déplacer un fichier.
    Path(Mode, String),
    /// Aller sur une branche, à créer si le booléen est vrai.
    Branch(String, bool),
    Merge(String),
    /// La branche sur laquelle rejouer.
    Rebase(String),
    /// Le serveur de base de données choisi.
    Connect(rsdev_core::database::Source),
    /// La commande du projet choisie.
    Run(String),
    /// Le fichier d'une version de l'historique local.
    Version(PathBuf),
    /// La clé de la ligne choisie dans un [`Mode::Choose`].
    Chosen(String),
}

#[derive(Clone)]
struct Row {
    /// Le rang d'une action, pour « Chercher partout ».
    command: Option<usize>,
    path: PathBuf,
    at: Option<(u32, u32)>,
    title: SharedString,
    detail: SharedString,
}

impl Row {
    fn file(root: &Path, relative: &str) -> Self {
        let (dir, name) = relative.rsplit_once('/').unwrap_or(("", relative));
        Row {
            command: None,
            path: root.join(relative),
            at: None,
            title: name.to_owned().into(),
            detail: dir.to_owned().into(),
        }
    }

    fn from_match(found: search::Match, root: Option<&Path>) -> Self {
        // Sans racine (usages), le nom du fichier et son dossier suffisent à le reconnaître.
        let shown = match root {
            Some(root) => found
                .path
                .strip_prefix(root)
                .unwrap_or(&found.path)
                .to_path_buf(),
            None => {
                let mut parts: Vec<_> = found.path.components().rev().take(2).collect();
                parts.reverse();
                parts.into_iter().collect()
            }
        };
        Row {
            command: None,
            detail: format!("{}:{}", shown.display(), found.line + 1).into(),
            title: found.text.into(),
            at: Some((found.line, found.column)),
            path: found.path,
        }
    }
}

pub struct Palette {
    mode: Mode,
    root: PathBuf,
    files: Arc<Vec<String>>,
    /// Les projets fouillés par [`Mode::AllText`].
    roots: Vec<PathBuf>,
    /// Les adresses proposées par [`Mode::Connect`], et celle qu'on a saisie.
    urls: Vec<rsdev_core::database::Source>,
    typed: Option<rsdev_core::database::Source>,
    input: Entity<InputState>,
    rows: Vec<Row>,
    /// Les usages avant filtrage.
    all: Vec<Row>,
    selected: usize,
    scroll: UniformListScrollHandle,
    search: Task<()>,
    _input: Subscription,
}

impl EventEmitter<PaletteEvent> for Palette {}

impl Palette {
    pub fn new(mode: Mode, root: PathBuf, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let placeholder = match mode {
            Mode::Files => "Nom de fichier…",
            Mode::Text => "Texte à chercher dans le projet…",
            Mode::AllText => "Texte à chercher dans tous les projets ouverts…",
            Mode::Usages => "Filtrer la liste…",
            Mode::Symbols => "Nom de symbole…",
            Mode::Rename => "Nouveau nom…",
            Mode::Scratch => "Extension du brouillon…",
            Mode::Clone => "Adresse à cloner à côté de ce projet…",
            Mode::Rebase => "Rejouer la branche actuelle sur…",
            Mode::BranchAt => "Nom de la nouvelle branche…",
            Mode::Condition => "Condition (vide : toujours s'arrêter)…",
            Mode::Commands => "Chercher une action ou un fichier…",
            Mode::Recent => "Fichiers récents…",
            Mode::Line => "Ligne, ou ligne:colonne…",
            Mode::Branches => "Branche à ouvrir ou à créer…",
            Mode::Merge => "Branche à fusionner dans la branche actuelle…",
            Mode::History => "Version à reprendre…",
            Mode::Run => "Commande à lancer…",
            Mode::Connect => "Choisir une base, ou coller une adresse postgres://…",
            Mode::NewFile => "Chemin du nouveau fichier (« / » à la fin : un dossier)…",
            Mode::MoveFile => "Nouveau chemin du fichier…",
            Mode::Choose => "Choisir…",
            Mode::Ask => "Saisie…",
        };
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder));
        let subscription = cx.subscribe(&input, |this, _, event, cx| match event {
            InputEvent::Change => this.refresh(cx),
            InputEvent::PressEnter { .. } if this.mode == Mode::Rename => {
                let name = this.input.read(cx).value().trim().to_owned();
                cx.emit(if name.is_empty() {
                    PaletteEvent::Dismiss
                } else {
                    PaletteEvent::Rename(name)
                });
            }
            InputEvent::PressEnter { .. } if this.mode == Mode::Clone => {
                let url = this.input.read(cx).value().trim().to_owned();
                cx.emit(PaletteEvent::Path(Mode::Clone, url));
            }
            InputEvent::PressEnter { .. } if this.mode == Mode::Ask => {
                let text = this.input.read(cx).value().trim().to_owned();
                cx.emit(PaletteEvent::Path(Mode::Ask, text));
            }
            InputEvent::PressEnter { .. } if this.mode == Mode::BranchAt => {
                let name = this.input.read(cx).value().trim().to_owned();
                cx.emit(PaletteEvent::Path(Mode::BranchAt, name));
            }
            InputEvent::PressEnter { .. } if this.mode == Mode::Condition => {
                let condition = this.input.read(cx).value().trim().to_owned();
                cx.emit(PaletteEvent::Path(Mode::Condition, condition));
            }
            InputEvent::PressEnter { .. }
                if matches!(
                    this.mode,
                    Mode::NewFile | Mode::MoveFile | Mode::Line | Mode::Scratch
                ) =>
            {
                let name = this.input.read(cx).value().trim().to_owned();
                cx.emit(if name.is_empty() {
                    PaletteEvent::Dismiss
                } else {
                    match this.mode {
                        Mode::Line => PaletteEvent::Line(name),
                        mode => PaletteEvent::Path(mode, name),
                    }
                });
            }
            InputEvent::PressEnter { .. } => this.confirm(this.selected, cx),
            _ => {}
        });
        input.update(cx, |input, cx| input.focus(window, cx));
        let mut this = Self {
            mode,
            root,
            files: Arc::default(),
            roots: Vec::new(),
            urls: Vec::new(),
            typed: None,
            input,
            rows: Vec::new(),
            all: Vec::new(),
            selected: 0,
            scroll: UniformListScrollHandle::new(),
            search: Task::ready(()),
            _input: subscription,
        };
        if matches!(mode, Mode::Files | Mode::Commands) && !this.root.as_os_str().is_empty() {
            let root = this.root.clone();
            let files = cx.background_spawn(async move { search::files(&root) });
            this.search = cx.spawn(async move |this, cx| {
                let files = files.await;
                this.update(cx, |this, cx| {
                    this.files = Arc::new(files);
                    this.refresh(cx);
                })
                .ok();
            });
        }
        this
    }

    pub fn rename(name: String, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut this = Self::new(Mode::Rename, PathBuf::new(), window, cx);
        this.input
            .update(cx, |input, cx| input.set_value(name, window, cx));
        this.rows.clear();
        this
    }

    /// Une saisie de chemin, préremplie.
    pub fn path(
        (mode, value): (Mode, String),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let this = Self::new(mode, PathBuf::new(), window, cx);
        this.input
            .update(cx, |input, cx| input.set_value(value, window, cx));
        this
    }

    pub fn branches(
        branches: Vec<(String, bool)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut this = Self::new(Mode::Branches, PathBuf::new(), window, cx);
        this.all = branches
            .into_iter()
            .map(|(name, current)| Row {
                command: None,
                path: PathBuf::from(&name),
                at: None,
                title: name.into(),
                detail: if current { "branche actuelle" } else { "" }.into(),
            })
            .collect();
        this.rows = this.all.clone();
        this
    }

    /// Une liste de (clé, titre, détail) où choisir une ligne.
    pub fn choose(
        (placeholder, items): (&'static str, Vec<(String, String, String)>),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut this = Self::new(Mode::Choose, PathBuf::new(), window, cx);
        this.all = items
            .into_iter()
            .map(|(key, title, detail)| Row {
                command: None,
                path: PathBuf::from(key),
                at: None,
                title: title.into(),
                detail: detail.into(),
            })
            .collect();
        this.rows = this.all.clone();
        this.input.update(cx, |input, cx| {
            input.set_placeholder(placeholder, window, cx)
        });
        this
    }

    /// Un texte à saisir, avec une valeur de départ.
    pub fn ask(
        (placeholder, initial): (SharedString, String),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let this = Self::new(Mode::Ask, PathBuf::new(), window, cx);
        this.input.update(cx, |input, cx| {
            input.set_placeholder(placeholder, window, cx);
            input.set_value(initial, window, cx);
        });
        this
    }

    pub fn merge(
        branches: Vec<(String, bool)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut this = Self::branches(branches, window, cx);
        this.mode = Mode::Merge;
        this.input.update(cx, |input, cx| {
            input.set_placeholder("Branche à fusionner dans la branche actuelle…", window, cx)
        });
        this
    }

    pub fn rebase(
        branches: Vec<(String, bool)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut this = Self::merge(branches, window, cx);
        this.mode = Mode::Rebase;
        this.input.update(cx, |input, cx| {
            input.set_placeholder("Rejouer la branche actuelle sur…", window, cx)
        });
        this
    }

    pub fn history(
        versions: Vec<rsdev_core::history::Version>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut this = Self::new(Mode::History, PathBuf::new(), window, cx);
        this.all = versions
            .into_iter()
            .map(|version| Row {
                command: None,
                path: version.path,
                at: None,
                title: format!("{} — {}", version.age, version.change).into(),
                detail: format!("{} ligne(s)", version.lines).into(),
            })
            .collect();
        this.rows = this.all.clone();
        this
    }

    pub fn connections(
        found: Vec<rsdev_core::database::Found>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut this = Self::new(Mode::Connect, PathBuf::new(), window, cx);
        this.all = found
            .iter()
            .enumerate()
            .map(|(ix, found)| Row {
                command: Some(ix),
                path: PathBuf::new(),
                at: None,
                title: found.source.name().into(),
                detail: format!("{} · {}", found.name, found.file).into(),
            })
            .collect();
        this.urls = found.into_iter().map(|f| f.source).collect();
        this.rows = this.all.clone();
        this
    }

    pub fn tasks(labels: Vec<String>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut this = Self::new(Mode::Run, PathBuf::new(), window, cx);
        this.all = labels
            .into_iter()
            .map(|label| Row {
                command: None,
                path: PathBuf::new(),
                at: None,
                title: label.into(),
                detail: "".into(),
            })
            .collect();
        this.rows = this.all.clone();
        this
    }

    /// La recherche dans plusieurs projets : chaque résultat dit d'où il vient.
    pub fn everywhere(roots: Vec<PathBuf>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut this = Self::new(Mode::AllText, PathBuf::new(), window, cx);
        this.roots = roots;
        this
    }

    pub fn commands(
        (commands, root): (Vec<Command>, PathBuf),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut this = Self::new(Mode::Commands, root, window, cx);
        this.all = commands
            .into_iter()
            .enumerate()
            .map(|(ix, command)| Row {
                command: Some(ix),
                path: PathBuf::new(),
                at: None,
                title: command.name.into(),
                detail: crate::appearance::keys(command.keys),
            })
            .collect();
        this.rows = this.all.clone();
        this
    }

    pub fn recent(
        (files, root): (Vec<PathBuf>, PathBuf),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut this = Self::new(Mode::Recent, PathBuf::new(), window, cx);
        this.all = files
            .iter()
            .filter_map(|p| p.strip_prefix(&root).ok()?.to_str())
            .map(|relative| Row::file(&root, relative))
            .collect();
        this.rows = this.all.clone();
        this
    }

    pub fn usages(
        matches: Vec<search::Match>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut this = Self::new(Mode::Usages, PathBuf::new(), window, cx);
        this.all = matches
            .into_iter()
            .map(|m| Row::from_match(m, None))
            .collect();
        this.rows = this.all.clone();
        this
    }

    pub fn set_query(&mut self, query: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.input.update(cx, |input, cx| {
            input.set_value(query.to_owned(), window, cx)
        });
        self.refresh(cx);
    }

    pub fn set_matches(&mut self, matches: Vec<search::Match>, cx: &mut Context<Self>) {
        let root = self.root.clone();
        self.rows = matches
            .into_iter()
            .take(LIMIT)
            .map(|m| Row::from_match(m, Some(&root)))
            .collect();
        self.selected = 0;
        cx.notify();
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        let query = self.input.read(cx).value().to_string();
        self.selected = 0;
        match self.mode {
            Mode::Rename
            | Mode::NewFile
            | Mode::MoveFile
            | Mode::Line
            | Mode::Condition
            | Mode::Scratch
            | Mode::BranchAt
            | Mode::Ask
            | Mode::Clone => {}
            Mode::Commands => {
                let lower = fold(query.trim());
                self.rows = self
                    .all
                    .iter()
                    .filter(|r| fold(&r.title).contains(&lower))
                    .cloned()
                    .collect();
                if !lower.is_empty() {
                    let files = search::rank(&self.files, &lower, 30);
                    self.rows
                        .extend(files.into_iter().map(|f| Row::file(&self.root, f)));
                }
                cx.notify();
            }
            Mode::Symbols => cx.emit(PaletteEvent::Query(query)),
            Mode::Branches => {
                let name = query.trim();
                let lower = fold(name);
                self.rows = self
                    .all
                    .iter()
                    .filter(|r| fold(&r.title).contains(&lower))
                    .cloned()
                    .collect();
                if !name.is_empty() && !self.all.iter().any(|r| r.title.as_ref() == name) {
                    self.rows.push(Row {
                        command: None,
                        path: PathBuf::from(name),
                        at: None,
                        title: name.to_owned().into(),
                        detail: NEW_BRANCH.into(),
                    });
                }
                cx.notify();
            }
            Mode::Connect => {
                self.typed = rsdev_core::database::Source::parse(&query);
                self.rows = match &self.typed {
                    Some(url) => vec![Row {
                        command: None,
                        path: PathBuf::new(),
                        at: None,
                        title: url.name().into(),
                        detail: "Se connecter".into(),
                    }],
                    None => {
                        let query = fold(&query);
                        self.all
                            .iter()
                            .filter(|r| {
                                fold(&r.title).contains(&query) || fold(&r.detail).contains(&query)
                            })
                            .cloned()
                            .collect()
                    }
                };
                cx.notify();
            }
            Mode::Usages
            | Mode::Recent
            | Mode::Merge
            | Mode::Rebase
            | Mode::History
            | Mode::Choose
            | Mode::Run => {
                let query = fold(&query);
                self.rows = self
                    .all
                    .iter()
                    .filter(|r| fold(&r.title).contains(&query) || fold(&r.detail).contains(&query))
                    .cloned()
                    .collect();
                cx.notify();
            }
            // La liste des fichiers n'est pas encore arrivée : sa tâche rafraîchira.
            Mode::Files if self.files.is_empty() => {}
            Mode::Files => {
                self.rows = search::rank(&self.files, &query, LIMIT)
                    .into_iter()
                    .map(|file| Row::file(&self.root, file))
                    .collect();
                cx.notify();
            }
            Mode::AllText => {
                let roots = self.roots.clone();
                self.search = cx.spawn(async move |this, cx| {
                    cx.background_executor()
                        .timer(std::time::Duration::from_millis(150))
                        .await;
                    let searched = roots.clone();
                    let found = cx
                        .background_spawn(async move { search::grep_all(&searched, &query, LIMIT) })
                        .await;
                    this.update(cx, |this, cx| {
                        this.rows = found
                            .into_iter()
                            .map(|m| {
                                // Le dossier au-dessus du projet : son nom précède le chemin.
                                let above = roots
                                    .iter()
                                    .find(|r| m.path.starts_with(r))
                                    .and_then(|r| r.parent());
                                Row::from_match(m, above)
                            })
                            .collect();
                        this.selected = 0;
                        cx.notify();
                    })
                    .ok();
                });
            }
            Mode::Text => {
                let root = self.root.clone();
                // Remplacer la tâche annule la recherche précédente ; le délai évite de chercher à chaque frappe.
                self.search = cx.spawn(async move |this, cx| {
                    cx.background_executor()
                        .timer(std::time::Duration::from_millis(150))
                        .await;
                    let search_root = root.clone();
                    let found = cx
                        .background_spawn(async move { search::grep(&search_root, &query, LIMIT) })
                        .await;
                    this.update(cx, |this, cx| {
                        this.rows = found
                            .into_iter()
                            .map(|m| Row::from_match(m, Some(&root)))
                            .collect();
                        this.selected = 0;
                        cx.notify();
                    })
                    .ok();
                });
            }
        }
    }

    fn select(&mut self, delta: isize, cx: &mut Context<Self>) {
        if self.rows.is_empty() {
            return;
        }
        let len = self.rows.len() as isize;
        self.selected = (self.selected as isize + delta).rem_euclid(len) as usize;
        self.scroll
            .scroll_to_item(self.selected, ScrollStrategy::Center);
        cx.notify();
    }

    fn confirm(&mut self, ix: usize, cx: &mut Context<Self>) {
        if let Some(row) = self.rows.get(ix) {
            // Avant les commandes : ici, `command` désigne une adresse.
            if self.mode == Mode::Connect {
                let chosen = match row.command {
                    Some(ix) => self.urls.get(ix),
                    None => self.typed.as_ref(),
                };
                if let Some(url) = chosen {
                    cx.emit(PaletteEvent::Connect(url.clone()));
                }
                return;
            }
            if let Some(command) = row.command {
                return cx.emit(PaletteEvent::Command(command));
            }
            if self.mode == Mode::Branches {
                let create = row.detail.as_ref() == NEW_BRANCH;
                return cx.emit(PaletteEvent::Branch(row.title.to_string(), create));
            }
            if self.mode == Mode::Rebase {
                return cx.emit(PaletteEvent::Rebase(row.title.to_string()));
            }
            if self.mode == Mode::Merge {
                return cx.emit(PaletteEvent::Merge(row.title.to_string()));
            }
            if self.mode == Mode::Run {
                return cx.emit(PaletteEvent::Run(row.title.to_string()));
            }
            if self.mode == Mode::Choose {
                return cx.emit(PaletteEvent::Chosen(
                    row.path.to_string_lossy().into_owned(),
                ));
            }
            if self.mode == Mode::History {
                return cx.emit(PaletteEvent::Version(row.path.clone()));
            }
            cx.emit(PaletteEvent::Open(row.path.clone(), row.at));
        }
    }
}

impl Render for Palette {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let list = uniform_list(
            "results",
            self.rows.len(),
            cx.processor(|this, range: std::ops::Range<usize>, _, cx| {
                range
                    .filter_map(|ix| {
                        let row = this.rows.get(ix)?;
                        Some(
                            h_flex()
                                .id(ix)
                                .w_full()
                                .h(px(28.))
                                .px_3()
                                .gap_3()
                                .justify_between()
                                .when(ix == this.selected, |d| d.bg(cx.theme().accent))
                                .child(div().flex_1().min_w_0().truncate().child(row.title.clone()))
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(cx.theme().muted_foreground)
                                        .child(row.detail.clone()),
                                )
                                .on_click(cx.listener(move |this, _, _, cx| this.confirm(ix, cx))),
                        )
                    })
                    .collect::<Vec<_>>()
            }),
        )
        .track_scroll(&self.scroll)
        .h(px(28. * self.rows.len().min(14) as f32));

        v_flex()
            .occlude()
            .w(px(720.))
            .p_2()
            .gap_2()
            .rounded_lg()
            .border_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().popover)
            .shadow_lg()
            .capture_action(cx.listener(|this, _: &MoveUp, _, cx| this.select(-1, cx)))
            .capture_action(cx.listener(|this, _: &MoveDown, _, cx| this.select(1, cx)))
            .capture_action(cx.listener(|_, _: &Escape, _, cx| cx.emit(PaletteEvent::Dismiss)))
            .on_mouse_down_out(cx.listener(|_, _, _, cx| cx.emit(PaletteEvent::Dismiss)))
            .child(Input::new(&self.input))
            .child(list)
    }
}

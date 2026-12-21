//! La vue « Commit » : les fichiers changés, leurs différences et le message.

use std::{
    collections::{HashMap, HashSet},
    ops::Range,
    path::PathBuf,
};

use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Sizable as _,
    button::{Button, ButtonVariants as _},
    checkbox::Checkbox,
    diff::{Diff, DiffFile, DiffState},
    h_flex,
    input::{Input, InputEvent, InputState},
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use rsdev_core::git::{self, Change, File};
use rsdev_core::gitops::{Plan, Reset, Rewrite};
use rsdev_core::partial::{self, Hunk};

pub enum CommitEvent {
    /// Des fichiers ont été remis dans l'état de `HEAD`.
    Restored,
    /// Un commit a été rejoué ou annulé : des fichiers ont changé.
    Applied(String),
    /// Nommer une branche à créer sur ce commit.
    BranchFrom(String),
    /// Réécrire un commit de la branche courante.
    Rewrite(String, Rewrite),
    /// Reformuler : le workspace demande le nouveau titre.
    Reword(String),
    /// Poser une étiquette sur ce commit.
    TagAt(String),
    ResetTo(String, Reset),
    /// Envoyer la branche, une fois le commit fait.
    Push,
    /// Une branche a été glissée sur la branche courante : fusionner ou rebaser.
    DropBranch(String),
    /// Une branche (la seconde) a été glissée sur une autre branche (la première) : se placer dessus, puis proposer.
    SwitchAndDrop(String, String),
    /// Préparer un rebase interactif depuis ce commit.
    Interactive(String),
    /// Rejouer la zone dans cet ordre, avec ces actions.
    ApplyPlan(String, Vec<(String, Plan)>),
    /// Un cherry-pick ou une annulation s'est arrêté sur des conflits.
    Conflicts,
    Committed(String),
    Failed(String),
    Close,
}

/// Une liste de commits qui n'est pas tout le journal : un fichier, une comparaison, une mise de côté.
struct Scope {
    title: SharedString,
    patches: Vec<String>,
    /// Ce sont de vrais commits de la branche, sur lesquels on peut agir.
    real: bool,
}

pub struct CommitView {
    root: PathBuf,
    top: PathBuf,
    files: Vec<File>,
    /// Les fichiers décochés.
    excluded: HashSet<String>,
    selected: usize,
    message: Entity<InputState>,
    diff: Entity<DiffState>,
    loading: Task<()>,
    /// À part de `loading` : relire les changements ne doit pas interrompre celle du journal.
    logging: Task<()>,
    /// Lui aussi à part : choisir un commit ne doit pas interrompre la relecture des changements.
    refreshing: Task<()>,
    committing: bool,
    /// Le prochain commit corrige le dernier.
    amending: bool,
    /// Le détail du message corrigé, que le champ d'une ligne ne montre pas.
    body: String,
    /// Une fusion attend sa validation.
    merging: bool,
    /// Le fichier dont l'abandon attend une confirmation.
    discarding: Option<String>,
    /// L'historique est affiché à la place des changements.
    history: Option<Vec<git::Commit>>,
    /// La branche courante : on ne lâche une autre branche que sur elle.
    current: String,
    graph: Vec<git::Row>,
    /// Le nombre de voies de la ligne la plus large : toutes les lignes réservent la même largeur, pour que les textes s'alignent.
    graph_lanes: usize,
    /// L'historique d'un fichier ou de lignes : son titre et les différences de chaque commit.
    scope: Option<Scope>,
    /// Le journal en entier, avant le filtre de la saisie.
    full: Vec<git::Commit>,
    /// Le défilement de la liste, pour amener un commit à l'écran.
    list_scroll: ScrollHandle,
    filter: Entity<InputState>,
    /// Les blocs du fichier choisi, et ceux qu'on laisse de côté, par fichier.
    hunks: Vec<Hunk>,
    skipped: HashMap<String, HashSet<usize>>,
    /// Le bouton qui attend sa confirmation.
    confirming: Option<&'static str>,
    push_after: bool,
    /// Le rebase interactif en préparation : le premier commit, et la liste modifiable.
    plan: Option<(String, Vec<(git::Commit, Plan)>)>,
    /// L'action sur un commit qui attend une confirmation.
    applying: Option<git::Action>,
    _input: Subscription,
    _filter: Subscription,
}

impl EventEmitter<CommitEvent> for CommitView {}

impl CommitView {
    pub fn new(root: PathBuf, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let message = cx.new(|cx| InputState::new(window, cx).placeholder("Message du commit…"));
        message.update(cx, |input, cx| input.focus(window, cx));
        let subscription = cx.subscribe_in(&message, window, |this, _, event, window, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                this.commit(window, cx);
            }
        });
        let filter = cx.new(|cx| {
            InputState::new(window, cx).placeholder("Filtrer : message, auteur, hash, étiquette…")
        });
        let filtering = cx.subscribe(&filter, |this, _, event, cx| {
            if matches!(event, InputEvent::Change) && this.scope.is_none() && this.history.is_some()
            {
                this.apply_filter(cx);
            }
        });
        let mut this = Self {
            top: root.clone(),
            root,
            files: Vec::new(),
            excluded: HashSet::new(),
            selected: 0,
            message,
            diff: cx.new(|cx| DiffState::new(Vec::new(), cx)),
            loading: Task::ready(()),
            logging: Task::ready(()),
            refreshing: Task::ready(()),
            committing: false,
            amending: false,
            body: String::new(),
            merging: false,
            discarding: None,
            history: None,
            current: String::new(),
            graph: Vec::new(),
            graph_lanes: 1,
            scope: None,
            full: Vec::new(),
            list_scroll: ScrollHandle::new(),
            filter,
            hunks: Vec::new(),
            skipped: HashMap::new(),
            confirming: None,
            push_after: false,
            plan: None,
            applying: None,
            _input: subscription,
            _filter: filtering,
        };
        this.refresh(cx);
        this
    }

    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        let root = self.root.clone();
        let changed = cx.background_spawn(async move { git::changed_files(&root) });
        self.refreshing = cx.spawn(async move |this, cx| {
            let changed = changed.await;
            this.update(cx, |this, cx| {
                let Some((top, files)) = changed else {
                    cx.emit(CommitEvent::Failed(
                        "Ce dossier n'est pas un dépôt Git".into(),
                    ));
                    return;
                };
                this.merging = rsdev_core::merge::merging(&top);
                this.top = top;
                this.files = files;
                // Une relecture pendant qu'on lit l'historique ne change pas ce qui est affiché.
                if this.history.is_some() {
                    return cx.notify();
                }
                this.select(this.selected.min(this.files.len().saturating_sub(1)), cx);
            })
            .ok();
        });
    }

    /// Les commits d'un fichier, ou de certaines de ses lignes.
    pub fn show_file_history(
        &mut self,
        path: PathBuf,
        lines: Option<Range<usize>>,
        cx: &mut Context<Self>,
    ) {
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        let title: SharedString = match &lines {
            Some(l) => format!("{name}, lignes {} à {}", l.start + 1, l.end).into(),
            None => name.into_owned().into(),
        };
        let log = cx.background_spawn(async move { git::file_log(&path, lines) });
        self.show_scope(title, true, log, cx);
    }

    /// Montre une liste de commits (et leurs différences) à la place du journal.
    pub fn show_scope(
        &mut self,
        title: impl Into<SharedString>,
        real: bool,
        log: Task<Vec<(git::Commit, String)>>,
        cx: &mut Context<Self>,
    ) {
        let title = title.into();
        self.logging = cx.spawn(async move |this, cx| {
            let (commits, patches): (Vec<_>, Vec<_>) = log.await.into_iter().unzip();
            this.update(cx, |this, cx| {
                this.graph = Vec::new();
                this.scope = Some(Scope {
                    title,
                    patches,
                    real,
                });
                this.history = Some(commits);
                this.select(0, cx);
            })
            .ok();
        });
    }

    /// Garde du journal ce qui contient la saisie, sans tenir compte des accents.
    fn apply_filter(&mut self, cx: &mut Context<Self>) {
        let query = rsdev_core::search::fold(self.filter.read(cx).value().trim());
        let shown: Vec<git::Commit> = self
            .full
            .iter()
            .filter(|c| {
                query.is_empty()
                    || [&c.subject, &c.author, &c.hash]
                        .into_iter()
                        .chain(&c.refs)
                        .any(|f| rsdev_core::search::fold(f).contains(&query))
            })
            .cloned()
            .collect();
        // Le graphe n'a de sens que pour le journal entier.
        self.graph = if query.is_empty() {
            git::graph(&self.full)
        } else {
            Vec::new()
        };
        self.graph_lanes = self.graph.iter().map(git::Row::width).max().unwrap_or(1);
        self.history = Some(shown);
        self.select(0, cx);
    }

    pub fn show_history(&mut self, show: bool, cx: &mut Context<Self>) {
        self.scope = None;
        self.plan = None;
        if !show {
            self.history = None;
            self.selected = 0;
            return self.refresh(cx);
        }
        let root = self.root.clone();
        let log = cx.background_spawn(async move {
            let current = git::branches(&root)
                .into_iter()
                .find_map(|(name, current)| current.then_some(name))
                .unwrap_or_default();
            (git::log(&root, 500), current)
        });
        self.logging = cx.spawn(async move |this, cx| {
            let (log, current) = log.await;
            this.update(cx, |this, cx| {
                this.current = current;
                this.full = log;
                this.apply_filter(cx);
            })
            .ok();
        });
    }

    /// Ouvre le journal sur la ligne du commit `hash` ; s'il est plus loin que le journal, ne montre que lui.
    pub fn reveal_commit(&mut self, hash: String, cx: &mut Context<Self>) {
        self.scope = None;
        self.plan = None;
        let root = self.root.clone();
        let log = cx.background_spawn(async move {
            let current = git::branches(&root)
                .into_iter()
                .find_map(|(name, current)| current.then_some(name))
                .unwrap_or_default();
            (git::log(&root, 500), current)
        });
        self.logging = cx.spawn(async move |this, cx| {
            let (log, current) = log.await;
            this.update(cx, |this, cx| {
                this.current = current;
                this.full = log;
                this.apply_filter(cx);
                let found = this
                    .history
                    .as_ref()
                    .and_then(|h| h.iter().position(|c| c.hash == hash));
                match found {
                    Some(ix) => {
                        this.select(ix, cx);
                        this.list_scroll.scroll_to_item(ix);
                    }
                    None => {
                        let dir = this.root.clone();
                        let title = format!("Commit {}", hash.get(..7).unwrap_or(&hash));
                        let log = cx.background_spawn(async move { git::commit_log(&dir, &hash) });
                        this.show_scope(title, true, log, cx);
                    }
                }
            })
            .ok();
        });
    }

    /// Abandonner perd le travail : le premier clic demande, le second agit.
    fn discard(&mut self, file: File, cx: &mut Context<Self>) {
        if self.discarding.as_ref() != Some(&file.path) {
            self.discarding = Some(file.path);
            return cx.notify();
        }
        self.discarding = None;
        match git::restore(&self.top, &file) {
            Ok(()) => cx.emit(CommitEvent::Restored),
            Err(error) => cx.emit(CommitEvent::Failed(error)),
        }
        self.refresh(cx);
    }

    fn select(&mut self, ix: usize, cx: &mut Context<Self>) {
        self.selected = ix;
        self.discarding = None;
        self.applying = None;
        self.confirming = None;
        cx.notify();
        let top = self.top.clone();
        let patch = match &self.history {
            Some(_) if self.scope.is_some() => self
                .scope
                .as_ref()
                .and_then(|scope| scope.patches.get(ix))
                .map(|patch| Task::ready((patch.clone(), Vec::new()))),
            Some(commits) => commits.get(ix).cloned().map(|commit| {
                cx.background_spawn(async move { (git::show(&top, &commit.hash), Vec::new()) })
            }),
            // Les blocs à cocher viennent d'un diff sans contexte : le plus fin possible.
            None => self.files.get(ix).cloned().map(|file| {
                cx.background_spawn(
                    async move { (git::diff(&top, &file), partial::hunks(&top, &file)) },
                )
            }),
        };
        let Some(patch) = patch else {
            self.diff = cx.new(|cx| DiffState::new(Vec::new(), cx));
            return;
        };
        self.loading = cx.spawn(async move |this, cx| {
            let (patch, hunks) = patch.await;
            this.update(cx, |this, cx| {
                // Un fichier binaire ou un patch illisible s'affiche vide.
                let files = DiffFile::parse(&patch).unwrap_or_default();
                // Les blocs ne se choisissent que pour un fichier à valider.
                this.hunks = hunks;
                this.diff = cx.new(|cx| DiffState::new(files, cx));
                cx.notify();
            })
            .ok();
        });
    }

    fn chosen(&self) -> Vec<File> {
        self.files
            .iter()
            .filter(|f| !self.excluded.contains(&f.path))
            .cloned()
            .collect()
    }

    pub fn commit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.commit_then(false, window, cx)
    }

    fn commit_then(&mut self, push: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.committing {
            return;
        }
        self.committing = true;
        self.push_after = push;
        let (top, files) = (self.top.clone(), self.chosen());
        let skipped: HashMap<String, HashSet<usize>> = self
            .skipped
            .iter()
            .filter(|(path, set)| !set.is_empty() && files.iter().any(|f| &f.path == *path))
            .map(|(path, set)| (path.clone(), set.clone()))
            .collect();
        let mut message = self.message.read(cx).value().to_string();
        let amending = self.amending;
        if amending && !self.body.is_empty() && !message.trim().is_empty() {
            message = format!("{message}\n\n{}", self.body);
        }
        // Les hooks peuvent être longs : la validation se fait hors de l'interface.
        let result = cx.background_spawn(async move {
            match amending {
                true if !skipped.is_empty() => partial::amend(&top, &files, &skipped, &message),
                true => git::amend(&top, &files, &message),
                false if !skipped.is_empty() => partial::commit(&top, &files, &skipped, &message),
                false => git::commit(&top, &files, &message),
            }
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = result.await;
            this.update_in(cx, |this, window, cx| {
                this.committing = false;
                match result {
                    Ok(summary) => {
                        this.message.update(cx, |m, cx| m.set_value("", window, cx));
                        this.excluded.clear();
                        this.skipped.clear();
                        this.amending = false;
                        this.refresh(cx);
                        cx.emit(CommitEvent::Committed(summary));
                        if std::mem::take(&mut this.push_after) {
                            cx.emit(CommitEvent::Push);
                        }
                    }
                    Err(error) => {
                        this.push_after = false;
                        cx.emit(CommitEvent::Failed(error));
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Met de côté la sélection (fichiers cochés, blocs cochés), le message sert de nom ; le reste du travail n'est pas
    /// touché.
    fn stash_selection(&mut self, cx: &mut Context<Self>) {
        if self.committing {
            return;
        }
        self.committing = true;
        let (top, files) = (self.top.clone(), self.chosen());
        let skipped: HashMap<String, HashSet<usize>> = self
            .skipped
            .iter()
            .filter(|(path, set)| !set.is_empty() && files.iter().any(|f| &f.path == *path))
            .map(|(path, set)| (path.clone(), set.clone()))
            .collect();
        let message = self.message.read(cx).value().to_string();
        let result =
            cx.background_spawn(async move { partial::stash(&top, &files, &skipped, &message) });
        cx.spawn(async move |this, cx| {
            let result = result.await;
            this.update(cx, |this, cx| {
                this.committing = false;
                match result {
                    Ok(summary) => {
                        this.excluded.clear();
                        this.skipped.clear();
                        this.refresh(cx);
                        cx.emit(CommitEvent::Applied(summary));
                    }
                    Err(error) => cx.emit(CommitEvent::Failed(error)),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Ouvre l'éditeur du rebase interactif sur ces commits (du plus ancien au plus récent).
    pub fn start_plan(&mut self, commits: Vec<git::Commit>, cx: &mut Context<Self>) {
        let Some(first) = commits.first().map(|c| c.hash.clone()) else {
            return;
        };
        self.plan = Some((
            first,
            commits.into_iter().map(|c| (c, Plan::Pick)).collect(),
        ));
        cx.notify();
    }

    fn move_plan(&mut self, ix: usize, down: bool, cx: &mut Context<Self>) {
        if let Some((_, rows)) = &mut self.plan {
            let other = if down { ix + 1 } else { ix.wrapping_sub(1) };
            if other < rows.len() {
                rows.swap(ix, other);
                cx.notify();
            }
        }
    }

    fn cycle_plan(&mut self, ix: usize, cx: &mut Context<Self>) {
        if let Some((_, rows)) = &mut self.plan
            && let Some((_, plan)) = rows.get_mut(ix)
        {
            *plan = match plan {
                Plan::Pick => Plan::Squash,
                Plan::Squash => Plan::Fixup,
                Plan::Fixup => Plan::Drop,
                Plan::Drop => Plan::Pick,
            };
            cx.notify();
        }
    }

    fn render_plan_row(
        &self,
        ix: usize,
        commit: &git::Commit,
        plan: Plan,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (label, color) = match plan {
            Plan::Pick => ("Garder", cx.theme().foreground),
            Plan::Squash => ("Fusionner", cx.theme().info),
            Plan::Fixup => ("Fondre", cx.theme().info),
            Plan::Drop => ("Supprimer", cx.theme().danger),
        };
        h_flex()
            .id(("plan", ix))
            .flex_shrink_0()
            .h(px(34.))
            .px_2()
            .gap_1()
            .child(
                Button::new(("plan-action", ix))
                    .label(label)
                    .xsmall()
                    .ghost()
                    .w(px(78.))
                    .text_color(color)
                    .on_click(cx.listener(move |this, _, _, cx| this.cycle_plan(ix, cx))),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(if plan == Plan::Drop {
                        cx.theme().muted_foreground
                    } else {
                        cx.theme().foreground
                    })
                    .child(format!("{} {}", commit.short(), commit.subject)),
            )
            .child(
                Button::new(("plan-up", ix))
                    .label("↑")
                    .xsmall()
                    .ghost()
                    .on_click(cx.listener(move |this, _, _, cx| this.move_plan(ix, false, cx))),
            )
            .child(
                Button::new(("plan-down", ix))
                    .label("↓")
                    .xsmall()
                    .ghost()
                    .on_click(cx.listener(move |this, _, _, cx| this.move_plan(ix, true, cx))),
            )
            .into_any_element()
    }

    /// Un bouton à deux temps : le premier clic demande, le second agit.
    fn confirm(&mut self, id: &'static str, cx: &mut Context<Self>) -> bool {
        if self.confirming != Some(id) {
            self.confirming = Some(id);
            cx.notify();
            return false;
        }
        self.confirming = None;
        true
    }

    /// Le commit choisi dans le journal.
    fn picked(&self) -> Option<git::Commit> {
        self.history.as_ref()?.get(self.selected).cloned()
    }

    /// Le message du dernier commit est repris pour être corrigé, puis retiré si on renonce.
    fn toggle_amend(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.amending = !self.amending;
        let (message, body) = match self.amending {
            true => git::last_message(&self.top).unwrap_or_default(),
            false => Default::default(),
        };
        self.body = body;
        self.message
            .update(cx, |input, cx| input.set_value(message, window, cx));
        cx.notify();
    }

    /// Les blocs du fichier choisi, à cocher pour ne valider qu'une partie.
    fn render_hunks(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let file = self.files.get(self.selected).filter(|f| {
            self.history.is_none() && f.change == Change::Modified && f.renamed_from.is_none()
        })?;
        if self.hunks.len() < 2 {
            return None;
        }
        let path = file.path.clone();
        let skipped = self.skipped.get(&path).cloned().unwrap_or_default();
        let rows = self.hunks.iter().enumerate().map(|(ix, hunk)| {
            let path = path.clone();
            Checkbox::new(("hunk", ix))
                .label(hunk.summary())
                .checked(!skipped.contains(&ix))
                .on_click(cx.listener(move |this, checked: &bool, _, cx| {
                    let set = this.skipped.entry(path.clone()).or_default();
                    if *checked {
                        set.remove(&ix);
                    } else {
                        set.insert(ix);
                    }
                    cx.notify();
                }))
        });
        Some(
            v_flex()
                .id("hunks")
                .flex_shrink_0()
                .max_h(px(130.))
                .overflow_y_scroll()
                .px_3()
                .py_1()
                .gap_0p5()
                .text_xs()
                .border_b_1()
                .border_color(cx.theme().border)
                .child(
                    div()
                        .text_color(cx.theme().muted_foreground)
                        .child("Blocs à valider (décochez ceux à garder pour plus tard)"),
                )
                .children(rows)
                .into_any_element(),
        )
    }

    fn render_file(&self, ix: usize, file: &File, cx: &mut Context<Self>) -> impl IntoElement {
        let path = file.path.clone();
        let (dir, name) = file.path.rsplit_once('/').unwrap_or(("", &file.path));
        let color = match file.change {
            Change::Modified => cx.theme().warning,
            Change::New => cx.theme().success,
            Change::Conflict => cx.theme().danger,
        };
        h_flex()
            .id(("change", ix))
            .px_2()
            .py_1()
            .gap_2()
            .when(ix == self.selected, |d| d.bg(cx.theme().accent))
            .child(
                Checkbox::new(("include", ix))
                    .checked(!self.excluded.contains(&file.path))
                    .on_click(cx.listener(move |this, checked: &bool, _, cx| {
                        cx.stop_propagation();
                        if *checked {
                            this.excluded.remove(&path);
                        } else {
                            this.excluded.insert(path.clone());
                        }
                        cx.notify();
                    })),
            )
            .child(div().text_color(color).child(name.to_owned()))
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(dir.to_owned()),
            )
            .when(ix == self.selected, |d| {
                let armed = self.discarding.as_ref() == Some(&file.path);
                let file = file.clone();
                d.child(div().flex_1()).child(
                    Button::new(("discard", ix))
                        .label(if armed {
                            "Confirmer l'abandon"
                        } else {
                            "Abandonner"
                        })
                        .tooltip("Abandonner les changements de ce fichier")
                        .xsmall()
                        .when(armed, |b| b.danger())
                        .when(!armed, |b| b.ghost())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.discard(file.clone(), cx);
                        })),
                )
            })
            .on_click(cx.listener(move |this, _, _, cx| this.select(ix, cx)))
    }
}

impl CommitView {
    /// Cherry-pick et annulation ajoutent un commit : le premier clic demande, le second agit.
    fn apply(&mut self, action: git::Action, cx: &mut Context<Self>) {
        if self.applying != Some(action) {
            self.applying = Some(action);
            return cx.notify();
        }
        self.applying = None;
        let Some(commit) = self.history.as_ref().and_then(|h| h.get(self.selected)) else {
            return;
        };
        match git::apply_commit(&self.top, &commit.hash, action) {
            Ok(true) => cx.emit(CommitEvent::Conflicts),
            Ok(false) => {
                let done = match action {
                    git::Action::CherryPick => "rejoué",
                    git::Action::Revert => "annulé",
                };
                cx.emit(CommitEvent::Applied(format!("{} {done}", commit.short())));
            }
            Err(error) => cx.emit(CommitEvent::Failed(error)),
        }
        self.show_history(true, cx);
    }

    /// Une branche lâchée sur un commit : sur la branche courante, on propose de fusionner ou rebaser ; sur une autre,
    /// on s'y place d'abord.
    fn drop_branch(&mut self, ix: usize, dragged: String, cx: &mut Context<Self>) {
        let on_current = self
            .history
            .as_deref()
            .and_then(|h| h.get(ix))
            .is_some_and(|c| c.refs.contains(&self.current));
        // Sinon, la première autre branche portée par ce commit : on se place dessus avant de proposer.
        let target = self
            .history
            .as_deref()
            .and_then(|h| h.get(ix))
            .and_then(|c| {
                c.refs
                    .iter()
                    .filter_map(|name| git::ref_branch(name))
                    .find(|name| *name != dragged)
            })
            .map(str::to_owned);
        if on_current {
            cx.emit(CommitEvent::DropBranch(dragged));
        } else if let Some(target) = target {
            cx.emit(CommitEvent::SwitchAndDrop(target, dragged));
        } else {
            cx.emit(CommitEvent::Failed(
                "Lâchez la branche sur un commit qui porte une autre branche".into(),
            ));
        }
    }

    fn render_commit(&self, ix: usize, commit: &git::Commit, cx: &mut Context<Self>) -> AnyElement {
        let row = self.graph.get(ix).cloned().unwrap_or_default();
        h_flex()
            .id(("commit", ix))
            .flex_shrink_0()
            .h(px(ROW))
            .pr_2()
            .gap_1()
            .when(ix == self.selected, |d| d.bg(cx.theme().accent))
            .child(lanes(row, self.graph_lanes, cx))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(
                        h_flex()
                            .gap_1()
                            .children(commit.refs.iter().take(2).enumerate().map(|(n, name)| {
                                let branch = git::ref_branch(name).map(str::to_owned);
                                let draggable =
                                    branch.as_deref().is_some_and(|b| b != self.current);
                                div()
                                    .id(("ref", ix * 4 + n))
                                    .flex_shrink_0()
                                    .when_some(branch.filter(|_| draggable), |d, b| {
                                        let label = b.clone();
                                        d.cursor_grab().on_drag(
                                            DraggedBranch(b),
                                            move |_, _, _, cx| {
                                                let label = label.clone();
                                                cx.new(|_| DragGhost(label))
                                            },
                                        )
                                    })
                                    .max_w(px(120.))
                                    .truncate()
                                    .px_1()
                                    .rounded_sm()
                                    .text_xs()
                                    .bg(cx.theme().primary.opacity(0.25))
                                    .child(name.clone())
                            }))
                            .child(div().min_w_0().truncate().child(commit.subject.clone())),
                    )
                    .when(!commit.author.is_empty(), |d| {
                        d.child(
                            div()
                                .truncate()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child(format!(
                                    "{} · {} · {}",
                                    commit.short(),
                                    commit.author,
                                    commit.when
                                )),
                        )
                    }),
            )
            .on_click(cx.listener(move |this, _, _, cx| this.select(ix, cx)))
            .on_drop(cx.listener(move |this, dragged: &DraggedBranch, _, cx| {
                this.drop_branch(ix, dragged.0.clone(), cx)
            }))
            .into_any_element()
    }
}

/// Une branche glissée depuis le journal.
#[derive(Clone)]
struct DraggedBranch(String);

/// Ce qui suit la souris pendant le glissement.
struct DragGhost(String);

impl Render for DragGhost {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .px_2()
            .py_0p5()
            .rounded_md()
            .text_xs()
            .bg(cx.theme().primary)
            .text_color(cx.theme().primary_foreground)
            .child(self.0.clone())
    }
}

const ROW: f32 = 44.;
const LANE: f32 = 12.;

/// Les traits et le point d'une ligne du graphe.
fn lanes(row: git::Row, widest: usize, cx: &App) -> impl IntoElement + use<> {
    let theme = cx.theme();
    let colors = [
        theme.primary,
        theme.success,
        theme.warning,
        theme.danger,
        theme.info,
    ];
    // Au-delà, les colonnes sortiraient de la liste : elles sont coupées.
    let width = px(LANE * widest.clamp(1, 8) as f32 + 8.);
    canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            let x = |lane: usize| bounds.left() + px(8. + LANE * lane as f32);
            let (top, middle, bottom) = (bounds.top(), bounds.center().y, bounds.bottom());
            let mut line = |lane: usize, from: Point<Pixels>, to: Point<Pixels>| {
                let mut path = PathBuilder::stroke(px(1.5));
                path.move_to(from);
                path.line_to(to);
                if let Ok(path) = path.build() {
                    window.paint_path(path, colors[lane % colors.len()]);
                }
            };
            for &lane in &row.through {
                line(lane, point(x(lane), top), point(x(lane), bottom));
            }
            for &lane in &row.above {
                line(lane, point(x(lane), top), point(x(row.lane), middle));
            }
            for &lane in &row.below {
                line(lane, point(x(row.lane), middle), point(x(lane), bottom));
            }
            let dot = Bounds::centered_at(point(x(row.lane), middle), size(px(8.), px(8.)));
            window.paint_quad(fill(dot, colors[row.lane % colors.len()]).corner_radii(px(4.)));
        },
    )
    .w(width)
    .h_full()
    .flex_shrink_0()
}

impl Render for CommitView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let history = self.history.is_some();
        let planning = self.plan.is_some();
        let rows: Vec<AnyElement> = match &self.history {
            _ if planning => self
                .plan
                .iter()
                .flat_map(|(_, rows)| rows.iter().enumerate())
                .map(|(ix, (commit, plan))| self.render_plan_row(ix, commit, *plan, cx))
                .collect(),
            Some(commits) => commits
                .iter()
                .enumerate()
                .map(|(ix, commit)| self.render_commit(ix, commit, cx))
                .collect(),
            None => self
                .files
                .iter()
                .enumerate()
                .map(|(ix, file)| self.render_file(ix, file, cx).into_any_element())
                .collect(),
        };
        let count = self.chosen().len();
        let list = v_flex()
            .w(px(360.))
            .h_full()
            .border_r_1()
            .border_color(cx.theme().border)
            .child(
                h_flex()
                    .px_2()
                    .justify_between()
                    .border_b_1()
                    .border_color(cx.theme().border)
                    .child(
                        h_flex()
                            .child(
                                crate::widgets::section_tab(
                                    "show-changes",
                                    format!("Changements ({})", self.files.len()),
                                    !history,
                                    cx,
                                )
                                .on_click(cx.listener(|this, _, _, cx| this.show_history(false, cx))),
                            )
                            .child(
                                crate::widgets::section_tab("show-history", "Historique", history, cx)
                                    .on_click(
                                        cx.listener(|this, _, _, cx| this.show_history(true, cx)),
                                    ),
                            ),
                    )
                    .child(
                        Button::new("close-commit")
                            .label("Fermer")
                            .xsmall()
                            .ghost()
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(CommitEvent::Close))),
                    ),
            )
            .children(self.scope.as_ref().map(|scope| {
                div()
                    .px_2()
                    .pb_1()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(format!(
                        "{} — {} commit(s)",
                        scope.title,
                        scope.patches.len()
                    ))
            }))
            .when(history && self.scope.is_none(), |d| {
                d.child(div().px_2().pb_1().child(Input::new(&self.filter).small()))
            })
            .child(
                v_flex()
                    .id("changes")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&self.list_scroll)
                    .children(rows),
            )
            .when(history && !planning, |d| {
                let real = self.scope.as_ref().is_none_or(|s| s.real);
                // Chaque action se rapporte au commit choisi ; les destructives se confirment.
                let act = |id: &'static str,
                           label: &'static str,
                           sure: bool,
                           run: fn(&mut CommitView, git::Commit, &mut Context<CommitView>)| {
                    let asked = self.confirming == Some(id);
                    Button::new(id)
                        .label(if asked { "Confirmer" } else { label })
                        .xsmall()
                        .when(!asked, |b| b.ghost())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if sure && !this.confirm(id, cx) {
                                return;
                            }
                            if let Some(commit) = this.picked() {
                                run(this, commit, cx);
                            }
                        }))
                };
                let button = |id: &'static str, label: &'static str, action: git::Action| {
                    let asked = self.applying == Some(action);
                    Button::new(id)
                        .label(if asked { "Confirmer" } else { label })
                        .xsmall()
                        .when(!asked, |b| b.ghost())
                        .on_click(cx.listener(move |this, _, _, cx| this.apply(action, cx)))
                };
                d.when(real, |d| {
                    d.child(
                        v_flex()
                            .p_2()
                            .gap_1()
                            .border_t_1()
                            .border_color(cx.theme().border)
                            .child(
                                h_flex()
                                    .gap_1()
                                    .flex_wrap()
                                    .child(button(
                                        "cherry-pick",
                                        "Cherry-pick",
                                        git::Action::CherryPick,
                                    ))
                                    .child(button(
                                        "revert",
                                        "Annuler ce commit",
                                        git::Action::Revert,
                                    ))
                                    .child(act(
                                        "branch-here",
                                        "Branche ici…",
                                        false,
                                        |_, c, cx| cx.emit(CommitEvent::BranchFrom(c.hash)),
                                    ))
                                    .child(act("tag-here", "Étiquette…", false, |_, c, cx| {
                                        cx.emit(CommitEvent::TagAt(c.hash))
                                    })),
                            )
                            .child(
                                h_flex()
                                    .gap_1()
                                    .flex_wrap()
                                    .child(act("reword", "Reformuler…", false, |_, c, cx| {
                                        cx.emit(CommitEvent::Reword(c.hash))
                                    }))
                                    .child(act(
                                        "interactive",
                                        "Rebase interactif…",
                                        false,
                                        |_, c, cx| cx.emit(CommitEvent::Interactive(c.hash)),
                                    ))
                                    .child(act(
                                        "fixup",
                                        "Fondre dans le précédent",
                                        true,
                                        |_, c, cx| {
                                            cx.emit(CommitEvent::Rewrite(c.hash, Rewrite::Fixup))
                                        },
                                    ))
                                    .child(act("drop", "Supprimer", true, |_, c, cx| {
                                        cx.emit(CommitEvent::Rewrite(c.hash, Rewrite::Drop))
                                    })),
                            )
                            .child(
                                h_flex()
                                    .gap_1()
                                    .flex_wrap()
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(cx.theme().muted_foreground)
                                            .child("Revenir ici :"),
                                    )
                                    .child(act("reset-soft", "Garder tout", false, |_, c, cx| {
                                        cx.emit(CommitEvent::ResetTo(c.hash, Reset::Soft))
                                    }))
                                    .child(act(
                                        "reset-mixed",
                                        "Garder les fichiers",
                                        false,
                                        |_, c, cx| {
                                            cx.emit(CommitEvent::ResetTo(c.hash, Reset::Mixed))
                                        },
                                    ))
                                    .child(act("reset-hard", "Tout effacer", true, |_, c, cx| {
                                        cx.emit(CommitEvent::ResetTo(c.hash, Reset::Hard))
                                    })),
                            ),
                    )
                })
            })
            .when(planning, |d| {
                d.child(
                    v_flex()
                        .p_2()
                        .gap_1()
                        .border_t_1()
                        .border_color(cx.theme().border)
                        .child(
                            div()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child("Cliquez sur l'action pour la changer, ↑ ↓ pour réordonner. Du plus ancien (haut) au plus récent."),
                        )
                        .child(
                            h_flex()
                                .gap_2()
                                .child(
                                    Button::new("plan-apply")
                                        .primary()
                                        .label("Appliquer")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            if let Some((first, rows)) = this.plan.take() {
                                                let steps = rows
                                                    .into_iter()
                                                    .map(|(c, p)| (c.hash, p))
                                                    .collect();
                                                cx.emit(CommitEvent::ApplyPlan(first, steps));
                                            }
                                        })),
                                )
                                .child(
                                    Button::new("plan-cancel")
                                        .label("Annuler")
                                        .ghost()
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.plan = None;
                                            cx.notify();
                                        })),
                                ),
                        ),
                )
            })
            .when(!history, |d| {
                d.child(
                    v_flex()
                        .p_2()
                        .gap_2()
                        .child(
                            Checkbox::new("amend")
                                .label("Modifier le dernier commit")
                                .checked(self.amending)
                                .on_click(
                                    cx.listener(|this, _, window, cx| {
                                        this.toggle_amend(window, cx)
                                    }),
                                ),
                        )
                        .child(Input::new(&self.message))
                        .when(self.amending && !self.body.is_empty(), |el| {
                            el.child(
                                div()
                                    .text_xs()
                                    .text_color(cx.theme().muted_foreground)
                                    .child("Le détail du message est conservé."),
                            )
                        })
                        .child(
                            Button::new("commit")
                                .primary()
                                .label(if self.amending {
                                    format!("Corriger le dernier commit (+{count})")
                                } else if self.merging {
                                    "Valider la fusion".to_owned()
                                } else {
                                    format!("Commit de {count} fichier(s)")
                                })
                                .disabled(
                                    (count == 0 && !self.merging && !self.amending)
                                        || self.committing,
                                )
                                .on_click(
                                    cx.listener(|this, _, window, cx| this.commit(window, cx)),
                                ),
                        )
                        .child(
                            Button::new("stash-selection")
                                .label("Mettre de côté")
                                .ghost()
                                .icon(crate::appearance::icon("archive"))
                                .tooltip(
                                    "Met de côté les fichiers et blocs cochés, le message sert de nom",
                                )
                                .disabled(count == 0 || self.merging || self.committing)
                                .on_click(cx.listener(|this, _, _, cx| this.stash_selection(cx))),
                        )
                        .child(
                            Button::new("commit-push")
                                .label("Commit et envoyer")
                                .ghost()
                                .disabled(
                                    (count == 0 && !self.merging && !self.amending)
                                        || self.committing,
                                )
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.commit_then(true, window, cx)
                                })),
                        ),
                )
            });
        h_flex().size_full().child(list).child(
            v_flex()
                .flex_1()
                .min_w_0()
                .h_full()
                .items_stretch()
                .children(self.render_hunks(cx))
                .child(Diff::new(&self.diff).w_full().flex_1().min_h_0()),
        )
    }
}

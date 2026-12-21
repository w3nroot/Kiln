//! La fenêtre « Remplacer » : chercher dans tout le projet, voir les lignes, puis remplacer.

use std::{collections::BTreeSet, path::PathBuf};

use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Selectable as _, Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::{Input, InputEvent, InputState},
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use rsdev_core::{
    replace::{self, Options},
    search::Match,
};

const LIMIT: usize = 500;

pub enum ReplaceEvent {
    /// Aller à une occurrence (ligne et colonne à partir de 0).
    Open(PathBuf, (u32, u32)),
    /// Demande à remplacer : la fenêtre vérifie d'abord les fichiers ouverts.
    Apply(Vec<PathBuf>),
}

pub struct Replace {
    root: PathBuf,
    query: Entity<InputState>,
    with: Entity<InputState>,
    options: Options,
    matches: Vec<Match>,
    /// Les fichiers décochés.
    skipped: BTreeSet<PathBuf>,
    message: SharedString,
    search: Task<()>,
    _subscription: Subscription,
}

impl EventEmitter<ReplaceEvent> for Replace {}

impl Replace {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let query = cx.new(|cx| InputState::new(window, cx).placeholder("Chercher…"));
        let with = cx.new(|cx| InputState::new(window, cx).placeholder("Remplacer par…"));
        let subscription = cx.subscribe(&query, |this, _, event, cx| {
            if matches!(event, InputEvent::Change) {
                this.refresh(cx);
            }
        });
        Self {
            root: PathBuf::new(),
            query,
            with,
            options: Options::default(),
            matches: Vec::new(),
            skipped: BTreeSet::new(),
            message: SharedString::default(),
            search: Task::ready(()),
            _subscription: subscription,
        }
    }

    pub fn set_project(&mut self, root: PathBuf) {
        self.root = root;
        self.matches.clear();
        self.skipped.clear();
    }

    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        self.query.update(cx, |input, cx| input.focus(window, cx));
    }

    /// Relance la recherche : la saisie, une option ou le disque a changé.
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        let query = self.query.read(cx).value().to_string();
        self.matches.clear();
        self.message = SharedString::default();
        self.search = Task::ready(());
        cx.notify();
        if query.is_empty() {
            return;
        }
        let pattern = match replace::pattern(&query, self.options) {
            Ok(pattern) => pattern,
            Err(error) => {
                self.message = error.into();
                return;
            }
        };
        let root = self.root.clone();
        let found = cx.background_spawn(async move { replace::find(&root, &pattern, LIMIT) });
        self.search = cx.spawn(async move |this, cx| {
            let found = found.await;
            this.update(cx, |this, cx| {
                if found.is_empty() {
                    this.message = "Aucune occurrence".into();
                }
                this.matches = found;
                cx.notify();
            })
            .ok();
        });
    }

    fn files(&self) -> Vec<PathBuf> {
        let mut files: Vec<PathBuf> = self
            .matches
            .iter()
            .map(|m| m.path.clone())
            .filter(|path| !self.skipped.contains(path))
            .collect();
        files.dedup();
        files
    }

    /// Fait le remplacement dans `files`, une fois la fenêtre d'accord.
    pub fn apply(&mut self, files: &[PathBuf], cx: &mut Context<Self>) -> Result<usize, String> {
        let query = self.query.read(cx).value().to_string();
        let with = self.with.read(cx).value().to_string();
        let pattern = replace::pattern(&query, self.options)?;
        replace::apply(files, &pattern, &with, self.options)
    }

    fn option(
        &self,
        id: &'static str,
        label: &'static str,
        tip: &'static str,
        on: bool,
        toggle: fn(&mut Options),
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        Button::new(id)
            .label(label)
            .tooltip(tip)
            .ghost()
            .xsmall()
            .selected(on)
            .on_click(cx.listener(move |this, _, _, cx| {
                toggle(&mut this.options);
                this.refresh(cx);
            }))
    }
}

impl Render for Replace {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let files = self.files();
        let count = self.matches.len();
        let options = self.options;
        let bar = h_flex()
            .flex_shrink_0()
            .p_2()
            .gap_2()
            .child(div().flex_1().child(Input::new(&self.query).small()))
            .child(self.option(
                "case",
                "Aa",
                "Respecter la casse",
                options.case,
                |o| o.case = !o.case,
                cx,
            ))
            .child(self.option(
                "word",
                "Mot",
                "Mot entier",
                options.word,
                |o| o.word = !o.word,
                cx,
            ))
            .child(self.option(
                "regex",
                ".*",
                "Expression régulière",
                options.regex,
                |o| o.regex = !o.regex,
                cx,
            ))
            .child(div().flex_1().child(Input::new(&self.with).small()))
            .child(
                Button::new("replace-all")
                    .label(format!("Remplacer dans {} fichier(s)", files.len()))
                    .primary()
                    .small()
                    .disabled(files.is_empty())
                    .on_click(cx.listener(|this, _, _, cx| {
                        cx.emit(ReplaceEvent::Apply(this.files()));
                    })),
            );
        let mut list = v_flex()
            .id("matches")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll();
        let mut previous: Option<&PathBuf> = None;
        for (ix, found) in self.matches.iter().enumerate() {
            let skipped = self.skipped.contains(&found.path);
            if previous != Some(&found.path) {
                previous = Some(&found.path);
                let shown = found.path.strip_prefix(&self.root).unwrap_or(&found.path);
                let path = found.path.clone();
                list = list.child(
                    h_flex()
                        .id(("file", ix))
                        .px_2()
                        .py_1()
                        .gap_2()
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .hover(|d| d.bg(cx.theme().accent))
                        .child(if skipped { "☐" } else { "☑" })
                        .child(shown.display().to_string())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if !this.skipped.remove(&path) {
                                this.skipped.insert(path.clone());
                            }
                            cx.notify();
                        })),
                );
            }
            let (path, at) = (found.path.clone(), (found.line, found.column));
            list = list.child(
                h_flex()
                    .id(("match", ix))
                    .pl_8()
                    .pr_2()
                    .gap_3()
                    .text_sm()
                    .when(skipped, |d| d.text_color(cx.theme().muted_foreground))
                    .hover(|d| d.bg(cx.theme().accent))
                    .child(
                        div()
                            .w(px(40.))
                            .flex_shrink_0()
                            .text_color(cx.theme().muted_foreground)
                            .child(format!("{}", found.line + 1)),
                    )
                    .child(div().min_w_0().truncate().child(found.text.clone()))
                    .on_click(cx.listener(move |_, _, _, cx| {
                        cx.emit(ReplaceEvent::Open(path.clone(), at));
                    })),
            );
        }
        let summary = if !self.message.is_empty() {
            self.message.clone()
        } else if count >= LIMIT {
            format!("Plus de {LIMIT} lignes : précisez la recherche").into()
        } else if count > 0 {
            format!("{count} ligne(s)").into()
        } else {
            SharedString::default()
        };
        v_flex().size_full().child(bar).child(list).child(
            div()
                .flex_shrink_0()
                .px_2()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(summary),
        )
    }
}

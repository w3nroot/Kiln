//! Le panneau Qualité : les outils de formatage et d'analyse du projet, ce qu'on pourrait y ajouter, et les problèmes
//! que le linter trouve dans tout le projet.
//!
//! Tout se fait sur le disque, hors du fil de l'interface : la détection et les versions à l'ouverture du panneau,
//! l'analyse sur un clic. Rien n'est écrit ni installé sans un clic sur « Ajouter ».

use std::path::PathBuf;

use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Selectable as _, Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use rsdev_core::{
    quality::{self, FileIssue, Tool},
    setup::{self, Dismissed, Kind, Proposal},
    task::Task as Command,
};

use crate::appearance::icon;

/// Au-delà, la liste des problèmes est tronquée à l'écran (le compte reste exact).
const MAX_ROWS: usize = 500;

pub enum QualityEvent {
    /// Aller à un emplacement (ligne et colonne à partir de 0).
    Open(PathBuf, (u32, u32)),
    /// Lancer une commande dans le panneau Exécution.
    Run(Command),
    Notice(String),
}

/// Un outil détecté dans le projet.
#[derive(Clone)]
struct Detected {
    tool: Tool,
    config: String,
    installed: bool,
    version: Option<String>,
}

pub struct Quality {
    dir: PathBuf,
    tools: Vec<Detected>,
    proposals: Vec<Proposal>,
    loaded: bool,
    loading: Option<Task<()>>,
    /// Les problèmes de tout le projet, après « Analyser le projet ».
    issues: Option<Vec<FileIssue>>,
    analysing: Option<Task<()>>,
    errors_only: bool,
    error: Option<SharedString>,
    /// La proposition a déjà été signalée dans la barre d'état pour ce projet.
    announced: bool,
}

impl EventEmitter<QualityEvent> for Quality {}

impl Default for Quality {
    fn default() -> Self {
        Self {
            dir: PathBuf::new(),
            tools: Vec::new(),
            proposals: Vec::new(),
            loaded: false,
            loading: None,
            issues: None,
            analysing: None,
            errors_only: false,
            error: None,
            announced: false,
        }
    }
}

impl Quality {
    pub fn set_project(&mut self, dir: PathBuf) {
        *self = Self {
            dir,
            ..Self::default()
        };
    }

    /// À l'ouverture du panneau : détection des outils et propositions, rafraîchies à chaque fois (c'est rapide).
    pub fn open(&mut self, cx: &mut Context<Self>) {
        if !self.dir.as_os_str().is_empty() && self.loading.is_none() {
            self.load(cx);
        }
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        let dir = self.dir.clone();
        let work = cx.background_spawn(async move {
            let tools: Vec<Detected> = quality::detect(&dir)
                .into_iter()
                .map(|d| Detected {
                    version: d
                        .installed
                        .then(|| quality::version(d.tool, &dir))
                        .flatten(),
                    tool: d.tool,
                    config: d.config,
                    installed: d.installed,
                })
                .collect();
            (tools, setup::proposals(&dir))
        });
        self.loading = Some(cx.spawn(async move |this, cx| {
            let (tools, proposals) = work.await;
            this.update(cx, |this, cx| {
                this.tools = tools;
                this.proposals = proposals;
                this.loaded = true;
                this.loading = None;
                if !this.announced && !this.proposals.is_empty() {
                    this.announced = true;
                    cx.emit(QualityEvent::Notice(format!(
                        "{} outil(s) de qualité ou de sécurité proposé(s) pour ce projet — panneau Qualité",
                        this.proposals.len()
                    )));
                }
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    /// Analyse tout le projet avec chaque linter configuré et installé : un seul processus par outil.
    fn analyse(&mut self, cx: &mut Context<Self>) {
        let dir = self.dir.clone();
        let linters: Vec<Tool> = self
            .tools
            .iter()
            .filter(|d| d.installed && matches!(d.tool, Tool::Eslint | Tool::Ruff))
            .map(|d| d.tool)
            .collect();
        if linters.is_empty() {
            self.error = Some("Aucun linter installé pour ce projet (ESLint, Ruff).".into());
            return cx.notify();
        }
        self.error = None;
        let work = cx.background_spawn(async move {
            let mut issues = Vec::new();
            let mut errors = Vec::new();
            for tool in linters {
                match quality::lint_project(tool, &dir) {
                    Ok(found) => issues.extend(found),
                    Err(error) => errors.push(format!("{} : {error}", tool.name())),
                }
            }
            issues.sort_by(|a, b| {
                (!a.issue.error, &a.path, a.issue.line).cmp(&(
                    !b.issue.error,
                    &b.path,
                    b.issue.line,
                ))
            });
            (issues, errors)
        });
        self.analysing = Some(cx.spawn(async move |this, cx| {
            let (issues, errors) = work.await;
            this.update(cx, |this, cx| {
                this.analysing = None;
                this.issues = Some(issues);
                this.error = (!errors.is_empty()).then(|| errors.join(" · ").into());
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    /// Une commande de tout le projet (« formater le projet »…), lancée dans le panneau Exécution.
    fn project_command(&mut self, what: &str, cx: &mut Context<Self>) {
        let found = quality::project_tasks(&self.dir)
            .into_iter()
            .find(|t| t.label.contains(what));
        match found {
            Some(task) => cx.emit(QualityEvent::Run(task)),
            None => cx.emit(QualityEvent::Notice(format!(
                "Aucun outil installé ne sait « {what} »"
            ))),
        }
    }

    fn add(&mut self, id: &'static str, cx: &mut Context<Self>) {
        let Some(proposal) = self.proposals.iter().find(|p| p.id == id).cloned() else {
            return;
        };
        let message = match setup::apply(&self.dir, &proposal) {
            Ok(files) => {
                let names: Vec<String> = files.iter().map(|f| f.display().to_string()).collect();
                if names.is_empty() {
                    format!(
                        "{} : rien à écrire, les fichiers existent déjà",
                        proposal.title
                    )
                } else {
                    format!("Créé : {}", names.join(", "))
                }
            }
            Err(error) => return cx.emit(QualityEvent::Notice(format!("Échec : {error}"))),
        };
        cx.emit(QualityEvent::Notice(message));
        match (&proposal.install, &proposal.hint) {
            (Some(task), _) => cx.emit(QualityEvent::Run(task.clone())),
            (None, Some(hint)) => cx.emit(QualityEvent::Notice(hint.clone())),
            _ => {}
        }
        self.load(cx);
    }

    fn add_all(&mut self, kind: Kind, cx: &mut Context<Self>) {
        let ids: Vec<&'static str> = self
            .proposals
            .iter()
            .filter(|p| p.kind == kind && !p.is_alternative())
            .map(|p| p.id)
            .collect();
        for id in ids {
            self.add(id, cx);
        }
    }

    fn dismiss(&mut self, id: &'static str, cx: &mut Context<Self>) {
        if let Err(error) = Dismissed::add(&self.dir, id) {
            return cx.emit(QualityEvent::Notice(format!(
                "Impossible de l'écarter : {error}"
            )));
        }
        self.proposals.retain(|p| p.id != id);
        cx.notify();
    }

    fn restore_dismissed(&mut self, cx: &mut Context<Self>) {
        if let Err(error) = Dismissed::clear(&self.dir) {
            return cx.emit(QualityEvent::Notice(format!(
                "Impossible de les rétablir : {error}"
            )));
        }
        self.load(cx);
    }

    fn section(title: impl Into<SharedString>, cx: &App) -> Div {
        div()
            .pt_3()
            .pb_1()
            .px_3()
            .text_xs()
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(cx.theme().muted_foreground)
            .child(title.into())
    }
}

impl Render for Quality {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let busy = self.loading.is_some() || self.analysing.is_some();
        let toolbar = h_flex()
            .flex_shrink_0()
            .px_2()
            .py_1()
            .gap_1()
            .border_b_1()
            .border_color(cx.theme().border)
            .child(
                Button::new("q-refresh")
                    .icon(icon("refresh-cw"))
                    .label("Actualiser")
                    .xsmall()
                    .ghost()
                    .tooltip("Relit la configuration du projet : outils, versions, propositions")
                    .disabled(self.loading.is_some())
                    .on_click(cx.listener(|this, _, _, cx| this.load(cx))),
            )
            .child(
                Button::new("q-analyse")
                    .icon(icon("list-checks"))
                    .label("Analyser le projet")
                    .xsmall()
                    .ghost()
                    .tooltip(
                        "Lance ESLint ou Ruff sur tous les fichiers (un seul processus par outil)",
                    )
                    .disabled(self.analysing.is_some())
                    .on_click(cx.listener(|this, _, _, cx| this.analyse(cx))),
            )
            .child(
                Button::new("q-format")
                    .icon(icon("paintbrush"))
                    .label("Formater le projet")
                    .xsmall()
                    .ghost()
                    .on_click(
                        cx.listener(|this, _, _, cx| {
                            this.project_command("formater le projet", cx)
                        }),
                    ),
            )
            .child(
                Button::new("q-fix")
                    .icon(icon("wand-sparkles"))
                    .label("Corriger le projet")
                    .xsmall()
                    .ghost()
                    .tooltip(
                        "Applique les corrections automatiques (eslint --fix, ruff check --fix)",
                    )
                    .on_click(
                        cx.listener(|this, _, _, cx| {
                            this.project_command("corriger le projet", cx)
                        }),
                    ),
            )
            .child(div().flex_1())
            .child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(if busy {
                        "Analyse…".to_owned()
                    } else {
                        format!(
                            "{} outil(s) · {} proposition(s)",
                            self.tools.len(),
                            self.proposals.len()
                        )
                    }),
            );

        let tools = if self.tools.is_empty() {
            vec![
                div()
                    .px_3()
                    .text_color(cx.theme().muted_foreground)
                    .child(if self.loaded {
                        "Aucun outil de qualité configuré dans ce projet."
                    } else {
                        "Lecture du projet…"
                    })
                    .into_any_element(),
            ]
        } else {
            self.tools
                .iter()
                .map(|d| {
                    h_flex()
                        .px_3()
                        .py_0p5()
                        .gap_2()
                        .child(div().size(px(8.)).flex_shrink_0().rounded_full().bg(
                            if d.installed {
                                cx.theme().green
                            } else {
                                cx.theme().warning
                            },
                        ))
                        .child(
                            div()
                                .w(px(80.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(d.tool.name()),
                        )
                        .child(
                            div()
                                .w(px(90.))
                                .text_color(cx.theme().muted_foreground)
                                .child(d.version.clone().unwrap_or_else(|| "—".to_owned())),
                        )
                        .child(div().flex_1().min_w_0().truncate().child(d.config.clone()))
                        .when(!d.installed, |row| {
                            row.child(
                                div()
                                    .text_xs()
                                    .text_color(cx.theme().warning)
                                    .child(format!("non installé : {}", d.tool.install_hint())),
                            )
                        })
                        .into_any_element()
                })
                .collect()
        };

        let proposals = self
            .proposals
            .iter()
            .enumerate()
            .map(|(ix, p)| {
                let id = p.id;
                let files: Vec<String> = p
                    .files
                    .iter()
                    .map(|f| f.path.display().to_string())
                    .collect();
                v_flex()
                    .mx_3()
                    .my_1()
                    .p_2()
                    .gap_1()
                    .rounded_md()
                    .border_1()
                    .border_color(cx.theme().border)
                    .child(
                        h_flex()
                            .gap_2()
                            .child(
                                div()
                                    .px_1()
                                    .rounded_sm()
                                    .text_xs()
                                    .bg(cx.theme().accent)
                                    .child(p.kind.label()),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(p.title.clone()),
                            )
                            .child(
                                Button::new(("q-add", ix))
                                    .icon(icon("plus"))
                                    .label("Ajouter")
                                    .xsmall()
                                    .on_click(cx.listener(move |this, _, _, cx| this.add(id, cx))),
                            )
                            .child(
                                Button::new(("q-later", ix))
                                    .label("Plus tard")
                                    .xsmall()
                                    .ghost()
                                    .on_click(
                                        cx.listener(move |this, _, _, cx| this.dismiss(id, cx)),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .text_color(cx.theme().muted_foreground)
                            .child(p.detail.clone()),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(format!(
                                "Crée {}{}",
                                files.join(", "),
                                p.install
                                    .as_ref()
                                    .map(|t| format!(" · lance `{}`", t.label))
                                    .or_else(|| p.hint.clone().map(|h| format!(" · {h}")))
                                    .unwrap_or_default()
                            )),
                    )
                    .into_any_element()
            })
            .collect::<Vec<_>>();

        let bulk = |kind: Kind, label: &'static str, ix: usize, cx: &mut Context<Self>| {
            let n = self
                .proposals
                .iter()
                .filter(|p| p.kind == kind && !p.is_alternative())
                .count();
            (n > 1).then(|| {
                Button::new(("q-all", ix))
                    .label(format!("{label} ({n})"))
                    .xsmall()
                    .ghost()
                    .on_click(cx.listener(move |this, _, _, cx| this.add_all(kind, cx)))
            })
        };
        let all_quality = bulk(Kind::Quality, "Tout ajouter : qualité", 0, cx);
        let all_security = bulk(Kind::Security, "Tout ajouter : sécurité", 1, cx);

        let (errors, warnings) = self.issues.as_ref().map_or((0, 0), |all| {
            let errors = all.iter().filter(|f| f.issue.error).count();
            (errors, all.len() - errors)
        });
        let rows: Vec<AnyElement> = self
            .issues
            .iter()
            .flatten()
            .filter(|f| !self.errors_only || f.issue.error)
            .take(MAX_ROWS)
            .enumerate()
            .map(|(ix, f)| {
                let shown = f
                    .path
                    .strip_prefix(&self.dir)
                    .unwrap_or(&f.path)
                    .display()
                    .to_string();
                let path = f.path.clone();
                let at = (
                    f.issue.line.saturating_sub(1),
                    f.issue.column.saturating_sub(1),
                );
                h_flex()
                    .id(("q-issue", ix))
                    .h(px(24.))
                    .flex_shrink_0()
                    .px_3()
                    .gap_2()
                    .hover(|d| d.bg(cx.theme().accent))
                    .child(
                        div()
                            .text_color(if f.issue.error {
                                cx.theme().danger
                            } else {
                                cx.theme().warning
                            })
                            .child("●"),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .child(f.issue.message.clone()),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(format!(
                                "{}{}:{}",
                                f.issue
                                    .rule
                                    .as_ref()
                                    .map(|r| format!("{r}  "))
                                    .unwrap_or_default(),
                                shown,
                                f.issue.line
                            )),
                    )
                    .on_click(cx.listener(move |_, _, _, cx| {
                        cx.emit(QualityEvent::Open(path.clone(), at));
                    }))
                    .into_any_element()
            })
            .collect();
        let total = self.issues.as_ref().map_or(0, Vec::len);

        v_flex()
            .size_full()
            .child(toolbar)
            .child(
                v_flex()
                    .id("q-body")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .pb_3()
                    .child(Self::section("OUTILS DÉTECTÉS", cx))
                    .children(tools)
                    .when(!self.proposals.is_empty(), |d| {
                        d.child(
                            h_flex()
                                .items_center()
                                .child(Self::section("À AJOUTER À CE PROJET", cx))
                                .child(div().flex_1())
                                .children(all_quality)
                                .children(all_security),
                        )
                        .children(proposals)
                    })
                    .child(
                        h_flex()
                            .items_center()
                            .child(Self::section(
                                match &self.issues {
                                    Some(_) => format!(
                                        "PROBLÈMES DU PROJET — {errors} erreur(s), {warnings} avertissement(s)"
                                    ),
                                    None => "PROBLÈMES DU PROJET".to_owned(),
                                },
                                cx,
                            ))
                            .child(div().flex_1())
                            .when(self.issues.is_some(), |d| {
                                d.child(
                                    Button::new("q-errors-only")
                                        .label("Erreurs seulement")
                                        .xsmall()
                                        .ghost()
                                        .selected(self.errors_only)
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.errors_only = !this.errors_only;
                                            cx.notify();
                                        })),
                                )
                            }),
                    )
                    .when_some(self.error.clone(), |d, error| {
                        d.child(div().px_3().text_color(cx.theme().danger).child(error))
                    })
                    .when(self.issues.is_none() && self.error.is_none(), |d| {
                        d.child(
                            div()
                                .px_3()
                                .text_color(cx.theme().muted_foreground)
                                .child("« Analyser le projet » lance le linter sur tous les fichiers."),
                        )
                    })
                    .when(self.issues.as_ref().is_some_and(Vec::is_empty), |d| {
                        d.child(crate::widgets::empty_state(
                            "circle-check",
                            "Aucun problème",
                            "Le linter n'a rien à signaler sur le projet.",
                            cx,
                        ))
                    })
                    .children(rows)
                    .when(total > MAX_ROWS && !self.errors_only, |d| {
                        d.child(
                            div()
                                .px_3()
                                .py_1()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child(format!("… {} autres problèmes", total - MAX_ROWS)),
                        )
                    })
                    .child(
                        h_flex().px_3().pt_3().child(
                            Button::new("q-restore")
                                .label("Rétablir les propositions écartées")
                                .xsmall()
                                .ghost()
                                .on_click(cx.listener(|this, _, _, cx| this.restore_dismissed(cx))),
                        ),
                    ),
            )
    }
}

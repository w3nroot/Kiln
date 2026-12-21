//! Le panneau « GitHub » : les pull requests et les issues ouvertes du dépôt, avec l'état de leur CI.

use std::path::PathBuf;

use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::{Input, InputState},
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use rsdev_core::github::{self, Issue, Merge, Pull, Review};

use crate::{
    appearance::icon,
    widgets::{empty_state, section_tab},
};

pub enum GithubEvent {
    /// La branche ou l'historique a changé (bascule, fusion) : le projet doit se relire.
    Changed(String),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Pulls,
    Issues,
}

pub struct Github {
    root: Option<PathBuf>,
    tab: Tab,
    pulls: Vec<Pull>,
    issues: Vec<Issue>,
    error: Option<SharedString>,
    /// Le message du dernier geste (« Pull request créée : … »).
    notice: Option<SharedString>,
    busy: bool,
    loaded: bool,
    draft: bool,
    /// La fusion demandée une première fois : la répéter la confirme.
    confirming: Option<u32>,
    title: Entity<InputState>,
    loading: Option<Task<()>>,
}

impl EventEmitter<GithubEvent> for Github {}

impl Github {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self {
            root: None,
            tab: Tab::Pulls,
            pulls: Vec::new(),
            issues: Vec::new(),
            error: None,
            notice: None,
            busy: false,
            loaded: false,
            draft: false,
            confirming: None,
            title: cx.new(|cx| {
                InputState::new(window, cx).placeholder("Titre (vide : celui des commits)")
            }),
            loading: None,
        }
    }

    pub fn refresh(&mut self, root: Option<PathBuf>, cx: &mut Context<Self>) {
        self.root = root.clone();
        self.confirming = None;
        let Some(root) = root else {
            self.error = Some("Ouvrez un projet pour voir ses pull requests".into());
            self.loaded = true;
            return cx.notify();
        };
        let listed = cx.background_spawn(async move {
            // Les issues sont facultatives : un dépôt peut les désactiver sans cacher ses pull requests.
            (github::pulls(&root), github::issues(&root))
        });
        self.loading = Some(cx.spawn(async move |this, cx| {
            let (pulls, issues) = listed.await;
            this.update(cx, |this, cx| {
                this.loading = None;
                this.loaded = true;
                match pulls {
                    Ok(pulls) => {
                        this.pulls = pulls;
                        this.error = None;
                    }
                    Err(error) => {
                        this.pulls.clear();
                        this.error = Some(error.into());
                    }
                }
                this.issues = issues.unwrap_or_default();
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    /// Lance un geste de `gh` hors du fil de l'interface, puis recharge les listes.
    fn act(
        &mut self,
        work: impl FnOnce(PathBuf) -> Result<String, String> + Send + 'static,
        changes_repository: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(root) = self.root.clone() else {
            return;
        };
        self.busy = true;
        self.notice = None;
        self.confirming = None;
        let again = root.clone();
        let done = cx.background_spawn(async move { work(root) });
        cx.spawn(async move |this, cx| {
            let done = done.await;
            this.update(cx, |this, cx| {
                this.busy = false;
                match done {
                    Ok(message) => {
                        this.notice = Some(message.clone().into());
                        if changes_repository {
                            cx.emit(GithubEvent::Changed(message));
                        }
                        this.refresh(Some(again), cx);
                    }
                    Err(error) => this.notice = Some(error.into()),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    fn create(&mut self, cx: &mut Context<Self>) {
        let title = self.title.read(cx).value().to_string();
        let draft = self.draft;
        self.act(
            move |root| {
                github::create_pull(&root, &title, draft)
                    .map(|url| format!("Pull request créée : {url}"))
            },
            false,
            cx,
        );
    }

    fn checks_pill(pull: &Pull, cx: &App) -> Div {
        let checks = pull.checks;
        let (glyph, color, label) = if checks.total() == 0 {
            ("circle-dashed", cx.theme().muted_foreground, "–".to_owned())
        } else if checks.failed > 0 {
            ("circle-x", cx.theme().danger, checks.failed.to_string())
        } else if checks.pending > 0 {
            ("clock", cx.theme().warning, checks.pending.to_string())
        } else {
            (
                "circle-check",
                cx.theme().success,
                checks.passed.to_string(),
            )
        };
        h_flex()
            .gap_1()
            .items_center()
            .text_xs()
            .text_color(color)
            .child(icon(glyph).xsmall())
            .child(label)
    }

    fn pull_row(&self, ix: usize, pull: &Pull, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let number = pull.number;
        let url = pull.url.clone();
        let confirming = self.confirming == Some(number);
        let (review, review_color) = match pull.review {
            Review::Approved => ("Approuvée", cx.theme().success),
            Review::ChangesRequested => ("Modifications demandées", cx.theme().danger),
            Review::Required => ("Relecture requise", cx.theme().muted_foreground),
            Review::None => ("", cx.theme().muted_foreground),
        };
        let chip = |text: String, cx: &App| {
            div()
                .px_1p5()
                .rounded_md()
                .bg(cx.theme().list_active)
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(text)
        };
        h_flex()
            .id(("pull", ix))
            .px_3()
            .py_1p5()
            .gap_3()
            .items_center()
            .border_b_1()
            .border_color(cx.theme().border)
            .hover(|d| d.bg(cx.theme().list_hover))
            .child(
                icon(if pull.draft {
                    "git-pull-request-draft"
                } else {
                    "git-pull-request"
                })
                .small()
                .text_color(if pull.draft {
                    cx.theme().muted_foreground
                } else {
                    cx.theme().success
                }),
            )
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap_0p5()
                    .child(
                        h_flex()
                            .gap_2()
                            .items_center()
                            .child(
                                div()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(format!("#{number}")),
                            )
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(pull.title.clone()),
                            )
                            .when(pull.draft, |d| d.child(chip("Brouillon".into(), cx))),
                    )
                    .child(
                        h_flex()
                            .gap_2()
                            .items_center()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(icon("git-branch").xsmall())
                            .child(pull.branch.clone())
                            .child(format!(
                                "· {} · {}",
                                pull.author,
                                github::day(&pull.updated)
                            )),
                    ),
            )
            .when(!review.is_empty(), |d| {
                d.child(div().text_xs().text_color(review_color).child(review))
            })
            .child(Self::checks_pill(pull, cx))
            .child(
                h_flex()
                    .gap_1()
                    .child(
                        Button::new(("checkout", ix))
                            .icon(icon("git-branch"))
                            .tooltip("Basculer sur la branche")
                            .ghost()
                            .xsmall()
                            .disabled(self.busy)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.act(
                                    move |root| {
                                        github::checkout(&root, number).map(|()| {
                                            format!("Sur la branche de la pull request #{number}")
                                        })
                                    },
                                    true,
                                    cx,
                                )
                            })),
                    )
                    .child(
                        Button::new(("open-pull", ix))
                            .icon(icon("external-link"))
                            .tooltip("Ouvrir sur GitHub")
                            .ghost()
                            .xsmall()
                            .on_click(cx.listener(move |_, _, _, cx| cx.open_url(&url))),
                    )
                    .child(
                        Button::new(("merge", ix))
                            .icon(icon("git-merge"))
                            .label(if confirming {
                                "Confirmer la fusion"
                            } else {
                                ""
                            })
                            .tooltip("Fusionner (commit de fusion) et supprimer la branche")
                            .xsmall()
                            .when(confirming, |b| b.danger())
                            .when(!confirming, |b| b.ghost())
                            .disabled(self.busy || pull.draft)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if this.confirming != Some(number) {
                                    this.confirming = Some(number);
                                    return cx.notify();
                                }
                                this.act(
                                    move |root| {
                                        github::merge(&root, number, Merge::Commit)
                                            .map(|()| format!("Pull request #{number} fusionnée"))
                                    },
                                    true,
                                    cx,
                                )
                            })),
                    ),
            )
    }

    fn issue_row(
        &self,
        ix: usize,
        issue: &Issue,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let url = issue.url.clone();
        h_flex()
            .id(("issue", ix))
            .px_3()
            .py_1p5()
            .gap_3()
            .items_center()
            .border_b_1()
            .border_color(cx.theme().border)
            .hover(|d| d.bg(cx.theme().list_hover))
            .child(icon("circle-alert").small().text_color(cx.theme().success))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap_0p5()
                    .child(
                        h_flex()
                            .gap_2()
                            .items_center()
                            .child(
                                div()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(format!("#{}", issue.number)),
                            )
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(issue.title.clone()),
                            )
                            .children(issue.labels.iter().map(|label| {
                                div()
                                    .px_1p5()
                                    .rounded_md()
                                    .bg(cx.theme().list_active)
                                    .text_xs()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(label.clone())
                            })),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(format!(
                                "{} · {}",
                                issue.author,
                                github::day(&issue.updated)
                            )),
                    ),
            )
            .child(
                Button::new(("open-issue", ix))
                    .icon(icon("external-link"))
                    .tooltip("Ouvrir sur GitHub")
                    .ghost()
                    .xsmall()
                    .on_click(cx.listener(move |_, _, _, cx| cx.open_url(&url))),
            )
    }
}

impl Render for Github {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let on_pulls = self.tab == Tab::Pulls;
        let tabs = h_flex()
            .flex_shrink_0()
            .px_2()
            .border_b_1()
            .border_color(cx.theme().border)
            .child(
                section_tab(
                    "github-pulls",
                    format!("Pull requests ({})", self.pulls.len()),
                    on_pulls,
                    cx,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.tab = Tab::Pulls;
                    cx.notify();
                })),
            )
            .child(
                section_tab(
                    "github-issues",
                    format!("Issues ({})", self.issues.len()),
                    !on_pulls,
                    cx,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.tab = Tab::Issues;
                    cx.notify();
                })),
            )
            .child(div().flex_1())
            .child(
                Button::new("github-refresh")
                    .icon(icon("refresh-cw"))
                    .label("Actualiser")
                    .ghost()
                    .xsmall()
                    .disabled(self.loading.is_some())
                    .on_click(cx.listener(|this, _, _, cx| {
                        let root = this.root.clone();
                        this.refresh(root, cx)
                    })),
            );
        let create = on_pulls.then(|| {
            h_flex()
                .flex_shrink_0()
                .px_3()
                .py_1()
                .gap_2()
                .items_center()
                .border_b_1()
                .border_color(cx.theme().border)
                .child(div().flex_1().child(Input::new(&self.title).small()))
                .child(
                    Button::new("github-draft")
                        .label("Brouillon")
                        .xsmall()
                        .when(self.draft, |b| b.primary())
                        .when(!self.draft, |b| b.ghost())
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.draft = !this.draft;
                            cx.notify();
                        })),
                )
                .child(
                    Button::new("github-create")
                        .icon(icon("git-pull-request"))
                        .label("Créer une pull request")
                        .xsmall()
                        .primary()
                        .disabled(self.busy || self.root.is_none())
                        .on_click(cx.listener(|this, _, _, cx| this.create(cx))),
                )
        });
        let notice = self.notice.clone().map(|text| {
            div()
                .flex_shrink_0()
                .px_3()
                .py_1()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(text)
        });
        let body = if let Some(error) = self.error.clone() {
            empty_state("git-pull-request", "GitHub indisponible", error, cx).into_any_element()
        } else if !self.loaded {
            empty_state(
                "clock",
                "Lecture…",
                "Interrogation de GitHub avec `gh`.",
                cx,
            )
            .into_any_element()
        } else if on_pulls && self.pulls.is_empty() {
            empty_state(
                "git-pull-request",
                "Aucune pull request ouverte",
                "Poussez une branche, puis « Créer une pull request » : le titre est repris des commits si vous n'en écrivez pas.",
                cx,
            )
            .into_any_element()
        } else if !on_pulls && self.issues.is_empty() {
            empty_state(
                "circle-alert",
                "Aucune issue ouverte",
                "Les issues ouvertes du dépôt apparaîtront ici.",
                cx,
            )
            .into_any_element()
        } else if on_pulls {
            let pulls = self.pulls.clone();
            v_flex()
                .id("github-list")
                .size_full()
                .overflow_y_scroll()
                .children(
                    pulls
                        .iter()
                        .enumerate()
                        .map(|(ix, pull)| self.pull_row(ix, pull, cx)),
                )
                .into_any_element()
        } else {
            let issues = self.issues.clone();
            v_flex()
                .id("github-list")
                .size_full()
                .overflow_y_scroll()
                .children(
                    issues
                        .iter()
                        .enumerate()
                        .map(|(ix, issue)| self.issue_row(ix, issue, cx)),
                )
                .into_any_element()
        };
        v_flex()
            .size_full()
            .text_sm()
            .child(tabs)
            .children(create)
            .children(notice)
            .child(div().flex_1().min_h_0().child(body))
    }
}

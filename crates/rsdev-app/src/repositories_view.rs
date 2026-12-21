//! La fenêtre « Dépôts » : l'état de chaque dépôt des projets ouverts, et les échanges en une fois.

use std::{collections::HashMap, path::PathBuf};

use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use rsdev_core::{
    git::Remote,
    repositories::{self, Repository},
};

use crate::appearance::icon;

pub enum RepositoriesEvent {
    /// Ouvrir le dépôt comme projet, dans un onglet.
    Open(PathBuf),
    /// Des fichiers ont pu changer sur le disque.
    Synced,
}

#[derive(Default)]
pub struct Repositories {
    roots: Vec<PathBuf>,
    found: Vec<Repository>,
    /// Le dernier résultat de chaque dépôt, et s'il a réussi.
    results: HashMap<PathBuf, (bool, SharedString)>,
    /// Échanges en cours.
    pending: usize,
    loading: Option<Task<()>>,
    /// « Tout envoyer » attend sa confirmation.
    pushing: bool,
}

impl EventEmitter<RepositoriesEvent> for Repositories {}

impl Repositories {
    pub fn refresh(&mut self, roots: Vec<PathBuf>, cx: &mut Context<Self>) {
        self.roots = roots.clone();
        self.pushing = false;
        let found = cx.background_spawn(async move {
            repositories::discover(&roots)
                .iter()
                .filter_map(|path| repositories::summary(path))
                .collect::<Vec<_>>()
        });
        self.loading = Some(cx.spawn(async move |this, cx| {
            let found = found.await;
            this.update(cx, |this, cx| {
                this.found = found;
                this.loading = None;
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    fn sync(&mut self, paths: Vec<PathBuf>, kind: Remote, cx: &mut Context<Self>) {
        for path in paths {
            self.pending += 1;
            self.results.insert(path.clone(), (true, "…".into()));
            let target = path.clone();
            let done = cx.background_spawn(async move { repositories::sync(&target, kind) });
            cx.spawn(async move |this, cx| {
                let result = done.await;
                this.update(cx, |this, cx| {
                    this.pending -= 1;
                    let result = match result {
                        Ok(line) => (true, line.into()),
                        Err(line) => (false, line.into()),
                    };
                    this.results.insert(path, result);
                    if this.pending == 0 {
                        this.refresh(this.roots.clone(), cx);
                        cx.emit(RepositoriesEvent::Synced);
                    }
                    cx.notify();
                })
                .ok();
            })
            .detach();
        }
        cx.notify();
    }

    fn everywhere(
        &self,
        id: &'static str,
        label: &'static str,
        kind: Remote,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let asked = kind == Remote::Push && self.pushing;
        Button::new(id)
            .label(if asked { "Confirmer l'envoi" } else { label })
            .when(!asked, |b| b.ghost())
            .xsmall()
            .disabled(self.pending > 0 || self.found.is_empty())
            .on_click(cx.listener(move |this, _, _, cx| {
                // Publier ne se défait pas : le premier clic demande, le second agit.
                if kind == Remote::Push && !this.pushing {
                    this.pushing = true;
                    return cx.notify();
                }
                this.pushing = false;
                // Envoyer ne concerne que les dépôts qui ont quelque chose à envoyer.
                let paths = this
                    .found
                    .iter()
                    .filter(|r| kind != Remote::Push || r.ahead > 0)
                    .filter(|r| kind != Remote::Pull || r.upstream)
                    .map(|r| r.path.clone())
                    .collect();
                this.sync(paths, kind, cx);
            }))
    }
}

impl Render for Repositories {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let toolbar = h_flex()
            .flex_shrink_0()
            .px_2()
            .py_1()
            .gap_1()
            .child(self.everywhere("fetch-all", "Tout récupérer", Remote::Fetch, cx))
            .child(self.everywhere("pull-all", "Tout mettre à jour", Remote::Pull, cx))
            .child(self.everywhere("push-all", "Tout envoyer", Remote::Push, cx))
            .child(
                Button::new("refresh-repositories")
                    .label("Actualiser")
                    .ghost()
                    .xsmall()
                    .on_click(cx.listener(|this, _, _, cx| this.refresh(this.roots.clone(), cx))),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(match (&self.loading, self.found.len()) {
                        (Some(_), 0) => "Recherche…".to_owned(),
                        (_, n) => format!("{n} dépôt(s)"),
                    }),
            );
        let rows = self.found.iter().enumerate().map(|(ix, repository)| {
            let name = repository
                .path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            let result = self.results.get(&repository.path);
            let path = repository.path.clone();
            h_flex()
                .id(("repository", ix))
                .px_2()
                .py_0p5()
                .gap_3()
                .hover(|d| d.bg(cx.theme().accent))
                .child(
                    div()
                        .w(px(200.))
                        .truncate()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(name),
                )
                .child(
                    h_flex()
                        .w(px(200.))
                        .gap_1()
                        .child(icon("git-branch").xsmall())
                        .child(div().truncate().child(repository.branch.clone())),
                )
                .child(
                    div()
                        .w(px(110.))
                        .when(repository.changes > 0, |d| d.text_color(cx.theme().warning))
                        .child(match repository.changes {
                            0 => "propre".to_owned(),
                            n => format!("{n} modifié(s)"),
                        }),
                )
                .child(
                    div()
                        .w(px(80.))
                        .child(match (repository.ahead, repository.behind) {
                            (0, 0) if !repository.upstream => "local".to_owned(),
                            (ahead, behind) => format!("↑{ahead} ↓{behind}"),
                        }),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_xs()
                        .children(result.map(|(ok, line)| {
                            div()
                                .text_color(match ok {
                                    true => cx.theme().muted_foreground,
                                    false => cx.theme().danger,
                                })
                                .child(line.clone())
                        })),
                )
                .on_click(cx.listener(move |_, _, _, cx| {
                    cx.emit(RepositoriesEvent::Open(path.clone()));
                }))
        });
        v_flex().size_full().text_sm().child(toolbar).child(
            v_flex()
                .id("repositories")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .children(rows),
        )
    }
}

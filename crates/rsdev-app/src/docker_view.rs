//! La fenêtre « Docker » : les conteneurs, leur état, leur journal.

use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use rsdev_core::{
    compose::{self, Service},
    docker::{self, Action, Container},
    task::Task as Command,
};
use std::path::PathBuf;

use crate::appearance::icon;

pub enum DockerEvent {
    /// Afficher le journal dans le panneau Exécution.
    Logs(Command),
}

#[derive(Default)]
pub struct Docker {
    containers: Vec<Container>,
    /// Le dossier du projet, où l'on cherche un fichier Compose.
    root: Option<PathBuf>,
    /// Le fichier Compose du projet et ses services.
    compose: Option<(PathBuf, Vec<Service>)>,
    compose_error: Option<SharedString>,
    error: Option<SharedString>,
    /// Une commande est en cours : les boutons attendent.
    busy: bool,
    loading: Option<Task<()>>,
}

impl EventEmitter<DockerEvent> for Docker {}

impl Docker {
    pub fn refresh(&mut self, root: Option<PathBuf>, cx: &mut Context<Self>) {
        self.root = root;
        self.reload(cx);
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        let root = self.root.clone();
        let listed = cx.background_spawn(async move {
            let containers = docker::list();
            // Une pile Compose se lit même quand `docker ps` échoue : l'erreur de chacun s'affiche à part.
            let stack = root.as_deref().and_then(compose::find_file).map(|file| {
                let services = compose::services(&file);
                (file, services)
            });
            (containers, stack)
        });
        self.loading = Some(cx.spawn(async move |this, cx| {
            let (listed, stack) = listed.await;
            this.update(cx, |this, cx| {
                this.loading = None;
                match stack {
                    Some((file, Ok(services))) => {
                        this.compose = Some((file, services));
                        this.compose_error = None;
                    }
                    Some((file, Err(error))) => {
                        this.compose = Some((file, Vec::new()));
                        this.compose_error = Some(error.into());
                    }
                    None => {
                        this.compose = None;
                        this.compose_error = None;
                    }
                }
                match listed {
                    Ok(containers) => {
                        this.containers = containers;
                        this.error = None;
                    }
                    Err(error) => {
                        this.containers.clear();
                        this.error = Some(error.into());
                    }
                }
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    fn act(&mut self, id: String, action: Action, cx: &mut Context<Self>) {
        self.busy = true;
        let done = cx.background_spawn(async move { docker::act(&id, action) });
        cx.spawn(async move |this, cx| {
            let done = done.await;
            this.update(cx, |this, cx| {
                this.busy = false;
                match done {
                    Ok(()) => this.reload(cx),
                    Err(error) => this.error = Some(error.into()),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    /// Démarre, arrête ou redémarre un service de la pile, puis relit l'état.
    fn act_service(&mut self, name: String, action: compose::Action, cx: &mut Context<Self>) {
        let Some((file, _)) = self.compose.clone() else {
            return;
        };
        self.busy = true;
        let done = cx.background_spawn(async move { compose::act(&file, &name, action) });
        cx.spawn(async move |this, cx| {
            let done = done.await;
            this.update(cx, |this, cx| {
                this.busy = false;
                match done {
                    Ok(()) => this.reload(cx),
                    Err(error) => this.compose_error = Some(error.into()),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    /// La section de la pile Compose du projet : ses boutons, puis un service par ligne.
    fn compose_section(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (file, services) = self.compose.clone()?;
        let name = file
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let running = services.iter().filter(|s| s.running()).count();
        let (up, down, all_logs) = (
            compose::up(&file),
            compose::down(&file),
            compose::logs(&file, None),
        );
        let bar = h_flex()
            .flex_shrink_0()
            .px_2()
            .py_1()
            .gap_2()
            .items_center()
            .bg(cx.theme().list_active)
            .child(icon("layers").small().text_color(cx.theme().primary))
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(format!("Compose · {name}")),
            )
            .child(
                div()
                    .flex_1()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(format!("{running} en marche sur {}", services.len())),
            )
            .child(
                Button::new("compose-up")
                    .icon(icon("play"))
                    .label("Tout démarrer")
                    .tooltip("docker compose up -d : crée et démarre la pile (suivi dans le panneau Exécution)")
                    .primary()
                    .xsmall()
                    .on_click(cx.listener(move |_, _, _, cx| cx.emit(DockerEvent::Logs(up.clone())))),
            )
            .child(
                Button::new("compose-down")
                    .icon(icon("square"))
                    .label("Tout arrêter")
                    .tooltip("docker compose down : arrête la pile et supprime ses conteneurs, pas ses volumes")
                    .ghost()
                    .xsmall()
                    .on_click(cx.listener(move |_, _, _, cx| cx.emit(DockerEvent::Logs(down.clone())))),
            )
            .child(
                Button::new("compose-logs")
                    .icon(icon("scroll-text"))
                    .label("Journal")
                    .ghost()
                    .xsmall()
                    .on_click(cx.listener(move |_, _, _, cx| {
                        cx.emit(DockerEvent::Logs(all_logs.clone()))
                    })),
            );
        let rows =
            services.iter().enumerate().map(|(ix, service)| {
                let button =
                    |id: &'static str, glyph: &str, tip: &'static str, action: compose::Action| {
                        let name = service.name.clone();
                        Button::new((id, ix))
                            .icon(icon(glyph))
                            .tooltip(tip)
                            .ghost()
                            .xsmall()
                            .disabled(self.busy)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.act_service(name.clone(), action, cx)
                            }))
                    };
                let actions = h_flex().w(px(80.)).gap_1().map(|row| {
                    if service.running() {
                        row.child(button("c-stop", "square", "Arrêter", compose::Action::Stop))
                            .child(button(
                                "c-restart",
                                "refresh-cw",
                                "Redémarrer",
                                compose::Action::Restart,
                            ))
                    } else {
                        row.child(button(
                            "c-start",
                            "play",
                            "Démarrer",
                            compose::Action::Start,
                        ))
                    }
                });
                let log = compose::logs(&file, Some(&service.name));
                h_flex()
                    .px_2()
                    .py_0p5()
                    .gap_3()
                    .hover(|d| d.bg(cx.theme().accent))
                    .child(div().size(px(8.)).flex_shrink_0().rounded_full().bg(
                        if service.running() {
                            cx.theme().success
                        } else {
                            cx.theme().muted_foreground
                        },
                    ))
                    .child(
                        div()
                            .w(px(220.))
                            .truncate()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(service.name.clone()),
                    )
                    .child(div().w(px(220.)).truncate().child(service.image.clone()))
                    .child(
                        div()
                            .w(px(170.))
                            .truncate()
                            .text_color(cx.theme().muted_foreground)
                            .child(service.status.clone()),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .child(service.ports.clone()),
                    )
                    .child(
                        Button::new(("c-logs", ix))
                            .label("Journal")
                            .ghost()
                            .xsmall()
                            .on_click(cx.listener(move |_, _, _, cx| {
                                cx.emit(DockerEvent::Logs(log.clone()))
                            })),
                    )
                    .child(actions)
            });
        Some(
            v_flex()
                .flex_shrink_0()
                .border_b_1()
                .border_color(cx.theme().border)
                .child(bar)
                .children(
                    self.compose_error
                        .clone()
                        .map(|error| div().px_3().text_color(cx.theme().danger).child(error)),
                )
                .children(rows)
                .into_any_element(),
        )
    }

    fn row(
        &self,
        ix: usize,
        container: &Container,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let button = |name: &'static str, icon_name: &str, tip: &'static str, action: Action| {
            let id = container.id.clone();
            Button::new((name, ix))
                .icon(icon(icon_name))
                .tooltip(tip)
                .ghost()
                .xsmall()
                .disabled(self.busy)
                .on_click(cx.listener(move |this, _, _, cx| this.act(id.clone(), action, cx)))
        };
        let actions = h_flex()
            .w(px(80.))
            .gap_1()
            .map(|row| match container.running {
                true => row
                    .child(button("stop", "square", "Arrêter", Action::Stop))
                    .child(button(
                        "restart",
                        "refresh-cw",
                        "Redémarrer",
                        Action::Restart,
                    )),
                false => row.child(button("start", "play", "Démarrer", Action::Start)),
            });
        let shown = container.clone();
        h_flex()
            .px_2()
            .py_0p5()
            .gap_3()
            .hover(|d| d.bg(cx.theme().accent))
            .child(
                div()
                    .size(px(8.))
                    .flex_shrink_0()
                    .rounded_full()
                    .bg(match container.running {
                        true => cx.theme().success,
                        false => cx.theme().muted_foreground,
                    }),
            )
            .child(
                div()
                    .w(px(220.))
                    .truncate()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(container.name.clone()),
            )
            .child(div().w(px(220.)).truncate().child(container.image.clone()))
            .child(
                div()
                    .w(px(170.))
                    .truncate()
                    .text_color(cx.theme().muted_foreground)
                    .child(container.status.clone()),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(container.ports.clone()),
            )
            .child(
                Button::new(("logs", ix))
                    .label("Journal")
                    .ghost()
                    .xsmall()
                    .on_click(cx.listener(move |_, _, _, cx| {
                        cx.emit(DockerEvent::Logs(docker::logs(&shown)));
                    })),
            )
            .child(actions)
    }
}

impl Render for Docker {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let containers = self.containers.clone();
        let rows: Vec<_> = containers
            .iter()
            .enumerate()
            .map(|(ix, container)| self.row(ix, container, cx))
            .collect();
        let running = containers.iter().filter(|c| c.running).count();
        let summary = match (&self.loading, containers.len()) {
            (Some(_), 0) => "Lecture…".to_owned(),
            (_, total) => format!("{running} en marche sur {total}"),
        };
        let compose = self.compose_section(cx);
        v_flex()
            .size_full()
            .text_sm()
            .children(compose)
            .child(
                h_flex()
                    .flex_shrink_0()
                    .px_2()
                    .py_1()
                    .gap_2()
                    .child(
                        Button::new("refresh-containers")
                            .label("Actualiser")
                            .ghost()
                            .xsmall()
                            .on_click(cx.listener(|this, _, _, cx| this.reload(cx))),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(summary),
                    ),
            )
            .children(
                self.error
                    .clone()
                    .map(|error| div().px_3().text_color(cx.theme().danger).child(error)),
            )
            .when(!containers.is_empty(), |d| {
                // Les mêmes largeurs que les lignes, pour que les colonnes s'alignent sous leur titre.
                let title = |text: &'static str| {
                    div()
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(cx.theme().muted_foreground)
                        .child(text)
                };
                d.child(
                    h_flex()
                        .flex_shrink_0()
                        .px_2()
                        .py_0p5()
                        .gap_3()
                        .border_b_1()
                        .border_color(cx.theme().border)
                        .child(div().w(px(8.)).flex_shrink_0())
                        .child(title("CONTENEUR").w(px(220.)))
                        .child(title("IMAGE").w(px(220.)))
                        .child(title("ÉTAT").w(px(170.)))
                        .child(title("PORTS").flex_1()),
                )
            })
            .child(
                v_flex()
                    .id("containers")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .children(rows),
            )
    }
}

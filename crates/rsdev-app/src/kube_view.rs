//! Le panneau « Kubernetes » : les pods du contexte courant, ceux en difficulté d'abord, avec journal et suppression.

use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::{Input, InputEvent, InputState},
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use rsdev_core::{
    kube::{self, Pod},
    task::Task as Command,
};

use crate::{appearance::icon, widgets::empty_state};

pub enum KubeEvent {
    /// Afficher le journal d'un pod dans le panneau Exécution.
    Logs(Command),
}

pub struct Kube {
    contexts: Vec<String>,
    /// Le contexte utilisé : celui de `kubectl` au départ, puis celui que l'utilisateur choisit.
    context: Option<String>,
    pods: Vec<Pod>,
    error: Option<SharedString>,
    notice: Option<SharedString>,
    loaded: bool,
    busy: bool,
    /// La suppression demandée une première fois : la répéter la confirme.
    confirming: Option<(String, String)>,
    namespace: Entity<InputState>,
    loading: Option<Task<()>>,
    _subscription: Subscription,
}

impl EventEmitter<KubeEvent> for Kube {}

fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(0))
}

impl Kube {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let namespace =
            cx.new(|cx| InputState::new(window, cx).placeholder("Espace de noms (vide : tous)"));
        let subscription = cx.subscribe(&namespace, |this, _, event, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                this.refresh(cx);
            }
        });
        Self {
            contexts: Vec::new(),
            context: None,
            pods: Vec::new(),
            error: None,
            notice: None,
            loaded: false,
            busy: false,
            confirming: None,
            namespace,
            loading: None,
            _subscription: subscription,
        }
    }

    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        self.confirming = None;
        let namespace = self.namespace.read(cx).value().trim().to_owned();
        let chosen = self.context.clone();
        let listed = cx.background_spawn(async move {
            let (contexts, current) = kube::contexts()?;
            let context = chosen
                .filter(|c| contexts.contains(c))
                .or(current)
                .ok_or_else(|| {
                    "Aucun contexte Kubernetes courant : choisissez-en un avec `kubectl config use-context`"
                        .to_owned()
                })?;
            let ns = (!namespace.is_empty()).then_some(namespace.as_str());
            let pods = kube::pods(&context, ns, now())?;
            Ok::<_, String>((contexts, context, pods))
        });
        self.loading = Some(cx.spawn(async move |this, cx| {
            let listed = listed.await;
            this.update(cx, |this, cx| {
                this.loading = None;
                this.loaded = true;
                match listed {
                    Ok((contexts, context, pods)) => {
                        this.contexts = contexts;
                        this.context = Some(context);
                        this.pods = pods;
                        this.error = None;
                    }
                    Err(error) => {
                        this.pods.clear();
                        this.error = Some(error.into());
                    }
                }
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    /// Passe au contexte suivant de la configuration, puis relit les pods.
    fn next_context(&mut self, cx: &mut Context<Self>) {
        if self.contexts.len() < 2 {
            return;
        }
        let at = self
            .context
            .as_ref()
            .and_then(|c| self.contexts.iter().position(|x| x == c))
            .map_or(0, |i| i + 1);
        self.context = Some(self.contexts[at % self.contexts.len()].clone());
        self.refresh(cx);
    }

    fn delete(&mut self, pod: Pod, cx: &mut Context<Self>) {
        let Some(context) = self.context.clone() else {
            return;
        };
        self.busy = true;
        self.confirming = None;
        let name = format!("{}/{}", pod.namespace, pod.name);
        let done = cx.background_spawn(async move { kube::delete_pod(&context, &pod) });
        cx.spawn(async move |this, cx| {
            let done = done.await;
            this.update(cx, |this, cx| {
                this.busy = false;
                match done {
                    Ok(()) => {
                        this.notice = Some(format!("Pod {name} supprimé").into());
                        this.refresh(cx);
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

    fn row(&self, ix: usize, pod: &Pod, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let id = (pod.namespace.clone(), pod.name.clone());
        let confirming = self.confirming.as_ref() == Some(&id);
        let color = if pod.healthy {
            cx.theme().success
        } else if matches!(
            pod.status.as_str(),
            "Pending" | "ContainerCreating" | "Terminating"
        ) {
            cx.theme().warning
        } else {
            cx.theme().danger
        };
        let context = self.context.clone().unwrap_or_default();
        let shown = pod.clone();
        let to_delete = pod.clone();
        h_flex()
            .id(("pod", ix))
            .px_2()
            .py_0p5()
            .gap_3()
            .items_center()
            .hover(|d| d.bg(cx.theme().accent))
            .child(div().size(px(8.)).flex_shrink_0().rounded_full().bg(color))
            .child(
                div()
                    .w(px(140.))
                    .truncate()
                    .text_color(cx.theme().muted_foreground)
                    .child(pod.namespace.clone()),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(pod.name.clone()),
            )
            .child(div().w(px(50.)).child(pod.ready.clone()))
            .child(
                div()
                    .w(px(150.))
                    .truncate()
                    .text_color(color)
                    .child(pod.status.clone()),
            )
            .child(
                div()
                    .w(px(60.))
                    .text_color(if pod.restarts > 3 {
                        cx.theme().warning
                    } else {
                        cx.theme().muted_foreground
                    })
                    .child(pod.restarts.to_string()),
            )
            .child(
                div()
                    .w(px(50.))
                    .text_color(cx.theme().muted_foreground)
                    .child(pod.age.clone()),
            )
            .child(
                Button::new(("pod-logs", ix))
                    .label("Journal")
                    .ghost()
                    .xsmall()
                    .on_click(cx.listener(move |_, _, _, cx| {
                        cx.emit(KubeEvent::Logs(kube::logs(&context, &shown)));
                    })),
            )
            .child(
                div().w(px(150.)).flex_shrink_0().child(
                    Button::new(("pod-delete", ix))
                        .icon(icon("trash"))
                        .label(if confirming {
                            "Confirmer la suppression"
                        } else {
                            ""
                        })
                        .tooltip("Supprimer le pod (son contrôleur en recrée un)")
                        .xsmall()
                        .when(confirming, |b| b.danger())
                        .when(!confirming, |b| b.ghost())
                        .disabled(self.busy)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let id = (to_delete.namespace.clone(), to_delete.name.clone());
                            if this.confirming.as_ref() != Some(&id) {
                                this.confirming = Some(id);
                                return cx.notify();
                            }
                            this.delete(to_delete.clone(), cx);
                        })),
                ),
            )
    }
}

impl Render for Kube {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let pods = self.pods.clone();
        let in_trouble = pods.iter().filter(|p| !p.healthy).count();
        let summary = match (&self.loading, pods.len()) {
            (Some(_), 0) => "Lecture…".to_owned(),
            (_, total) => format!("{total} pod(s), {in_trouble} en difficulté"),
        };
        let toolbar = h_flex()
            .flex_shrink_0()
            .px_2()
            .py_1()
            .gap_2()
            .items_center()
            .child(
                Button::new("kube-context")
                    .icon(icon("ship-wheel"))
                    .label(
                        self.context
                            .clone()
                            .unwrap_or_else(|| "aucun contexte".into()),
                    )
                    .tooltip("Contexte Kubernetes (cliquer pour passer au suivant)")
                    .xsmall()
                    .ghost()
                    .disabled(self.contexts.len() < 2)
                    .on_click(cx.listener(|this, _, _, cx| this.next_context(cx))),
            )
            .child(div().w(px(220.)).child(Input::new(&self.namespace).small()))
            .child(
                Button::new("kube-refresh")
                    .icon(icon("refresh-cw"))
                    .label("Actualiser")
                    .ghost()
                    .xsmall()
                    .disabled(self.loading.is_some())
                    .on_click(cx.listener(|this, _, _, cx| this.refresh(cx))),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(summary),
            )
            .children(self.notice.clone().map(|text| {
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(text)
            }));
        let muted = cx.theme().muted_foreground;
        let title = move |text: &'static str| {
            div()
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(muted)
                .child(text)
        };
        let body = if let Some(error) = self.error.clone() {
            empty_state("ship-wheel", "Kubernetes indisponible", error, cx).into_any_element()
        } else if !self.loaded {
            empty_state(
                "clock",
                "Lecture…",
                "Interrogation du cluster avec `kubectl`.",
                cx,
            )
            .into_any_element()
        } else if pods.is_empty() {
            empty_state(
                "ship-wheel",
                "Aucun pod",
                "Aucun pod dans cet espace de noms. Videz le champ pour voir tous les espaces de noms.",
                cx,
            )
            .into_any_element()
        } else {
            let rows: Vec<_> = pods
                .iter()
                .enumerate()
                .map(|(ix, pod)| self.row(ix, pod, cx))
                .collect();
            v_flex()
                .size_full()
                .child(
                    h_flex()
                        .flex_shrink_0()
                        .px_2()
                        .py_0p5()
                        .gap_3()
                        .border_b_1()
                        .border_color(cx.theme().border)
                        .child(div().w(px(8.)).flex_shrink_0())
                        .child(title("ESPACE").w(px(140.)))
                        .child(title("POD").flex_1())
                        .child(title("PRÊT").w(px(50.)))
                        .child(title("ÉTAT").w(px(150.)))
                        .child(title("REDÉM.").w(px(60.)))
                        .child(title("ÂGE").w(px(50.)))
                        .child(div().w(px(60.)))
                        .child(div().w(px(150.))),
                )
                .child(
                    v_flex()
                        .id("pods")
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scroll()
                        .children(rows),
                )
                .into_any_element()
        };
        v_flex()
            .size_full()
            .text_sm()
            .child(toolbar)
            .child(div().flex_1().min_h_0().child(body))
    }
}

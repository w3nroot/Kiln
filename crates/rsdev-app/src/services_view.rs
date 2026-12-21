//! La fenêtre Services : les serveurs de développement du poste.

use std::path::PathBuf;

use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Selectable as _, Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::{Input, InputEvent, InputState, Textarea, TextareaState},
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use rsdev_core::services::{self, Command, Draft, Kind, Service, Status, Supervisor, Uuid};

use crate::{
    appearance::icon,
    services_model::{self, Model, ServicesEvent},
};

struct Form {
    editing: Option<Uuid>,
    name: Entity<InputState>,
    dir: Entity<InputState>,
    command: Entity<InputState>,
    url: Entity<InputState>,
    env: Entity<TextareaState>,
    order: Entity<InputState>,
    kind: Kind,
    auto_restart: bool,
    errors: Vec<String>,
}

pub struct Services {
    model: Entity<Model>,
    project: Option<PathBuf>,
    scroll: UniformListScrollHandle,
    seen_log: u64,
    filter: Entity<InputState>,
    form: Option<Form>,
    /// Le service dont la suppression attend un second clic.
    deleting: Option<Uuid>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<ServicesEvent> for Services {}

fn input(
    value: &str,
    placeholder: &'static str,
    window: &mut Window,
    cx: &mut Context<Services>,
) -> Entity<InputState> {
    let value = value.to_owned();
    cx.new(|cx| {
        let mut state = InputState::new(window, cx).placeholder(placeholder);
        state.set_value(value, window, cx);
        state
    })
}

impl Services {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let filter = cx.new(|cx| InputState::new(window, cx).placeholder("Filtrer le journal…"));
        let model = services_model::shared(cx);
        let subscriptions = vec![
            cx.subscribe(&filter, |_, _, event, cx| {
                if matches!(event, InputEvent::Change) {
                    cx.notify();
                }
            }),
            cx.observe(&model, |this, model, cx| {
                let model = model.read(cx);
                if model.log_version != this.seen_log {
                    this.seen_log = model.log_version;
                    let last = model.lines.len().saturating_sub(1);
                    this.scroll.scroll_to_item(last, ScrollStrategy::Bottom);
                }
                cx.notify();
            }),
            cx.subscribe(&model, |_, _, event, cx| {
                let ServicesEvent::Report(message) = event;
                cx.emit(ServicesEvent::Report(message.clone()));
            }),
        ];
        Self {
            model,
            project: None,
            scroll: Default::default(),
            seen_log: 0,
            filter,
            form: None,
            deleting: None,
            _subscriptions: subscriptions,
        }
    }

    pub fn set_project(&mut self, root: PathBuf) {
        self.project = Some(root);
    }

    pub fn open(&mut self, cx: &mut Context<Self>) {
        self.model.update(cx, |model, cx| model.open(cx));
    }

    fn send(&mut self, command: Command, cx: &mut Context<Self>) {
        self.model.update(cx, |model, cx| model.send(command, cx));
    }

    fn select(&mut self, id: Uuid, cx: &mut Context<Self>) {
        self.deleting = None;
        self.model.update(cx, |model, cx| model.select(id, cx));
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        self.model.update(cx, |model, cx| model.refresh(cx));
    }

    fn edit(
        &mut self,
        editing: Option<Uuid>,
        draft: Draft,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let env = draft
            .env_vars
            .iter()
            .map(|(k, v)| format!("{k}={v}"))
            .collect::<Vec<_>>()
            .join("\n");
        self.form = Some(Form {
            editing,
            name: input(&draft.name, "Nom", window, cx),
            dir: input(
                &draft.working_dir.display().to_string(),
                "Dossier",
                window,
                cx,
            ),
            command: input(&draft.command, "Commande (selon le type)", window, cx),
            url: input(
                draft.url.as_deref().unwrap_or_default(),
                "http://localhost:3000",
                window,
                cx,
            ),
            env: cx.new(|cx| {
                let mut state = TextareaState::new(window, cx)
                    .auto_grow(2, 6)
                    .placeholder("CLÉ=valeur, une par ligne");
                state.set_value(env, window, cx);
                state
            }),
            order: input(&draft.start_order.to_string(), "0", window, cx),
            kind: draft.kind,
            auto_restart: draft.auto_restart,
            errors: Vec::new(),
        });
        if let Some(form) = &self.form {
            form.name.update(cx, |name, cx| name.focus(window, cx));
        }
        cx.notify();
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        let Some(form) = &mut self.form else {
            return;
        };
        let text = |state: &Entity<InputState>| state.read(cx).value().to_string();
        let env_vars = form
            .env
            .read(cx)
            .value()
            .lines()
            .filter(|pair| !pair.trim().is_empty())
            .map(|pair| {
                let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
                (key.to_owned(), value.to_owned())
            })
            .collect();
        let Ok(start_order) = text(&form.order).trim().parse() else {
            form.errors = vec!["L'ordre de démarrage : un nombre de 0 à 99".into()];
            return cx.notify();
        };
        let draft = Draft {
            name: text(&form.name),
            working_dir: text(&form.dir).into(),
            kind: form.kind,
            command: text(&form.command),
            url: Some(text(&form.url)),
            env_vars,
            auto_restart: form.auto_restart,
            start_order,
        };
        let editing = form.editing;
        let saved = self.model.update(cx, |model, _| {
            model.supervisor.as_mut().map(|s| s.save(editing, draft))
        });
        match saved {
            None => return,
            Some(Ok(id)) => {
                self.form = None;
                self.refresh(cx);
                self.select(id, cx);
            }
            Some(Err(errors)) => form.errors = errors,
        }
        cx.notify();
    }

    fn delete(&mut self, id: Uuid, cx: &mut Context<Self>) {
        if self.deleting != Some(id) {
            self.deleting = Some(id);
            return cx.notify();
        }
        self.deleting = None;
        let removed = self.model.update(cx, |model, cx| {
            let removed = model.supervisor.as_mut().map(|s| s.remove(id));
            model.selected = None;
            model.lines.clear();
            model.refresh(cx);
            removed
        });
        if let Some(Err(error)) = removed {
            cx.emit(ServicesEvent::Report(error));
        }
        cx.notify();
    }

    /// Choisit le dossier du service avec le sélecteur du système.
    fn browse(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: None,
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = picked.await else {
                return;
            };
            let Some(path) = paths.first().map(|p| p.display().to_string()) else {
                return;
            };
            this.update_in(cx, |this, window, cx| {
                if let Some(form) = &this.form {
                    form.dir
                        .update(cx, |dir, cx| dir.set_value(path, window, cx));
                }
            })
            .ok();
        })
        .detach();
    }

    fn save_file(&mut self, name: &str, content: String, cx: &mut Context<Self>) {
        let dir = self.project.clone().unwrap_or_else(|| ".".into());
        let picked = cx.prompt_for_new_path(&dir, Some(name));
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(path))) = picked.await else {
                return;
            };
            let message = match std::fs::write(&path, content) {
                Ok(()) => format!("Écrit dans {}", path.display()),
                Err(error) => format!("Écriture impossible : {error}"),
            };
            this.update(cx, |_, cx| cx.emit(ServicesEvent::Report(message)))
                .ok();
        })
        .detach();
    }

    fn import(&mut self, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: None,
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = picked.await else {
                return;
            };
            let Some(path) = paths.first() else {
                return;
            };
            let json = std::fs::read_to_string(path);
            this.update(cx, |this, cx| {
                let imported = json.map(|json| {
                    this.model.update(cx, |model, _| {
                        model.supervisor.as_mut().map(|s| s.import(&json))
                    })
                });
                let message = match imported {
                    Ok(Some(result)) => match result {
                        Ok((added, replaced)) => {
                            format!("{added} service(s) ajouté(s), {replaced} remplacé(s)")
                        }
                        Err(error) => error,
                    },
                    Err(error) => format!("Lecture impossible : {error}"),
                    Ok(None) => return,
                };
                cx.emit(ServicesEvent::Report(message));
                this.refresh(cx);
            })
            .ok();
        })
        .detach();
    }

    fn render_toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let model = self.model.read(cx);
        let ready = model.supervisor.is_some();
        let client = model.supervisor.as_ref().is_some_and(Supervisor::is_client);
        let export_env = model.export_env;
        let button = |id: &'static str, glyph: &str, label: &'static str| {
            Button::new(id)
                .icon(icon(glyph))
                .label(label)
                .xsmall()
                .ghost()
                .disabled(!ready)
        };
        h_flex()
            .flex_shrink_0()
            .px_2()
            .py_1()
            .gap_1()
            .border_b_1()
            .border_color(cx.theme().border)
            .child(
                button("add", "plus", "Ajouter").on_click(cx.listener(|this, _, window, cx| {
                    let dir = this.project.clone().unwrap_or_default();
                    let draft = Draft {
                        working_dir: dir,
                        ..Draft::default()
                    };
                    this.edit(None, draft, window, cx)
                })),
            )
            .child(
                button("add-project", "folder-plus", "Ajouter ce projet")
                    .disabled(!ready || self.project.is_none())
                    .on_click(cx.listener(|this, _, window, cx| {
                        if let Some(root) = this.project.clone() {
                            this.edit(None, services::suggest(&root), window, cx)
                        }
                    })),
            )
            .child(
                button("start-all", "play", "Tout démarrer")
                    .on_click(cx.listener(|this, _, _, cx| this.send(Command::StartAll, cx))),
            )
            .child(
                button("stop-all", "square", "Tout arrêter")
                    .on_click(cx.listener(|this, _, _, cx| this.send(Command::StopAll, cx))),
            )
            .child(div().flex_1())
            .when(client, |d| {
                d.child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child("Process lancés par une autre fenêtre Kiln"),
                )
            })
            .child(
                Button::new("export-env")
                    .icon(icon(if export_env { "square-check" } else { "square" }))
                    .label("Avec les variables")
                    .xsmall()
                    .ghost()
                    .tooltip("Les exports contiennent alors les variables d'environnement")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.model.update(cx, |model, cx| {
                            model.export_env = !model.export_env;
                            cx.notify();
                        });
                    })),
            )
            .child(
                button("import", "download", "Importer")
                    .on_click(cx.listener(|this, _, _, cx| this.import(cx))),
            )
            .child(button("export", "upload", "Exporter").on_click(cx.listener(
                |this, _, _, cx| {
                    let model = this.model.read(cx);
                    let export = model
                        .supervisor
                        .as_ref()
                        .map(|s| s.export(model.export_env));
                    match export {
                        Some(Ok(json)) => this.save_file("services.json", json, cx),
                        Some(Err(error)) => cx.emit(ServicesEvent::Report(error)),
                        None => {}
                    }
                },
            )))
    }

    fn render_row(&self, service: &Service, cx: &mut Context<Self>) -> AnyElement {
        let id = service.id;
        let color = match service.status {
            Status::Running => cx.theme().success,
            Status::Building => cx.theme().warning,
            Status::Failed => cx.theme().danger,
            Status::Stopped => cx.theme().muted_foreground,
        };
        let detail = if service.active {
            let health = match service.healthy {
                Some(true) => " · ✓ répond",
                Some(false) => " · ✗ ne répond pas",
                None => "",
            };
            format!("{:.0} % · {:.0} Mo{health}", service.cpu, service.memory)
        } else {
            service.error.clone().unwrap_or_else(|| "arrêté".into())
        };
        let action = |id_: &'static str, glyph: &str, tip: &'static str| {
            Button::new((id_, id.as_u128() as u64))
                .icon(icon(glyph))
                .xsmall()
                .ghost()
                .tooltip(tip)
        };
        let buttons = h_flex()
            .gap_0p5()
            .when(!service.active, |d| {
                d.child(
                    action("start", "play", "Démarrer")
                        .text_color(cx.theme().success)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.select(id, cx);
                            this.send(Command::Start(id), cx)
                        })),
                )
            })
            .when(service.active, |d| {
                d.child(
                    action("restart", "rotate-cw", "Redémarrer").on_click(cx.listener(
                        move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.send(Command::Restart(id), cx)
                        },
                    )),
                )
                .child(
                    action("stop", "square", "Arrêter")
                        .text_color(cx.theme().danger)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.send(Command::Stop(id), cx)
                        })),
                )
            });
        h_flex()
            .id(("service", id.as_u128() as u64))
            .flex_shrink_0()
            .px_2()
            .py_1()
            .gap_2()
            .rounded_md()
            .hover(|d| d.bg(cx.theme().accent))
            .when(self.model.read(cx).selected == Some(id), |d| {
                d.bg(cx.theme().list_active)
            })
            .child(div().size(px(9.)).flex_shrink_0().rounded_full().bg(color))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(
                        h_flex().gap_1p5().child(service.draft.name.clone()).child(
                            div()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child(service.draft.kind.display_name()),
                        ),
                    )
                    .child(
                        div()
                            .truncate()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(detail),
                    ),
            )
            .child(buttons)
            .on_click(cx.listener(move |this, _, _, cx| {
                this.form = None;
                this.select(id, cx);
                this.refresh(cx);
            }))
            .into_any_element()
    }

    fn render_logs(&self, service: &Service, cx: &mut Context<Self>) -> AnyElement {
        let id = service.id;
        let query = self.filter.read(cx).value().to_lowercase();
        let shown: Vec<SharedString> = self
            .model
            .read(cx)
            .lines
            .iter()
            .filter(|l| query.is_empty() || l.to_lowercase().contains(&query))
            .cloned()
            .collect();
        let url = service.draft.url.clone();
        let draft = service.draft.clone();
        let tool = |id_: &'static str, glyph: &str, tip: &'static str| {
            Button::new(id_)
                .icon(icon(glyph))
                .xsmall()
                .ghost()
                .tooltip(tip)
        };
        let bar =
            h_flex()
                .flex_shrink_0()
                .px_2()
                .py_1()
                .gap_1()
                .child(div().w(px(260.)).child(Input::new(&self.filter).xsmall()))
                .child(div().flex_1())
                .children(url.map(|url| {
                    tool("open-url", "external-link", "Ouvrir dans le navigateur")
                        .on_click(cx.listener(move |_, _, _, cx| cx.open_url(&url)))
                }))
                .child(tool("clear-logs", "eraser", "Effacer le journal").on_click(
                    cx.listener(move |this, _, _, cx| this.send(Command::ClearLogs(id), cx)),
                ))
                .child(
                    tool("export-logs", "save", "Exporter le journal").on_click(cx.listener(
                        |this, _, _, cx| {
                            let lines = &this.model.read(cx).lines;
                            let text: Vec<&str> = lines.iter().map(|l| l.as_ref()).collect();
                            let text = text.join("\n");
                            this.save_file("journal.log", text, cx)
                        },
                    )),
                )
                .child(
                    tool("edit-service", "pencil", "Modifier").on_click(cx.listener(
                        move |this, _, window, cx| this.edit(Some(id), draft.clone(), window, cx),
                    )),
                )
                .child(
                    tool("delete-service", "trash-2", "Supprimer")
                        .when(self.deleting == Some(id), |b| {
                            b.label("Confirmer la suppression").danger()
                        })
                        .on_click(cx.listener(move |this, _, _, cx| this.delete(id, cx))),
                );
        let list = uniform_list("service-logs", shown.len(), move |range, _, _| {
            range
                .filter_map(|ix| {
                    Some(
                        div()
                            .h(px(18.))
                            .px_3()
                            .whitespace_nowrap()
                            .child(shown.get(ix)?.clone()),
                    )
                })
                .collect()
        })
        .track_scroll(&self.scroll)
        .flex_1()
        .font_family("Menlo")
        .text_xs();
        v_flex()
            .size_full()
            .child(bar)
            .child(list)
            .into_any_element()
    }

    fn render_form(&self, form: &Form, cx: &mut Context<Self>) -> AnyElement {
        let field = |label: &'static str, content: AnyElement, cx: &App| {
            h_flex()
                .gap_2()
                .child(
                    div()
                        .w(px(130.))
                        .flex_shrink_0()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(label),
                )
                .child(div().flex_1().min_w_0().child(content))
        };
        let text = |state: &Entity<InputState>| Input::new(state).small().into_any_element();
        let kinds = h_flex()
            .gap_1()
            .flex_wrap()
            .children(Kind::ALL.into_iter().enumerate().map(|(ix, kind)| {
                Button::new(("kind", ix))
                    .label(kind.display_name())
                    .xsmall()
                    .ghost()
                    .selected(form.kind == kind)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(form) = &mut this.form {
                            form.kind = kind;
                            cx.notify();
                        }
                    }))
            }));
        let restart = Button::new("auto-restart")
            .icon(icon(if form.auto_restart {
                "square-check"
            } else {
                "square"
            }))
            .label("Relancer après un crash")
            .xsmall()
            .ghost()
            .on_click(cx.listener(|this, _, _, cx| {
                if let Some(form) = &mut this.form {
                    form.auto_restart = !form.auto_restart;
                    cx.notify();
                }
            }));
        v_flex()
            .id("service-form")
            .size_full()
            .overflow_y_scroll()
            .p_3()
            .gap_1p5()
            .child(field("Nom", text(&form.name), cx))
            .child(field("Type", kinds.into_any_element(), cx))
            .child(field(
                "Dossier",
                h_flex()
                    .gap_1()
                    .child(div().flex_1().child(Input::new(&form.dir).small()))
                    .child(
                        Button::new("browse")
                            .label("Parcourir…")
                            .small()
                            .on_click(cx.listener(|this, _, window, cx| this.browse(window, cx))),
                    )
                    .into_any_element(),
                cx,
            ))
            .child(field("Commande", text(&form.command), cx))
            .child(field("URL", text(&form.url), cx))
            .child(field(
                "Variables",
                Textarea::new(&form.env).small().into_any_element(),
                cx,
            ))
            .child(field("Ordre de démarrage", text(&form.order), cx))
            .child(field("", h_flex().child(restart).into_any_element(), cx))
            .children(form.errors.iter().map(|error| {
                div()
                    .text_xs()
                    .text_color(cx.theme().danger)
                    .child(error.clone())
            }))
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        Button::new("save-service")
                            .label("Enregistrer")
                            .small()
                            .primary()
                            .on_click(cx.listener(|this, _, _, cx| this.submit(cx))),
                    )
                    .child(
                        Button::new("cancel-service")
                            .label("Annuler")
                            .small()
                            .ghost()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.form = None;
                                cx.notify();
                            })),
                    ),
            )
            .into_any_element()
    }
}

impl Render for Services {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let model = self.model.read(cx);
        let (services, chosen) = (model.services.clone(), model.selected);
        let (error, connecting) = (model.error.clone(), model.connecting.is_some());
        let rows: Vec<AnyElement> = services
            .iter()
            .map(|service| self.render_row(service, cx))
            .collect();
        let selected = chosen.and_then(|id| services.iter().find(|s| s.id == id));
        let detail = match (&self.form, selected) {
            (Some(form), _) => self.render_form(form, cx),
            (None, Some(service)) => self.render_logs(service, cx),
            (None, None) => if connecting {
                crate::widgets::empty_state(
                    "refresh-cw",
                    "Connexion aux services…",
                    "Le gestionnaire de services démarre.",
                    cx,
                )
            } else {
                crate::widgets::empty_state(
                    "server",
                    "Aucun service",
                    "« Ajouter ce projet » en crée un : Kiln le lance, suit ses journaux et l'arrête proprement.",
                    cx,
                )
            }
            .into_any_element(),
        };
        v_flex()
            .size_full()
            .text_sm()
            .child(self.render_toolbar(cx))
            .children(error.map(|error| {
                div()
                    .px_3()
                    .text_xs()
                    .text_color(cx.theme().danger)
                    .child(error)
            }))
            .child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .child(
                        v_flex()
                            .id("service-list")
                            .w(px(340.))
                            .h_full()
                            .flex_shrink_0()
                            .overflow_y_scroll()
                            .p_1()
                            .border_r_1()
                            .border_color(cx.theme().border)
                            .children(rows),
                    )
                    .child(div().flex_1().min_w_0().h_full().child(detail)),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::Services;
    use crate::services_model;
    use gpui_kit::TestAppContext;
    use rsdev_core::services::{ConfigFile, Supervisor, suggest};

    #[gpui_kit::test]
    fn every_window_shows_the_same_services(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let dir = tempfile::tempdir().unwrap();
        let (first, _) = cx.add_window_view(Services::new);
        let (second, _) = cx.add_window_view(Services::new);
        let model = cx.update(services_model::shared);
        let mut supervisor = Supervisor::isolated(ConfigFile::in_dir(dir.path()));
        let mut draft = suggest(dir.path());
        draft.name = "api".into();
        draft.command = "true".into();
        let id = supervisor.save(None, draft).unwrap();
        model.update(cx, |model, cx| model.use_supervisor(supervisor, cx));
        cx.run_until_parked();
        for view in [first, second] {
            view.read_with(cx, |view, cx| {
                let model = view.model.read(cx);
                assert_eq!(model.services.len(), 1);
                assert_eq!(model.selected, Some(id));
            });
        }
    }
}

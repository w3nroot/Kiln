//! Les réglages : thème, taille du code, formatage et enregistrement automatiques.

use std::sync::atomic::Ordering;

use lsp_types::TextEdit;
use rsdev_core::lsp::edit;

use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::TabSize;
use rsdev_core::settings::{self, Category, Kind, Setting, Value};

use super::{viewers::Viewer, *};
use crate::{appearance, lsp::HINTS};

const DEFAULT_SIZE: f32 = 13.;
const SIZES: std::ops::RangeInclusive<f32> = 9.0..=32.0;

impl Workspace {
    /// Les réglages sont communs : un autre onglet ou une autre fenêtre a pu les changer.
    pub(super) fn sync_settings(&mut self) {
        let Some(store) = self.store.as_ref().filter(|s| s.is_file()) else {
            return;
        };
        let saved = State::load(store);
        settings::copy(&saved, &mut self.state);
    }

    pub(super) fn show_settings(&mut self, cx: &mut Context<Self>) {
        self.sync_settings();
        self.viewer = Some(Viewer::Settings);
        cx.notify();
    }

    pub(super) fn render_settings(&self, cx: &mut Context<Self>) -> AnyElement {
        let query = self.settings_search.read(cx).value().to_string();
        let searching = !query.trim().is_empty();
        let visible: Vec<(usize, &'static Setting)> = settings::all()
            .iter()
            .enumerate()
            .filter(|(_, s)| {
                if searching {
                    settings::matches(s, &query)
                } else {
                    s.category == self.settings_category
                }
            })
            .collect();
        let nav = v_flex()
            .w(px(180.))
            .flex_shrink_0()
            .gap_1()
            .children(Category::ALL.iter().map(|&category| {
                let count = settings::all()
                    .iter()
                    .filter(|s| s.category == category)
                    .count();
                let selected = !searching && self.settings_category == category;
                h_flex()
                    .id(("settings-category", category as usize))
                    .h(px(30.))
                    .px_3()
                    .gap_2()
                    .rounded_md()
                    .cursor_pointer()
                    .justify_between()
                    .text_sm()
                    .when(selected, |d| {
                        d.bg(cx.theme().list_active)
                            .text_color(cx.theme().foreground)
                            .font_weight(FontWeight::SEMIBOLD)
                    })
                    .when(!selected, |d| {
                        d.text_color(cx.theme().muted_foreground)
                            .hover(|d| d.bg(cx.theme().list_hover))
                    })
                    .child(category.label())
                    .child(div().text_xs().child(count.to_string()))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.settings_category = category;
                        this.settings_search
                            .update(cx, |search, cx| search.set_value("", window, cx));
                        cx.notify();
                    }))
            }))
            .child(
                div().pt_4().child(
                    Button::new("settings-reset")
                        .label("Rétablir par défaut")
                        .ghost()
                        .xsmall()
                        .on_click(
                            cx.listener(|this, _, window, cx| this.reset_settings(window, cx)),
                        ),
                ),
            );
        let rows: Vec<AnyElement> = visible
            .iter()
            .enumerate()
            .flat_map(|(position, &(ix, setting))| {
                let control = self.setting_control(ix, setting, cx);
                let group = settings::group(setting);
                let previous = position
                    .checked_sub(1)
                    .and_then(|p| settings::group(visible[p].1));
                let mut elements: Vec<AnyElement> = Vec::new();
                // Un intertitre par langage : les limites d'un même serveur se lisent ensemble.
                if let Some(group) = group.filter(|g| !searching && Some(*g) != previous) {
                    elements.push(
                        div()
                            .pt_5()
                            .pb_1()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(cx.theme().primary)
                            .child(group)
                            .into_any_element(),
                    );
                }
                let row = v_flex()
                    .py_3()
                    .gap_1()
                    .border_b_1()
                    .border_color(cx.theme().border)
                    .when(searching, |d| {
                        d.child(
                            div()
                                .text_xs()
                                .text_color(cx.theme().primary)
                                .child(match group {
                                    Some(group) => {
                                        format!("{} · {group}", setting.category.label())
                                    }
                                    None => setting.category.label().to_owned(),
                                }),
                        )
                    })
                    .child(
                        h_flex()
                            .gap_4()
                            .justify_between()
                            .child(
                                v_flex()
                                    .min_w_0()
                                    .child(
                                        div().font_weight(FontWeight::MEDIUM).child(setting.label),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(cx.theme().muted_foreground)
                                            .child(setting.help),
                                    ),
                            )
                            .child(control),
                    );
                elements.push(row.into_any_element());
                elements
            })
            .collect();
        let title = if searching {
            format!("{} résultat(s)", visible.len())
        } else {
            self.settings_category.label().to_owned()
        };
        v_flex()
            .size_full()
            .items_center()
            .pt_8()
            .px_6()
            .text_sm()
            .child(
                v_flex()
                    .w_full()
                    .max_w(px(900.))
                    .h_full()
                    .gap_4()
                    .child(
                        h_flex()
                            .justify_between()
                            .child(
                                div()
                                    .text_xl()
                                    .font_weight(FontWeight::BOLD)
                                    .child("Réglages"),
                            )
                            .child(
                                h_flex()
                                    .gap_2()
                                    .child(
                                        div().w(px(260.)).child(Input::new(&self.settings_search)),
                                    )
                                    .child(
                                        Button::new("close-settings")
                                            .label("Fermer")
                                            .ghost()
                                            .xsmall()
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.close_viewer(window, cx)
                                            })),
                                    ),
                            ),
                    )
                    .child(
                        h_flex()
                            .flex_1()
                            .min_h_0()
                            .gap_6()
                            .items_start()
                            .child(nav)
                            .child(
                                v_flex()
                                    .id("settings-list")
                                    .flex_1()
                                    .min_w_0()
                                    .h_full()
                                    .overflow_y_scroll()
                                    .child(
                                        div()
                                            .pb_2()
                                            .text_lg()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .child(title),
                                    )
                                    .children(rows)
                                    .when(visible.is_empty(), |d| {
                                        d.child(
                                            div()
                                                .py_6()
                                                .text_color(cx.theme().muted_foreground)
                                                .child("Aucun réglage ne correspond."),
                                        )
                                    }),
                            ),
                    ),
            )
            .into_any_element()
    }

    /// Le contrôle d'un réglage : une case, des choix ou un nombre à régler par − et +.
    fn setting_control(
        &self,
        ix: usize,
        setting: &'static Setting,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = setting.id;
        let current = settings::get(&self.state, id);
        match (setting.kind, current) {
            (Kind::Toggle, Some(Value::Bool(on))) => Checkbox::new(("setting-toggle", ix))
                .checked(on)
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.change_setting(id, Value::Bool(!on), window, cx)
                }))
                .into_any_element(),
            (Kind::Choice(options), Some(Value::Text(chosen))) => h_flex()
                .p_0p5()
                .gap_0p5()
                .rounded(px(8.))
                .border_1()
                .border_color(cx.theme().border)
                .bg(cx.theme().sidebar)
                .children(options.iter().enumerate().map(|(n, &(value, label))| {
                    let selected = chosen == value;
                    div()
                        .id(("setting-choice", ix * 16 + n))
                        .px_3()
                        .py_1()
                        .rounded(px(6.))
                        .cursor_pointer()
                        .text_xs()
                        .when(selected, |d| {
                            d.bg(cx.theme().primary)
                                .text_color(cx.theme().primary_foreground)
                                .font_weight(FontWeight::SEMIBOLD)
                        })
                        .when(!selected, |d| {
                            d.text_color(cx.theme().muted_foreground).hover(|d| {
                                d.bg(cx.theme().list_hover)
                                    .text_color(cx.theme().foreground)
                            })
                        })
                        .child(label)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.change_setting(id, Value::Text(value.to_owned()), window, cx)
                        }))
                }))
                .into_any_element(),
            (
                Kind::Number {
                    min,
                    max,
                    step,
                    unit,
                },
                Some(Value::Number(n)),
            ) => {
                let to = move |delta: i64| (n + delta).clamp(min, max);
                let key = |name: &'static str, label: &'static str, cx: &App| {
                    div()
                        .id((name, ix))
                        .size(px(28.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .text_color(cx.theme().muted_foreground)
                        .hover(|d| {
                            d.bg(cx.theme().list_hover)
                                .text_color(cx.theme().foreground)
                        })
                        .child(label)
                };
                h_flex()
                    .h(px(28.))
                    .items_center()
                    .overflow_hidden()
                    .rounded(px(8.))
                    .border_1()
                    .border_color(cx.theme().border)
                    .bg(cx.theme().sidebar)
                    .child(key("setting-minus", "−", cx).on_click(cx.listener(
                        move |this, _, window, cx| {
                            this.change_setting(id, Value::Number(to(-step)), window, cx)
                        },
                    )))
                    .child(
                        div()
                            .min_w(px(64.))
                            .text_center()
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD)
                            // Un minimum de 0 veut dire « laisser l'effort décider ».
                            .child(if n == 0 && min == 0 {
                                "Auto".to_owned()
                            } else {
                                format!("{n} {unit}")
                            }),
                    )
                    .child(key("setting-plus", "+", cx).on_click(cx.listener(
                        move |this, _, window, cx| {
                            this.change_setting(id, Value::Number(to(step)), window, cx)
                        },
                    )))
                    .into_any_element()
            }
            _ => div().into_any_element(),
        }
    }

    /// Règle un réglage, l'enregistre et l'applique tout de suite.
    pub(super) fn change_setting(
        &mut self,
        id: &'static str,
        value: Value,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.sync_settings();
        if let Err(error) = settings::set(&mut self.state, id, value) {
            return self.report(error, cx);
        }
        self.save_settings(|_| {}, cx);
        self.apply_setting(id, window, cx);
        cx.notify();
    }

    fn apply_setting(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        match id {
            "theme" | "code_font" | "code_size" | "ui_size" => self.apply_theme(window, cx),
            "hints" => self.apply_hints(cx),
            "tab_size" | "hard_tabs" | "soft_wrap" | "line_numbers" | "indent_guides"
            | "folding" | "whitespace" => self.apply_editor_options(window, cx),
            "lint" => self.apply_lint(cx),
            "security_marks" => self.refresh_security_marks(cx),
            _ => {}
        }
    }

    /// Thème (ou celui du système), polices et tailles.
    pub(super) fn apply_theme(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let dark = if self.state.follow_system {
            matches!(
                window.appearance(),
                WindowAppearance::Dark | WindowAppearance::VibrantDark
            )
        } else {
            !self.state.light
        };
        appearance::set_dark(dark, cx);
        appearance::set_code_font(self.state.font_family.as_deref(), cx);
        appearance::set_ui_size(self.state.ui_font_size, cx);
        appearance::set_code_size(self.state.font_size, cx);
    }

    fn apply_hints(&mut self, cx: &mut Context<Self>) {
        HINTS.store(!self.state.hide_hints, Ordering::Relaxed);
        let names: Vec<&str> = self.servers.keys().copied().collect();
        for name in names {
            self.refresh_hints(name, cx);
        }
    }

    fn apply_lint(&mut self, cx: &mut Context<Self>) {
        if self.state.lint {
            let paths: Vec<PathBuf> = self
                .tabs
                .iter()
                .map(|t| t.document.path().to_path_buf())
                .collect();
            for path in paths {
                self.lint_file(path, cx);
            }
        } else {
            self.lint.clear();
            self.refresh_security_marks(cx);
        }
    }

    /// L'indentation choisie, pour les éditeurs et pour le formatage du serveur de langage.
    pub(super) fn tab_size(&self) -> TabSize {
        TabSize {
            tab_size: self.state.tab_size,
            hard_tabs: self.state.hard_tabs,
        }
    }

    /// Applique aux éditeurs déjà ouverts ce qui se règle à chaud.
    pub(super) fn apply_editor_options(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let state = self.state.clone();
        let tab = self.tab_size();
        for tab_state in &self.tabs {
            tab_state.editor.update(cx, |editor, cx| {
                editor.set_soft_wrap(state.soft_wrap, window, cx);
                editor.set_line_number(state.line_numbers, window, cx);
                editor.set_indent_guides(state.indent_guides, window, cx);
                editor.set_folding(state.folding, window, cx);
                editor.set_show_whitespaces(state.show_whitespace, window, cx);
                editor.set_tab_size(tab, cx);
            });
        }
    }

    /// Remet les réglages à leur valeur d'origine, sans toucher aux projets ni aux onglets.
    pub(super) fn reset_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        settings::reset(&mut self.state);
        self.save_settings(|_| {}, cx);
        self.apply_theme(window, cx);
        self.apply_hints(cx);
        self.apply_editor_options(window, cx);
        self.apply_lint(cx);
        self.report("Réglages remis à leur valeur d'origine", cx);
        cx.notify();
    }

    fn save_settings(&mut self, change: impl FnOnce(&mut State), cx: &mut Context<Self>) {
        change(&mut self.state);
        let Some(store) = &self.store else { return };
        // Relire d'abord : une autre fenêtre a pu écrire depuis.
        let mut saved = State::load(store);
        settings::copy(&self.state, &mut saved);
        if let Err(error) = saved.save(store) {
            self.report(format!("Réglages non enregistrés : {error}"), cx);
        }
    }

    /// Grossit ou réduit le code de `steps` points ; `None` revient à la taille d'origine.
    pub(super) fn zoom(&mut self, steps: Option<f32>, cx: &mut Context<Self>) {
        let size = steps.map_or(DEFAULT_SIZE, |steps| {
            let current = f32::from(cx.theme().mono_font_size);
            (current + steps).clamp(*SIZES.start(), *SIZES.end())
        });
        appearance::set_code_size(Some(size), cx);
        self.report(format!("Taille du code : {size}"), cx);
        self.save_settings(|state| state.font_size = steps.map(|_| size), cx);
    }

    pub(super) fn set_light(&mut self, light: bool, cx: &mut Context<Self>) {
        appearance::set_dark(!light, cx);
        appearance::set_code_size(self.state.font_size, cx);
        self.save_settings(
            |state| {
                state.light = light;
                state.follow_system = false;
            },
            cx,
        );
    }

    pub(super) fn toggle_format_on_save(&mut self, cx: &mut Context<Self>) {
        self.sync_settings();
        let on = !self.state.format_on_save;
        self.save_settings(|state| state.format_on_save = on, cx);
        self.report(
            if on {
                "Formatage à l'enregistrement : activé"
            } else {
                "Formatage à l'enregistrement : désactivé"
            },
            cx,
        );
    }

    pub(super) fn toggle_fix_on_save(&mut self, cx: &mut Context<Self>) {
        self.sync_settings();
        let on = !self.state.fix_on_save;
        self.save_settings(|state| state.fix_on_save = on, cx);
        self.report(
            if on {
                "Corrections à l'enregistrement : activées"
            } else {
                "Corrections à l'enregistrement : désactivées"
            },
            cx,
        );
    }

    pub(super) fn toggle_lint(&mut self, cx: &mut Context<Self>) {
        self.sync_settings();
        let on = !self.state.lint;
        self.save_settings(|state| state.lint = on, cx);
        if on {
            let paths: Vec<PathBuf> = self
                .tabs
                .iter()
                .map(|t| t.document.path().to_path_buf())
                .collect();
            for path in paths {
                self.lint_file(path, cx);
            }
        } else {
            self.lint.clear();
            self.refresh_security_marks(cx);
        }
        self.report(
            if on {
                "Analyse du linter : activée"
            } else {
                "Analyse du linter : désactivée"
            },
            cx,
        );
    }

    pub(super) fn toggle_autosave(&mut self, cx: &mut Context<Self>) {
        self.sync_settings();
        let on = !self.state.autosave;
        self.save_settings(|state| state.autosave = on, cx);
        self.report(
            if on {
                "Enregistrement automatique : activé"
            } else {
                "Enregistrement automatique : désactivé"
            },
            cx,
        );
    }

    pub(super) fn toggle_hints(&mut self, cx: &mut Context<Self>) {
        self.sync_settings();
        let hide = !self.state.hide_hints;
        self.save_settings(|state| state.hide_hints = hide, cx);
        HINTS.store(!hide, Ordering::Relaxed);
        let names: Vec<&str> = self.servers.keys().copied().collect();
        for name in names {
            self.refresh_hints(name, cx);
        }
        cx.notify();
    }

    /// Reformate un fichier qui vient d'être enregistré, puis l'enregistre de nouveau.
    ///
    /// Si la saisie a repris pendant que le serveur travaillait, on ne touche à rien.
    pub(super) fn format_saved(
        &mut self,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.sync_settings();
        if !self.state.format_on_save && !self.state.fix_on_save {
            return;
        }
        self.quality_on_save(&path, window, cx);
        if !self.state.format_on_save || self.external_formatter(&path) {
            return;
        }
        let Some(server) = self.server_for(&path).filter(|s| s.ready) else {
            return;
        };
        let version = server.version;
        let response = server.client.request(
            "textDocument/formatting",
            json!({"textDocument": {"uri": uri::from_path(&path)},
                "options": {"tabSize": self.state.tab_size, "insertSpaces": !self.state.hard_tabs}}),
        );
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(value)) = response.await else {
                return;
            };
            let Ok(Some(edits)) = serde_json::from_value::<Option<Vec<TextEdit>>>(value) else {
                return;
            };
            this.update_in(cx, |this, window, cx| {
                let Some(server) = this.server_for(&path).filter(|s| s.version == version) else {
                    return;
                };
                let encoding = server.encoding;
                let Some(ix) = this.tabs.iter().position(|t| t.document.path() == path) else {
                    return;
                };
                if this.tabs[ix].modified || edits.is_empty() {
                    return;
                }
                let editor = this.tabs[ix].editor.clone();
                let text = editor.read(cx).value();
                let Ok(formatted) = edit::apply(&text, &edits, encoding) else {
                    return;
                };
                editor.update(cx, |editor, cx| {
                    let cursor = editor.cursor_position();
                    editor.set_selected_range(0..editor.text().len(), cx);
                    editor.replace(formatted.clone(), window, cx);
                    editor.set_cursor_position(cursor, window, cx);
                });
                match this.tabs[ix].document.save(&formatted, false) {
                    Ok(()) => {
                        this.tabs[ix].modified = false;
                        this.keep_version(&path, &formatted, cx);
                        this.sync_changed(&path, &formatted);
                        this.sync_saved(&path);
                        this.remote_push_saved(&path, cx);
                        this.plugin_hooks(&path, window, cx);
                        this.refresh_git(cx);
                        this.load_blame(path.clone(), cx);
                        this.report(format!("{} reformaté et enregistré", path.display()), cx);
                    }
                    Err(error) => this.report(format!("Échec de l'enregistrement : {error}"), cx),
                }
            })
            .ok();
        })
        .detach();
    }
}

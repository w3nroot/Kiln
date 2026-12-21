//! La fenêtre « Outils des langages » : ce qui est installé sur ce Mac, ce qui manque, et le bouton qui l'installe
//! dans un terminal. S'ouvre d'elle-même au premier lancement quand il manque quelque chose.

use std::collections::BTreeSet;

use gpui_kit::component::{Disableable as _, checkbox::Checkbox};
use rsdev_core::toolchain::{self, Tool};

use super::*;
use crate::appearance::icon;
use crate::terminal::TerminalView;

pub(super) struct ToolsScreen {
    /// `None` tant que la recherche tourne.
    status: Option<Vec<(&'static Tool, bool)>>,
    checked: BTreeSet<&'static str>,
    _load: Task<()>,
}

impl Workspace {
    /// Ce qui se fait une fois l'application ouverte par une personne (jamais dans les essais).
    pub(crate) fn started(&mut self, cx: &mut Context<Self>) {
        let new_tool = toolchain::TOOLS
            .iter()
            .any(|t| !self.state.tools_offered.contains(t.id));
        if self.store.is_some() && new_tool {
            self.offer_tools(cx);
        }
        self.check_update_quietly(cx);
    }

    pub(super) fn show_tools(&mut self, cx: &mut Context<Self>) {
        self.mark_tools_offered();
        let load = self.load_tools(true, cx);
        self.tools = Some(ToolsScreen {
            status: None,
            checked: BTreeSet::new(),
            _load: load,
        });
        cx.notify();
    }

    fn mark_tools_offered(&mut self) {
        self.state
            .tools_offered
            .extend(toolchain::TOOLS.iter().map(|t| t.id.to_owned()));
    }

    /// Au premier lancement, et quand Kiln se met à demander un nouvel outil : montrer la fenêtre s'il en manque un.
    pub(super) fn offer_tools(&mut self, cx: &mut Context<Self>) {
        let found = cx.background_spawn(async { toolchain::status() });
        cx.spawn(async move |this, cx| {
            let found = found.await;
            this.update(cx, |this, cx| {
                if found.iter().any(|(_, there)| !there) {
                    this.show_tools(cx);
                } else {
                    this.mark_tools_offered();
                }
                this.persist(cx);
            })
            .ok();
        })
        .detach();
    }

    fn load_tools(&mut self, check_missing: bool, cx: &mut Context<Self>) -> Task<()> {
        let found = cx.background_spawn(async { toolchain::status() });
        cx.spawn(async move |this, cx| {
            let found = found.await;
            this.update(cx, |this, cx| {
                if let Some(screen) = &mut this.tools {
                    if check_missing {
                        screen.checked = found
                            .iter()
                            .filter(|(_, there)| !there)
                            .map(|(t, _)| t.id)
                            .collect();
                    }
                    screen.status = Some(found);
                    cx.notify();
                }
            })
            .ok();
        })
    }

    /// Installe la sélection et ses prérequis, dans un terminal où l'on voit tout.
    fn install_tools(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(screen) = &self.tools else { return };
        let Some(status) = &screen.status else { return };
        let wanted: Vec<&str> = screen.checked.iter().copied().collect();
        let present = |id: &str| status.iter().any(|(t, there)| t.id == id && *there);
        let plan = toolchain::plan(&wanted, &present);
        if plan.is_empty() {
            return;
        }
        let path = match toolchain::write_script(&plan) {
            Ok(path) => path,
            Err(error) => return self.report(format!("Installation : {error}"), cx),
        };
        let dir = self
            .root
            .clone()
            .or_else(|| std::env::var_os("HOME").map(PathBuf::from))
            .unwrap_or_else(std::env::temp_dir);
        let (shell, args) = toolchain::runner(&path);
        match TerminalView::spawn_program(&dir, &shell, args) {
            Ok(spawned) => {
                self.terminals
                    .push(cx.new(|cx| TerminalView::new(spawned, cx)));
                self.panel = Some(Panel::Terminal);
                self.select_terminal(self.terminals.len() - 1, window, cx);
                self.tools = None;
                self.report(
                    "Installation en cours dans le terminal ; rouvrez ensuite les fichiers concernés",
                    cx,
                );
            }
            Err(error) => self.report(format!("Terminal impossible : {error}"), cx),
        }
    }

    pub(super) fn render_tools(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let screen = self.tools.as_ref()?;
        let muted = cx.theme().muted_foreground;
        let mut list = v_flex().gap_1();
        let mut missing = 0;
        match &screen.status {
            None => {
                list = list.child(
                    div()
                        .py_6()
                        .text_sm()
                        .text_color(muted)
                        .child("Recherche des outils installés…"),
                );
            }
            Some(status) => {
                for (ix, (tool, there)) in status.iter().enumerate() {
                    let (id, there) = (tool.id, *there);
                    if !there {
                        missing += 1;
                    }
                    let checked = screen.checked.contains(id);
                    list = list.child(
                        h_flex()
                            .gap_2()
                            .items_center()
                            .text_sm()
                            .child(if there {
                                div()
                                    .w(px(16.))
                                    .child(icon("check").text_color(cx.theme().success))
                                    .into_any_element()
                            } else {
                                Checkbox::new(("tool", ix))
                                    .checked(checked)
                                    .on_click(cx.listener(move |this, on: &bool, _, cx| {
                                        if let Some(screen) = &mut this.tools {
                                            if *on {
                                                screen.checked.insert(id);
                                            } else {
                                                screen.checked.remove(id);
                                            }
                                            cx.notify();
                                        }
                                    }))
                                    .into_any_element()
                            })
                            .child(div().w(px(240.)).flex_shrink_0().child(tool.label))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_xs()
                                    .text_color(muted)
                                    .child(tool.purpose),
                            ),
                    );
                }
            }
        }
        let summary = match &screen.status {
            None => String::new(),
            Some(_) if missing == 0 => "Tout ce que Kiln utilise est installé.".into(),
            Some(_) => format!("{missing} outil(s) manquant(s)."),
        };
        let count = screen.checked.len();
        let card = v_flex()
            .id("tools-card")
            .w(px(720.))
            .max_h(px(660.))
            .p_5()
            .gap_2()
            .rounded(px(14.))
            .bg(cx.theme().popover)
            .border_1()
            .border_color(cx.theme().border)
            .shadow_lg()
            .child(
                div()
                    .text_lg()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Outils des langages"),
            )
            .child(div().text_sm().text_color(muted).child(summary))
            .child(
                div()
                    .id("tools-list")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .child(list),
            )
            .child(div().text_xs().text_color(muted).child(
                "Les commandes s'exécutent dans un terminal de Kiln ; rien ne s'installe sans votre clic.",
            ))
            .child(
                h_flex()
                    .gap_2()
                    .justify_end()
                    .child(
                        Button::new("tools-close")
                            .label("Fermer")
                            .ghost()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.tools = None;
                                cx.notify();
                            })),
                    )
                    .child(Button::new("tools-again").label("Vérifier à nouveau").on_click(
                        cx.listener(|this, _, _, cx| this.show_tools(cx)),
                    ))
                    .child(
                        Button::new("tools-install")
                            .label(format!("Installer ({count})"))
                            .primary()
                            .disabled(count == 0)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.install_tools(window, cx)
                            })),
                    ),
            );
        Some(
            div()
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .bg(cx.theme().background.opacity(0.7))
                .occlude()
                .child(card)
                .into_any_element(),
        )
    }
}

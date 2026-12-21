//! L'habillage de la fenêtre : barre de titre, barres d'outils, onglets et barre d'état.

use gpui_kit::component::{
    Selectable as _, menu::ContextMenuExt as _, text::TextView, tooltip::Tooltip,
};

use super::templates;
use super::*;
use crate::appearance::{file_icon, icon};

fn tool(id: &'static str, glyph: &str, tip: &'static str) -> Button {
    Button::new(id)
        .icon(icon(glyph))
        .ghost()
        .small()
        .tooltip(crate::appearance::keys(tip))
}

impl Workspace {
    /// Les éléments cliquables de la barre sont opaques (`occlude`) : sous Windows, toute la barre est une zone « déplacer la
    /// fenêtre » pour le système, qui prend les clics (et agrandit la fenêtre au double clic) sauf là où un élément la masque.
    fn render_title(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let project = self.render_project_chip(cx);
        let branch = (!self.git.branch.is_empty()).then(|| {
            h_flex()
                .id("branch-chip")
                .occlude()
                .gap_1()
                .px_2()
                .py_0p5()
                .rounded_md()
                .text_sm()
                .hover(|d| d.bg(cx.theme().accent))
                .child(icon("git-branch").small())
                .child(self.git.branch.clone())
                .when(self.git.ahead > 0, |d| {
                    d.child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().success)
                            .child(format!("↑{}", self.git.ahead)),
                    )
                })
                .when(self.git.behind > 0, |d| {
                    d.child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().warning)
                            .child(format!("↓{}", self.git.behind)),
                    )
                })
                .child(icon("chevron-down").xsmall())
                .on_click(cx.listener(|this, _, window, cx| this.choose_branch(window, cx)))
        });
        let right = h_flex()
            .occlude()
            .gap_1()
            .pr_2()
            .child(
                tool("run", "play", "Lancer (⌘R)")
                    .text_color(cx.theme().success)
                    .on_click(cx.listener(|this, _, _, cx| this.run_named(None, cx))),
            )
            .child(
                tool("debug", "bug", "Déboguer (⇧⌘D)")
                    .text_color(cx.theme().success)
                    .on_click(cx.listener(|this, _, window, cx| this.start_debugging(window, cx))),
            )
            .child(
                tool("theme", "sun-moon", "Thème clair ou sombre")
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_theme(cx))),
            );
        // Le champ de recherche au centre : le chemin le plus court vers toute action.
        let search = h_flex()
            .id("title-search")
            .occlude()
            .w(px(360.))
            .min_w_0()
            .h(px(26.))
            .px_3()
            .gap_2()
            .items_center()
            .rounded(px(8.))
            .border_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().sidebar)
            .cursor_pointer()
            .text_sm()
            .text_color(cx.theme().muted_foreground)
            .hover(|d| d.border_color(cx.theme().primary))
            .child(icon("search").small())
            .child(div().flex_1().child("Chercher partout"))
            .child(div().text_xs().child(crate::appearance::keys("⇧⌘A")))
            .on_click(cx.listener(|this, _, window, cx| this.open_commands(window, cx)));
        TitleBar::new().child(
            h_flex()
                .w_full()
                .gap_2()
                .child(
                    h_flex()
                        // Deux côtés de même largeur (flex_1, base nulle) : la recherche, entre eux, reste au centre de la barre,
                        // quelle que soit la largeur des menus à gauche et des boutons à droite.
                        .flex_1()
                        .min_w_0()
                        .overflow_hidden()
                        // Sous Windows, les boutons de la fenêtre (3 × 35 px) sont hors de cette zone : la gauche prend leur largeur
                        // moins l'écart, pour que la recherche soit au milieu de la fenêtre, pas de la zone.
                        .when(cfg!(target_os = "windows"), |d| d.pr(px(3. * 35. - 8.)))
                        .gap_2()
                        .children(
                            self.menu_bar
                                .clone()
                                .map(|menu| div().occlude().child(menu)),
                        )
                        .child(project)
                        .children(branch),
                )
                .child(search)
                .child(h_flex().flex_1().justify_end().child(right)),
        )
    }

    /// Le projet affiché, dans la barre de titre : un clic ouvre un autre dossier.
    fn render_project_chip(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let tab = ProjectTab::new(self.root.as_deref());
        let (name, initials) = match self.root {
            Some(_) => (tab.name.clone(), tab.initials()),
            None => ("Kiln".into(), "K".to_owned()),
        };
        h_flex()
            .id("project-chip")
            .occlude()
            .gap_2()
            .px_2()
            .py_0p5()
            .rounded_md()
            .hover(|d| d.bg(cx.theme().accent))
            .child(
                h_flex()
                    .size(px(20.))
                    .justify_center()
                    .rounded_md()
                    .bg(tab.color())
                    .text_color(white())
                    .text_size(px(10.))
                    .font_weight(FontWeight::BOLD)
                    .child(initials),
            )
            .child(
                div()
                    .text_sm()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(name),
            )
            .child(icon("chevron-down").xsmall())
            .on_click(cx.listener(|this, _, window, cx| this.open_folder(&OpenFolder, window, cx)))
    }

    /// Les onglets de projet, comme ceux de WebStorm sur macOS : une barre sous le titre, des
    /// onglets de même largeur, le nom au centre et la croix à gauche au survol.
    fn render_projects(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let (tabs, active) = &self.projects;
        let (tabs, active) = (tabs.clone(), *active);
        if tabs.len() < 2 {
            return None;
        }
        let bar = h_flex()
            .flex_shrink_0()
            .w_full()
            .h(px(30.))
            .bg(cx.theme().title_bar)
            .border_b_1()
            .border_color(cx.theme().border)
            .children(tabs.into_iter().enumerate().map(|(ix, tab)| {
                let current = ix == active;
                let path = tab.path.clone();
                let close = Button::new(("close-project", ix))
                    .icon(IconName::Close)
                    .ghost()
                    .xsmall()
                    .on_click(cx.listener(move |_, _, _, cx| {
                        cx.stop_propagation();
                        cx.emit(WorkspaceEvent::Close(ix));
                    }));
                h_flex()
                    .id(("project", ix))
                    .group("project")
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .px_1()
                    .gap_1()
                    .border_r_1()
                    .border_color(cx.theme().border)
                    .text_xs()
                    .when(current, |d| d.bg(cx.theme().accent))
                    .when(!current, |d| {
                        d.text_color(cx.theme().muted_foreground)
                            .hover(|d| d.bg(cx.theme().accent.opacity(0.5)))
                    })
                    .child(
                        div()
                            .w(px(22.))
                            .flex_shrink_0()
                            .invisible()
                            .group_hover("project", |d| d.visible())
                            .child(close),
                    )
                    .child(
                        h_flex()
                            .flex_1()
                            .min_w_0()
                            .justify_center()
                            .child(div().truncate().child(tab.name)),
                    )
                    // Le pendant de la croix, pour que le nom reste au centre.
                    .child(div().w(px(22.)).flex_shrink_0())
                    .on_mouse_down(
                        MouseButton::Middle,
                        cx.listener(move |_, _, _, cx| cx.emit(WorkspaceEvent::Close(ix))),
                    )
                    .tooltip(move |window, cx| Tooltip::new(path.clone()).build(window, cx))
                    .on_click(cx.listener(move |_, _, _, cx| cx.emit(WorkspaceEvent::Activate(ix))))
            }))
            .child(
                div().flex_shrink_0().px_1().child(
                    tool("add-project", "plus", "Ouvrir un projet dans un onglet")
                        .on_click(cx.listener(|this, _, window, cx| this.add_project(window, cx))),
                ),
            );
        Some(bar)
    }

    /// Les boutons verticaux qui ouvrent les fenêtres d'outils.
    fn render_stripe(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let panel = self.panel;
        let problems = self.problem_count();
        v_flex()
            .h_full()
            .w(px(40.))
            .flex_shrink_0()
            .items_center()
            .justify_between()
            .py_2()
            .child(
                v_flex()
                    .gap_1()
                    .child(
                        tool("stripe-project", "folder", "Projet (⌘1)")
                            .selected(self.sidebar && self.commit.is_none())
                            .on_click(cx.listener(|this, _, _, cx| this.toggle_sidebar(cx))),
                    )
                    .child(
                        tool("stripe-commit", "git-commit-horizontal", "Commit (⌘K)")
                            .selected(self.commit.is_some())
                            .on_click(
                                cx.listener(|this, _, window, cx| this.toggle_commit(window, cx)),
                            ),
                    )
                    .child(
                        tool(
                            "stripe-search",
                            "text-search",
                            "Chercher dans le projet (⇧⌘F)",
                        )
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.open_palette(Mode::Text, window, cx)
                        })),
                    ),
            )
            .child(
                v_flex()
                    .gap_1()
                    .child(
                        tool("stripe-run", "circle-play", "Exécution (⌘J)")
                            .selected(panel == Some(Panel::Output))
                            .on_click(
                                cx.listener(|this, _, _, cx| this.toggle_panel(Panel::Output, cx)),
                            ),
                    )
                    .child(
                        tool("stripe-repositories", "git-fork", "Dépôts (⌘9)")
                            .selected(panel == Some(Panel::Repositories))
                            .on_click(cx.listener(|this, _, _, cx| this.show_repositories(cx))),
                    )
                    .child(
                        tool("stripe-docker", "container", "Docker")
                            .selected(panel == Some(Panel::Docker))
                            .on_click(cx.listener(|this, _, _, cx| this.show_docker(cx))),
                    )
                    .child(
                        tool(
                            "stripe-github",
                            "git-pull-request",
                            "Pull requests et issues GitHub",
                        )
                        .selected(panel == Some(Panel::Github))
                        .on_click(cx.listener(|this, _, _, cx| this.show_github(cx))),
                    )
                    .child(
                        tool("stripe-kube", "ship-wheel", "Pods Kubernetes")
                            .selected(panel == Some(Panel::Kube))
                            .on_click(cx.listener(|this, _, _, cx| this.show_kube(cx))),
                    )
                    .child(
                        tool("stripe-services", "server", "Services (⌘8)")
                            .selected(panel == Some(Panel::Services))
                            .on_click(
                                cx.listener(|this, _, _, cx| {
                                    this.toggle_panel(Panel::Services, cx)
                                }),
                            ),
                    )
                    .child(
                        tool("stripe-tests", "flask-conical", "Tests (⌃R les lance)")
                            .selected(panel == Some(Panel::Tests))
                            .on_click(
                                cx.listener(|this, _, _, cx| this.toggle_panel(Panel::Tests, cx)),
                            ),
                    )
                    .child(
                        tool("stripe-quality", "wand-sparkles", "Qualité")
                            .selected(panel == Some(Panel::Quality))
                            .on_click(
                                cx.listener(|this, _, _, cx| this.toggle_panel(Panel::Quality, cx)),
                            ),
                    )
                    .child(
                        tool("stripe-security", "shield-lock", "Sécurité")
                            .selected(panel == Some(Panel::Security))
                            .on_click(
                                cx.listener(|this, _, _, cx| {
                                    this.toggle_panel(Panel::Security, cx)
                                }),
                            ),
                    )
                    .child(
                        tool("stripe-debug", "bug-play", "Débogueur")
                            .selected(panel == Some(Panel::Debug))
                            .on_click(
                                cx.listener(|this, _, _, cx| this.toggle_panel(Panel::Debug, cx)),
                            ),
                    )
                    .child(
                        div()
                            .relative()
                            .child(
                                tool("stripe-problems", "circle-alert", "Problèmes (⌘6)")
                                    .selected(panel == Some(Panel::Problems))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.toggle_panel(Panel::Problems, cx)
                                    })),
                            )
                            .when(problems > 0, |d| {
                                d.child(
                                    div()
                                        .absolute()
                                        .top_0()
                                        .right_0()
                                        .size(px(7.))
                                        .rounded_full()
                                        .bg(cx.theme().danger),
                                )
                            }),
                    )
                    .child(
                        tool("stripe-terminal", "square-terminal", "Terminal (⌃`)")
                            .selected(panel == Some(Panel::Terminal))
                            .on_click(
                                cx.listener(|this, _, window, cx| this.toggle_terminal(window, cx)),
                            ),
                    ),
            )
    }

    fn render_header(title: impl Into<SharedString>, cx: &App) -> Div {
        let title: SharedString = title.into();
        let glyph = match title.as_ref() {
            "Projet" => "folder",
            "Exécution" => "play",
            "Tests" => "flask-conical",
            "Sécurité" => "shield-check",
            "Qualité" => "wand-sparkles",
            "Remplacer" => "replace",
            "Docker" => "container",
            "GitHub" => "git-pull-request",
            "Kubernetes" => "ship-wheel",
            "Dépôts" => "git-branch",
            "Services" => "server",
            "Terminal" => "terminal",
            "Problèmes" => "circle-alert",
            "Débogueur" => "bug",
            _ => "panel-bottom",
        };
        h_flex()
            .flex_shrink_0()
            .h(px(34.))
            .px_3()
            .gap_2()
            .items_center()
            .justify_between()
            .bg(cx.theme().tab_bar)
            .child(
                h_flex()
                    .gap_2()
                    .items_center()
                    .child(icon(glyph).small().text_color(cx.theme().primary))
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(cx.theme().foreground)
                            .child(title),
                    ),
            )
    }

    fn render_project(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let actions =
            h_flex()
                .gap_0p5()
                .child(
                    tool("new-file", "file-plus", "Nouveau fichier (⌘N)").on_click(
                        cx.listener(|this, _, window, cx| this.ask_path(Mode::NewFile, window, cx)),
                    ),
                )
                .child(tool("reload", "refresh-cw", "Relire le disque").on_click(
                    cx.listener(|this, _, window, cx| this.refresh_from_disk(window, cx)),
                ))
                .child(
                    tool("collapse", "chevrons-down-up", "Tout replier")
                        .on_click(cx.listener(|this, _, _, cx| this.collapse_all(cx))),
                );
        v_flex()
            .size_full()
            .bg(cx.theme().sidebar)
            .child(Self::render_header("Projet", cx).child(actions))
            .child(div().flex_1().min_h_0().px_1().child(self.render_tree(cx)))
    }

    fn render_tree(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let workspace = cx.weak_entity();
        let git = self.git.clone();
        let stack = self.stack.clone();
        tree(&self.tree, move |ix, entry, _, _, cx| {
            let path = PathBuf::from(entry.item().id.to_string());
            let label = entry.item().label.clone();
            let glyph = match (entry.is_folder(), entry.is_expanded()) {
                (true, true) => icon("folder-open").text_color(cx.theme().muted_foreground),
                (true, false) => icon("folder").text_color(cx.theme().muted_foreground),
                _ => file_icon(&label, cx),
            };
            let chevron = entry.is_folder().then(|| {
                icon(if entry.is_expanded() {
                    "chevron-down"
                } else {
                    "chevron-right"
                })
                .xsmall()
                .text_color(cx.theme().muted_foreground)
            });
            let color = git.changes.get(&path).map(|change| match change {
                git::Change::Modified => cx.theme().blue,
                git::Change::New => cx.theme().success,
                git::Change::Conflict => cx.theme().danger,
            });
            let folder = entry.is_folder();
            // Un dossier qui est un module porte le nom de sa technologie.
            let tech = folder
                .then(|| stack.module_at(&path))
                .flatten()
                .and_then(|m| m.techs.iter().next())
                .map(|t| t.label());
            let (stack, menu_workspace) = (stack.clone(), workspace.clone());
            // Le dossier où « Nouveau » écrira : lui-même, ou celui du fichier.
            let menu_dir = if folder {
                path.clone()
            } else {
                path.parent()
                    .map_or_else(|| path.clone(), Path::to_path_buf)
            };
            let workspace = workspace.clone();
            let testable = !folder && rsdev_core::scaffold::testable(&path);
            let (menu_target, target) = (workspace.clone(), path.clone());
            ListItem::new(ix)
                .rounded_md()
                .pl(px(4. + 14. * entry.depth() as f32))
                .child(
                    h_flex()
                        .id(("row", ix))
                        .w_full()
                        .gap_1p5()
                        .text_sm()
                        .child(div().w(px(14.)).children(chevron))
                        .child(glyph)
                        .child(
                            div()
                                .when_some(color, |d, color| d.text_color(color))
                                .child(label),
                        )
                        .children(tech.map(|tech| {
                            div()
                                .px_1p5()
                                .rounded_sm()
                                .bg(cx.theme().muted)
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child(tech)
                        }))
                        .on_mouse_down(MouseButton::Right, move |_, _, cx| {
                            menu_target
                                .update(cx, |this, _| this.target = Some(target.clone()))
                                .ok();
                        })
                        .context_menu(move |menu, window, cx| {
                            let (stack, workspace, dir) =
                                (stack.clone(), menu_workspace.clone(), menu_dir.clone());
                            menu.submenu("Nouveau", window, cx, move |menu, _, _| {
                                let menu = menu.menu("Fichier ou dossier…", Box::new(TreeNewFile));
                                templates::new_menu(menu, &stack, &dir, &workspace)
                            })
                            .when(testable, |menu| {
                                menu.menu("Créer le test", Box::new(TreeCreateTest))
                            })
                            .separator()
                            .menu("Renommer…", Box::new(TreeRename))
                            .separator()
                            .menu("Copier le chemin", Box::new(TreeCopyPath))
                            .menu("Afficher dans le Finder", Box::new(TreeReveal))
                            .menu("Ignorer avec Git", Box::new(TreeIgnore))
                            .separator()
                            .menu("Mettre à la corbeille…", Box::new(TreeDelete))
                        }),
                )
                .on_click(move |_, window, cx| {
                    if !folder {
                        workspace
                            .update(cx, |this, cx| this.open_at(path.clone(), None, window, cx))
                            .ok();
                    }
                })
        })
        .size_full()
    }

    fn render_tabs(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let tabs = self.tabs.iter().enumerate().map(|(ix, tab)| {
            let name = tab.document.name();
            let path = tab.document.path().to_path_buf();
            let active = ix == self.active;
            let modified = tab.modified;
            let group = SharedString::from(format!("tab-{ix}"));
            h_flex()
                .id(("tab", ix))
                .group(group.clone())
                .flex_shrink_0()
                .h(px(36.))
                .pl_3()
                .pr_1()
                .gap_2()
                .items_center()
                .cursor_pointer()
                .text_sm()
                .border_t_2()
                .border_color(if active {
                    cx.theme().primary
                } else {
                    gpui::transparent_black()
                })
                .when(active, |d| {
                    d.bg(cx.theme().background)
                        .text_color(cx.theme().foreground)
                })
                .when(!active, |d| {
                    d.text_color(cx.theme().muted_foreground)
                        .hover(|d| d.bg(cx.theme().list_hover))
                })
                .child(file_icon(&name, cx))
                .child(name)
                .child(
                    div()
                        .size(px(20.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(
                            // Un point quand le fichier a changé, la croix au survol ou sur l'onglet actif.
                            Button::new(("close-tab", ix))
                                .icon(IconName::Close)
                                .ghost()
                                .xsmall()
                                .opacity(if active { 1. } else { 0. })
                                .group_hover(group, |d| d.opacity(1.))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    cx.stop_propagation();
                                    this.close(ix, window, cx);
                                })),
                        )
                        .when(modified, |d| {
                            d.child(
                                div()
                                    .absolute()
                                    .size(px(7.))
                                    .rounded_full()
                                    .bg(cx.theme().primary),
                            )
                        }),
                )
                .on_click(cx.listener(move |this, _, window, cx| this.activate(ix, window, cx)))
                // Le clic droit choisit l'onglet sur lequel le menu agira.
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |this, _, window, cx| {
                        this.target = Some(path.clone());
                        this.activate(ix, window, cx);
                    }),
                )
        });
        let bar = h_flex()
            .id("tab-strip")
            .w_full()
            .h(px(36.))
            .overflow_x_scroll()
            .bg(cx.theme().tab_bar)
            .border_b_1()
            .border_color(cx.theme().border)
            .children(tabs);
        div().id("tab-bar").child(bar).context_menu(|menu, _, _| {
            menu.menu("Fermer", Box::new(CloseTab))
                .menu("Fermer les autres", Box::new(CloseOtherTabs))
                .menu("Tout fermer", Box::new(CloseAllTabs))
                .separator()
                .menu("Rouvrir le dernier fermé", Box::new(ReopenTab))
                .separator()
                .menu("Copier le chemin", Box::new(TreeCopyPath))
                .menu("Afficher dans le Finder", Box::new(TreeReveal))
        })
    }

    /// Le chemin du fichier actif, sous les onglets.
    fn render_breadcrumbs(&self, path: &Path, cx: &App) -> impl IntoElement {
        let shown = self
            .root
            .as_ref()
            .and_then(|r| path.strip_prefix(r).ok())
            .unwrap_or(path);
        let parts: Vec<String> = shown
            .components()
            .map(|c| c.as_os_str().to_string_lossy().into_owned())
            .collect();
        let last = parts.len().saturating_sub(1);
        h_flex()
            .flex_shrink_0()
            .h(px(24.))
            .px_3()
            .gap_1()
            .text_xs()
            .text_color(cx.theme().muted_foreground)
            .children(parts.into_iter().enumerate().flat_map(|(ix, part)| {
                let separator = (ix > 0).then(|| icon("chevron-right").xsmall().into_any_element());
                let glyph = (ix == last).then(|| file_icon(&part, cx).xsmall().into_any_element());
                separator
                    .into_iter()
                    .chain(glyph)
                    .chain([div().child(part).into_any_element()])
            }))
            .children(self.symbols_here(path, cx).into_iter().flat_map(|name| {
                [
                    icon("chevron-right").xsmall().into_any_element(),
                    div()
                        .text_color(cx.theme().foreground)
                        .child(name)
                        .into_any_element(),
                ]
            }))
    }

    /// Une carte de l'écran d'accueil : l'action se lance au clic, son raccourci est rappelé à droite.
    fn welcome_card<A: Action + Clone>(
        &self,
        id: &'static str,
        glyph: &'static str,
        label: &'static str,
        keys: &'static str,
        action: A,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        h_flex()
            .id(id)
            .w(px(272.))
            .h(px(52.))
            .px_3()
            .gap_3()
            .items_center()
            .rounded(px(10.))
            .border_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().sidebar)
            .cursor_pointer()
            .hover(|d| d.bg(cx.theme().list_hover).border_color(cx.theme().primary))
            .child(
                div()
                    .flex_shrink_0()
                    .size(px(30.))
                    .rounded(px(8.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(cx.theme().list_active)
                    .child(icon(glyph).text_color(cx.theme().primary)),
            )
            .child(div().flex_1().text_sm().child(label))
            .child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(crate::appearance::keys(keys)),
            )
            .on_click(cx.listener(move |_, _, window, cx| {
                window.dispatch_action(Box::new(action.clone()), cx)
            }))
    }

    fn render_welcome(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let heading = |text: &'static str, cx: &App| {
            div()
                .w(px(560.))
                .pt_6()
                .pb_2()
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(cx.theme().muted_foreground)
                .child(text)
        };
        let row = |id: (&'static str, usize),
                   glyph: &'static str,
                   name: String,
                   detail: String,
                   cx: &App| {
            h_flex()
                .id(id)
                .w(px(560.))
                .px_3()
                .py_1p5()
                .gap_3()
                .items_center()
                .rounded(px(8.))
                .cursor_pointer()
                .text_sm()
                .hover(|d| d.bg(cx.theme().list_hover))
                .child(icon(glyph).text_color(cx.theme().primary))
                .child(name)
                .child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .truncate()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(detail),
                )
        };
        let projects: Vec<_> = self
            .state
            .recent
            .iter()
            .filter(|p| self.root.is_none() && p.is_dir())
            .take(6)
            .enumerate()
            .map(|(ix, path)| {
                let path = path.clone();
                let name = path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                row(
                    ("recent", ix),
                    "folder",
                    name,
                    path.display().to_string(),
                    cx,
                )
                .on_click(cx.listener(move |this, _, _, cx| this.set_root(path.clone(), cx)))
            })
            .collect();
        let files: Vec<_> = self
            .recent_files
            .iter()
            .filter(|p| self.root.is_some() && p.is_file())
            .take(5)
            .enumerate()
            .map(|(ix, path)| {
                let path = path.clone();
                let name = path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                let detail = self
                    .root
                    .as_deref()
                    .and_then(|root| path.strip_prefix(root).ok())
                    .unwrap_or(&path)
                    .display()
                    .to_string();
                row(("recent-file", ix), "file-code", name, detail, cx).on_click(cx.listener(
                    move |this, _, window, cx| this.open_at(path.clone(), None, window, cx),
                ))
            })
            .collect();
        let logo = div()
            .size(px(64.))
            .rounded(px(18.))
            .flex()
            .items_center()
            .justify_center()
            .bg(cx.theme().primary)
            .text_color(cx.theme().primary_foreground)
            .text_size(px(34.))
            .font_weight(FontWeight::BOLD)
            .child("K");
        v_flex()
            .id("welcome")
            .size_full()
            .overflow_y_scroll()
            .items_center()
            .py_12()
            .child(
                v_flex()
                    .items_center()
                    .gap_2()
                    .child(logo)
                    .child(
                        div()
                            .pt_2()
                            .text_size(px(30.))
                            .font_weight(FontWeight::BOLD)
                            .child("Kiln"),
                    )
                    .child(
                        div()
                            .pb_6()
                            .text_sm()
                            .text_color(cx.theme().muted_foreground)
                            .child("Un IDE écrit en Rust · by SkollN"),
                    ),
            )
            .when(self.root.is_none(), |d| {
                d.child(
                    h_flex()
                        .gap_3()
                        .child(self.welcome_card(
                            "w-open",
                            "folder",
                            "Ouvrir un dossier…",
                            "⌘O",
                            OpenFolder,
                            cx,
                        ))
                        .child(self.welcome_card(
                            "w-clone",
                            "git-branch",
                            "Cloner un dépôt…",
                            "",
                            GitClone,
                            cx,
                        )),
                )
                .when(!projects.is_empty(), |d| {
                    d.child(heading("PROJETS RÉCENTS", cx)).children(projects)
                })
            })
            .when(self.root.is_some(), |d| {
                d.child(
                    v_flex()
                        .gap_3()
                        .child(
                            h_flex()
                                .gap_3()
                                .child(self.welcome_card(
                                    "w-search",
                                    "search",
                                    "Chercher partout",
                                    "⇧⌘A",
                                    SearchEverywhere,
                                    cx,
                                ))
                                .child(self.welcome_card(
                                    "w-file",
                                    "file-code",
                                    "Aller au fichier",
                                    "⌘P",
                                    FindFile,
                                    cx,
                                )),
                        )
                        .child(
                            h_flex()
                                .gap_3()
                                .child(self.welcome_card(
                                    "w-recent",
                                    "clock-arrow-left",
                                    "Fichiers récents",
                                    "⌘E",
                                    RecentFiles,
                                    cx,
                                ))
                                .child(self.welcome_card(
                                    "w-text",
                                    "folder",
                                    "Chercher dans le projet",
                                    "⇧⌘F",
                                    FindText,
                                    cx,
                                )),
                        )
                        .child(
                            h_flex()
                                .gap_3()
                                .child(
                                    self.welcome_card(
                                        "w-run", "play", "Lancer", "⌘R", RunFirst, cx,
                                    ),
                                )
                                .child(self.welcome_card(
                                    "w-debug",
                                    "bug",
                                    "Déboguer",
                                    "⇧⌘D",
                                    StartDebug,
                                    cx,
                                )),
                        ),
                )
                .when(!files.is_empty(), |d| {
                    d.child(heading("OUVERTS RÉCEMMENT", cx)).children(files)
                })
            })
    }

    fn render_status(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let tab = self.tabs.get(self.active);
        let position = tab.map(|tab| {
            let at = tab.editor.read(cx).cursor_position();
            format!("{}:{}", at.line + 1, at.character + 1)
        });
        let language = tab.map(|tab| language_for(tab.document.path()));
        let (errors, warnings) = self.diagnostic_counts();
        let pill = |id: &'static str, cx: &App| {
            h_flex()
                .id(id)
                .h(px(20.))
                .px_2()
                .gap_1()
                .items_center()
                .rounded_md()
                .cursor_pointer()
                .hover(|d| d.bg(cx.theme().accent))
        };
        let count = |glyph: &'static str, n: usize, color: Hsla, cx: &App| {
            h_flex()
                .gap_1()
                .items_center()
                .text_color(if n > 0 {
                    color
                } else {
                    cx.theme().muted_foreground
                })
                .child(icon(glyph).xsmall())
                .child(n.to_string())
        };
        let problems = match self.server_activity() {
            Some(activity) => pill("problem-count", cx).child(activity),
            None if self.servers.is_empty() && self.lint.is_empty() => {
                pill("problem-count", cx).child(count("circle-check", 0, cx.theme().success, cx))
            }
            None => pill("problem-count", cx)
                .child(count("circle-x", errors, cx.theme().danger, cx))
                .child(count("triangle-alert", warnings, cx.theme().warning, cx)),
        }
        .tooltip(|window, cx| {
            Tooltip::new(crate::appearance::keys("Problèmes (⌘6)")).build(window, cx)
        })
        .on_click(cx.listener(|this, _, _, cx| this.toggle_panel(Panel::Problems, cx)));
        h_flex()
            .flex_shrink_0()
            .h(px(28.))
            .justify_between()
            .px_2()
            .gap_4()
            .bg(cx.theme().title_bar)
            .text_xs()
            .text_color(cx.theme().muted_foreground)
            .child(div().min_w_0().px_1().truncate().child(self.status.clone()))
            .child(
                h_flex()
                    .flex_shrink_0()
                    .gap_1()
                    .child(problems)
                    .children(self.line_blame(cx).map(|blame| {
                        div()
                            .max_w(px(420.))
                            .px_2()
                            .truncate()
                            .text_color(cx.theme().muted_foreground)
                            .child(blame)
                    }))
                    .children(position.map(|p| {
                        pill("position", cx)
                            .child(p)
                            .tooltip(|window, cx| {
                                Tooltip::new(crate::appearance::keys("Aller à la ligne (⌘L)"))
                                    .build(window, cx)
                            })
                            .on_click(cx.listener(|this, _, window, cx| this.ask_line(window, cx)))
                    }))
                    .children(self.ready_update.as_ref().map(|package| {
                        pill("ready-update", cx)
                            .text_color(cx.theme().primary)
                            .child(format!("Kiln {} prêt — installer", package.version))
                            .tooltip(|window, cx| {
                                Tooltip::new("Redémarrer Kiln sur la nouvelle version")
                                    .build(window, cx)
                            })
                            .on_click(cx.listener(|this, _, _, cx| this.install_update(cx)))
                    }))
                    .children(self.stack_label().map(|label| {
                        pill("stack", cx)
                            .child(label)
                            .tooltip(|window, cx| {
                                Tooltip::new("Technologies et modules du projet").build(window, cx)
                            })
                            .on_click(
                                cx.listener(|this, _, window, cx| this.show_stack(window, cx)),
                            )
                    }))
                    .children(language.map(|l| {
                        pill("language", cx).child(l).tooltip(|window, cx| {
                            Tooltip::new("Langage du fichier").build(window, cx)
                        })
                    }))
                    .when(tab.is_some(), |d| {
                        d.child(pill("encoding", cx).child("UTF-8"))
                    }),
            )
    }
}

impl Render for Workspace {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let editor = match self.tabs.get(self.active) {
            Some(tab) => {
                let path = tab.document.path().to_path_buf();
                let editor = tab.editor.clone();
                let markdown = language_for(&path) == "markdown";
                // Un clic sur les numéros de ligne ou la colonne des pastilles pose ou retire un point d'arrêt.
                let gutter = editor.clone();
                let annotation = tab.annotation.clone();
                let code = div()
                    .size_full()
                    .relative()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                            let hit = gutter.read(cx).hit_test(event.position);
                            if let Some(hit) = hit
                                && let gpui_kit::component::input::InputHitArea::Gutter {
                                    column:
                                        Some(
                                            gpui_kit::component::input::GutterColumn::Icons
                                            | gpui_kit::component::input::GutterColumn::LineNumbers,
                                        ),
                                    ..
                                } = hit.area
                                && let Some(row) = hit.row
                            {
                                this.toggle_breakpoint_at(row as u32, cx);
                            }
                        }),
                    )
                    // En rangée inversée : l'éditeur est mis en page avant la colonne d'annotation, qui lit ainsi sa
                    // disposition du moment, mais la colonne s'affiche à sa gauche.
                    .child(
                        div()
                            .flex()
                            .flex_row_reverse()
                            .size_full()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .h_full()
                                    .child(Editor::new(&editor).h_full().bordered(false)),
                            )
                            .children(self.annotate.then(|| {
                                self.render_annotation_column(editor.clone(), annotation, cx)
                            })),
                    )
                    .children(self.render_blame_popup(cx));
                let body = if markdown && self.preview {
                    let text = editor.read(cx).value();
                    let preview = TextView::markdown("preview", text)
                        .selectable(true)
                        .scrollable(true);
                    h_resizable("editor-and-preview")
                        .child(resizable_panel().child(code))
                        .child(resizable_panel().child(div().size_full().p_4().child(preview)))
                        .into_any_element()
                } else {
                    self.render_panes(code.into_any_element())
                };
                let send = path
                    .extension()
                    .is_some_and(|e| e == "http" || e == "rest")
                    .then(|| {
                        tool("send-request", "send", "Envoyer la requête (⌥⌘↩)")
                            .xsmall()
                            .on_click(cx.listener(|this, _, _, cx| this.send_request(cx)))
                    });
                let toggle = markdown.then(|| {
                    tool("preview", "eye", "Aperçu (⇧⌘M)")
                        .xsmall()
                        .selected(self.preview)
                        .on_click(cx.listener(|this, _, _, cx| this.toggle_preview(cx)))
                });
                v_flex()
                    .size_full()
                    .child(self.render_tabs(cx))
                    .child(
                        h_flex()
                            .flex_shrink_0()
                            .justify_between()
                            .border_b_1()
                            .border_color(cx.theme().border)
                            .child(self.render_breadcrumbs(&path, cx))
                            .children(send)
                            .children(toggle),
                    )
                    .children(self.render_conflict_bar(cx))
                    .child(div().flex_1().min_h_0().child(body))
                    .children(self.render_signature(cx))
                    .into_any_element()
            }
            None => self.render_welcome(cx).into_any_element(),
        };

        let panel: Option<(&str, AnyElement)> = match self.panel {
            Some(Panel::Output) => Some(("Exécution", self.runner.clone().into_any_element())),
            Some(Panel::Tests) => Some(("Tests", self.tests.clone().into_any_element())),
            Some(Panel::Security) => Some(("Sécurité", self.security.clone().into_any_element())),
            Some(Panel::Quality) => Some(("Qualité", self.quality_view.clone().into_any_element())),
            Some(Panel::Replace) => Some(("Remplacer", self.replace.clone().into_any_element())),
            Some(Panel::Docker) => Some(("Docker", self.docker.clone().into_any_element())),
            Some(Panel::Github) => Some(("GitHub", self.github.clone().into_any_element())),
            Some(Panel::Kube) => Some(("Kubernetes", self.kube.clone().into_any_element())),
            Some(Panel::Repositories) => {
                Some(("Dépôts", self.repositories.clone().into_any_element()))
            }
            Some(Panel::Services) => Some(("Services", self.services.clone().into_any_element())),
            Some(Panel::Terminal) => self.render_terminals(cx).map(|t| ("Terminal", t)),
            Some(Panel::Problems) => Some(("Problèmes", self.render_problems(cx))),
            Some(Panel::Debug) => Some(("Débogueur", self.render_debugger(cx))),
            None => None,
        };
        let main = match panel {
            Some((title, panel)) => {
                let hide = tool("hide-panel", "minus", "Masquer").on_click(cx.listener(
                    |this, _, window, cx| {
                        this.panel = None;
                        this.focus_editor(window, cx);
                    },
                ));
                let panel = v_flex()
                    .size_full()
                    .child(
                        Self::render_header(title, cx)
                            .border_b_1()
                            .border_color(cx.theme().border)
                            .child(hide),
                    )
                    .child(div().flex_1().min_h_0().child(panel));
                v_resizable("editor-and-panel")
                    .child(resizable_panel().child(editor))
                    .child(resizable_panel().size(px(320.)).child(panel))
                    .into_any_element()
            }
            None => editor,
        };
        let main = match (&self.conflicts, &self.commit) {
            (Some((view, _)), _) => view.clone().into_any_element(),
            (None, Some((view, _))) => view.clone().into_any_element(),
            (None, None) => self.render_viewer(cx).unwrap_or(main),
        };
        let body = if self.sidebar
            && self.root.is_some()
            && self.commit.is_none()
            && self.conflicts.is_none()
        {
            h_resizable("main")
                .child(
                    resizable_panel()
                        .size(px(270.))
                        .child(self.render_project(cx)),
                )
                .child(resizable_panel().child(main))
                .into_any_element()
        } else {
            main
        };

        let root = v_flex()
            .size_full()
            // Le châssis : plus sombre que le travail, qui flotte dessus dans une carte arrondie.
            .bg(cx.theme().title_bar)
            .text_color(cx.theme().foreground)
            .key_context(CONTEXT)
            // Le Tab de l'éditeur (indenter) est plus profond que ce contexte : on l'intercepte à l'aller, et seulement
            // pendant la visite des arrêts d'un extrait. Échap y met fin sans empêcher l'éditeur de le traiter.
            .capture_action(cx.listener(
                |this, _: &gpui_kit::component::input::IndentInline, window, cx| {
                    if this.snippet_session.is_some() {
                        cx.stop_propagation();
                        this.snippet_next(window, cx);
                    }
                },
            ))
            .capture_action(cx.listener(
                |this, _: &gpui_kit::component::input::Escape, window, cx| {
                    if this.snippet_session.is_some() {
                        this.snippet_end(window, cx);
                    }
                },
            ))
            .track_focus(&self.focus)
            .relative()
            .child(self.render_title(cx))
            .children(self.render_projects(cx))
            .children(self.render_operation_bar(cx))
            .child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .pr(px(8.))
                    .pb(px(8.))
                    .gap(px(4.))
                    .child(self.render_stripe(cx))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .rounded(px(12.))
                            .overflow_hidden()
                            .border_1()
                            .border_color(cx.theme().border)
                            .bg(cx.theme().background)
                            .child(body),
                    ),
            )
            .child(self.render_status(cx))
            .children(self.palette.as_ref().map(|(palette, _)| {
                h_flex()
                    .absolute()
                    .top(px(60.))
                    .left_0()
                    .right_0()
                    .justify_center()
                    .child(palette.clone())
            }))
            .children(self.render_tools(cx));
        self.register_actions(root, cx)
    }
}

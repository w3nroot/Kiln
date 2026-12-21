//! Les technologies du projet et ce qu'elles permettent de créer : le sous-menu « Nouveau » de l'arbre, la même liste
//! dans la palette, et la vue d'ensemble des modules.

use std::rc::Rc;

use gpui_kit::component::menu::{PopupMenu, PopupMenuItem};
use rsdev_core::{
    scaffold::{self, Kind},
    stack::{self, Stack},
};

use super::gitmore::{GitAsk, GitChoice};
use gpui_kit::component::tree::TreeItem;

use super::*;

/// Le modèle choisi : un de ceux de Kiln, ou un dossier de `.kiln/templates/`.
#[derive(Clone, Debug)]
pub(super) enum Chosen {
    Kind(Kind),
    Project(String),
}

impl Chosen {
    fn described(&self) -> String {
        match self {
            Chosen::Kind(kind) => kind.described(),
            Chosen::Project(name) => format!("Modèle « {name} »"),
        }
    }

    /// L'identifiant employé par la palette.
    pub(super) fn from_id(id: &str) -> Option<Chosen> {
        match id.strip_prefix("projet:") {
            Some(name) => Some(Chosen::Project(name.to_owned())),
            None => Kind::from_id(id).map(Chosen::Kind),
        }
    }
}

/// Ajoute au menu d'un dossier les modèles que ses technologies permettent, une famille après l'autre.
pub(super) fn new_menu(
    mut menu: PopupMenu,
    stack: &Stack,
    dir: &Path,
    workspace: &WeakEntity<Workspace>,
) -> PopupMenu {
    let mut family = "";
    for kind in scaffold::kinds(stack, dir) {
        if family != kind.names().0 {
            family = kind.names().0;
            menu = menu.separator();
        }
        menu = menu.item(menu_item(Chosen::Kind(kind), dir, workspace));
    }
    let own = scaffold::custom_templates(&stack.root);
    if !own.is_empty() {
        menu = menu.separator();
        for name in own {
            menu = menu.item(menu_item(Chosen::Project(name), dir, workspace));
        }
    }
    menu
}

fn menu_item(chosen: Chosen, dir: &Path, workspace: &WeakEntity<Workspace>) -> PopupMenuItem {
    let (workspace, dir) = (workspace.clone(), dir.to_path_buf());
    PopupMenuItem::new(format!("{}…", chosen.described())).on_click(move |_, window, cx| {
        workspace
            .update(cx, |this, cx| {
                this.ask_template(chosen.clone(), dir.clone(), window, cx)
            })
            .ok();
    })
}

impl Workspace {
    /// Reconnaît les technologies du dossier ouvert, sans retenir l'interface.
    pub(super) fn detect_stack(&mut self, cx: &mut Context<Self>) {
        let Some(root) = self.root.clone() else {
            return;
        };
        let found = cx.background_spawn(async move { stack::detect(&root) });
        self.detecting = cx.spawn(async move |this, cx| {
            let found = found.await;
            this.update(cx, |this, cx| {
                this.stack = Rc::new(found);
                cx.notify();
            })
            .ok();
        });
    }

    /// Les technologies du module du fichier ouvert, ou à défaut celles du projet, pour la barre d'état.
    pub(super) fn stack_label(&self) -> Option<String> {
        let module = self
            .tabs
            .get(self.active)
            .and_then(|tab| self.stack.module_for(tab.document.path()));
        let label = match module {
            Some(module) => module.label(),
            None => {
                // Les modules disent ce qu'est le projet ; quelques scripts isolés n'en font pas partie.
                let mut all: std::collections::BTreeSet<_> = self
                    .stack
                    .modules
                    .iter()
                    .flat_map(|m| m.techs.iter().copied())
                    .collect();
                if all.is_empty() {
                    all = self.stack.all();
                }
                let labels: Vec<&str> = all.iter().take(3).map(|t| t.label()).collect();
                let more = if all.len() > 3 {
                    format!(" +{}", all.len() - 3)
                } else {
                    String::new()
                };
                labels.join(" · ") + &more
            }
        };
        (!label.is_empty()).then_some(label)
    }

    /// Les modules du projet et leurs technologies ; en choisir un le montre dans l'arbre.
    pub(super) fn show_stack(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let root = self.stack.root.clone();
        let mut items: Vec<(String, String, String)> = self
            .stack
            .modules
            .iter()
            .map(|module| {
                let place = module
                    .dir
                    .strip_prefix(&root)
                    .map(|p| p.display().to_string())
                    .unwrap_or_default();
                (
                    module.dir.display().to_string(),
                    format!("{} — {}", module.name, module.label()),
                    if place.is_empty() {
                        "racine".to_owned()
                    } else {
                        place
                    },
                )
            })
            .collect();
        if !self.stack.languages.is_empty() {
            let total: usize = self.stack.languages.iter().map(|(_, n)| n).sum();
            let shares: Vec<String> = self
                .stack
                .languages
                .iter()
                .take(5)
                .map(|(tech, n)| format!("{} {} %", tech.label(), (n * 100 + total / 2) / total))
                .collect();
            items.push((
                root.display().to_string(),
                format!("Langages : {}", shares.join(", ")),
                format!("{total} fichiers"),
            ));
        }
        self.choose_from(
            GitChoice::Module,
            "Modules du projet…",
            items,
            "Aucun langage reconnu dans ce dossier",
            window,
            cx,
        );
    }

    /// Déplie l'arbre jusqu'à `path` et le sélectionne.
    pub(super) fn reveal_in_tree(&mut self, path: &Path, cx: &mut Context<Self>) {
        let Some(root) = self.root.clone() else {
            return;
        };
        let folders = path
            .ancestors()
            .skip(usize::from(!path.is_dir()))
            .take_while(|p| p.starts_with(&root) && *p != root);
        for folder in folders {
            if let Some(id) = folder.to_str() {
                self.expanded.insert(SharedString::from(id.to_owned()));
            }
        }
        self.refresh_tree(cx);
        if let Some(id) = path.to_str() {
            let item = TreeItem::new(SharedString::from(id.to_owned()), "");
            self.tree
                .update(cx, |tree, cx| tree.set_selected_item(Some(&item), cx));
        }
    }

    /// Demande le nom de ce que l'on crée dans `dir`.
    pub(super) fn ask_template(
        &mut self,
        chosen: Chosen,
        dir: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let described = chosen.described();
        self.template = Some((chosen, dir));
        self.ask_text(
            GitAsk::Template,
            format!("{described} : nom (dossier/nom crée les dossiers)…"),
            String::new(),
            window,
            cx,
        );
    }

    /// La liste des modèles pour le dossier du fichier ouvert (ou la racine), dans la palette.
    pub(super) fn choose_template(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(root) = self.root.clone() else {
            return self.report("Ouvrez d'abord un dossier (⌘O)", cx);
        };
        let dir = self
            .tabs
            .get(self.active)
            .and_then(|t| t.document.path().parent())
            .filter(|p| p.starts_with(&root))
            .map_or(root, Path::to_path_buf);
        let items = scaffold::kinds(&self.stack, &dir)
            .into_iter()
            .map(|kind| {
                let shown = dir.strip_prefix(&self.stack.root).unwrap_or(&dir);
                (kind.id(), kind.described(), shown.display().to_string())
            })
            .chain(
                scaffold::custom_templates(&self.stack.root)
                    .into_iter()
                    .map(|name| {
                        let chosen = Chosen::Project(name.clone());
                        (
                            format!("projet:{name}"),
                            chosen.described(),
                            ".kiln/templates".to_owned(),
                        )
                    }),
            )
            .collect();
        self.choose_from(
            GitChoice::Template(dir),
            "Nouveau à partir d'un modèle…",
            items,
            "Aucun modèle pour ce dossier (ouvrez un fichier d'un module)",
            window,
            cx,
        );
    }

    /// Écrit les fichiers, ouvre le principal et le montre dans l'arbre.
    pub(super) fn create_from_template(
        &mut self,
        name: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((chosen, dir)) = self.template.take() else {
            return;
        };
        let Some(root) = self.root.clone() else {
            return;
        };
        if name.trim().is_empty() {
            return;
        }
        // Un fichier complété (module, `lib.rs`) doit l'être sur sa version enregistrée.
        if !self.save_all(cx) {
            return;
        }
        let name = name.to_owned();
        let described = chosen.described();
        // La détection est refaite : les conventions se lisent sur les fichiers du moment.
        let planned = cx.background_spawn(async move {
            let stack = stack::detect(&root);
            let plan = match chosen {
                Chosen::Kind(kind) => scaffold::plan(&stack, kind, &dir, &name)?,
                Chosen::Project(template) => {
                    scaffold::custom_plan(&stack.root, &template, &dir, &name)?
                }
            };
            scaffold::apply(&plan)?;
            Ok::<_, String>(plan)
        });
        self.apply_template(described, planned, window, cx);
    }

    /// Écrit le test de `file` d'après ce qu'il contient ; un test déjà là est seulement ouvert.
    pub(super) fn create_test(
        &mut self,
        file: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(root) = self.root.clone() else {
            return self.report("Ouvrez d'abord un dossier (⌘O)", cx);
        };
        // Le test se déduit du fichier tel qu'il est à l'écran.
        if !self.save_all(cx) {
            return;
        }
        let planned = cx.background_spawn(async move {
            let stack = stack::detect(&root);
            let plan = scaffold::test_for(&stack, &file)?;
            scaffold::apply(&plan)?;
            Ok::<_, String>(plan)
        });
        self.apply_template("Test".to_owned(), planned, window, cx);
    }

    /// Montre ce qui vient d'être écrit et le résume.
    fn apply_template(
        &mut self,
        described: String,
        planned: Task<Result<scaffold::Plan, String>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.spawn_in(window, async move |this, cx| {
            let planned = planned.await;
            this.update_in(cx, |this, window, cx| match planned {
                Ok(plan) => {
                    this.refresh_from_disk(window, cx);
                    this.reveal_in_tree(&plan.open, cx);
                    this.open_at(plan.open.clone(), None, window, cx);
                    let mut summary = format!("{described} : {}", {
                        match plan.create.len() {
                            0 if plan.edit.is_empty() => "déjà écrit".to_owned(),
                            0 => "ajouté au fichier".to_owned(),
                            1 => "1 fichier créé".to_owned(),
                            n => format!("{n} fichiers créés"),
                        }
                    });
                    if let Some(tool) = &plan.tested {
                        summary.push_str(&format!(" · test {tool}"));
                    }
                    for (path, _) in plan.edit.iter().filter(|(p, _)| *p != plan.open) {
                        if let Some(name) = path.file_name() {
                            summary.push_str(&format!(", {} complété", name.to_string_lossy()));
                        }
                    }
                    this.report(summary, cx);
                }
                Err(error) => this.report(error, cx),
            })
            .ok();
        })
        .detach();
    }
}

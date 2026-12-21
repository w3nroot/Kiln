//! Git au-delà du commit : mises de côté, étiquettes, branches, reflog, comparaisons, bisect,
//! réécriture de l'historique.

use rsdev_core::gitops::{self, Reset, Rewrite};

use super::*;

/// Ce que fera le choix fait dans la palette.
pub(super) enum GitChoice {
    StashApply,
    StashPop,
    StashDrop,
    StashShow,
    TagDelete,
    TagPush,
    BranchDelete,
    BranchRename,
    BisectGood,
    Compare,
    CompareFile,
    Reflog,
    /// Un commit d'où ramener le fichier ouvert.
    RestoreFile,
    ForcePush,
    TrackRemote,
    MergeHow,
    RebaseHow,
    /// Une branche glissée sur la branche courante : fusionner ou rebaser.
    DropHow,
    WorktreeOpen,
    WorktreeRemove,
    /// Un extrait de code à insérer dans le fichier ouvert (la clé est son préfixe).
    Snippet,
    BlameLine,
    SshTerminal,
    SshHost,
    SshDir,
    Plugin,
    PluginRun,
    AssistantConsent,
    AssistantSetup,
    Update,
    /// Un module du projet à montrer dans l'arbre (la clé est son chemin).
    Module,
    /// Un modèle à créer dans ce dossier (la clé est son identifiant).
    Template(PathBuf),
}

/// Ce que fera le texte saisi dans la palette.
pub(super) enum GitAsk {
    Stash,
    TagAt(String),
    RenameBranch(String),
    Reword {
        hash: String,
        body: String,
    },
    Worktree,
    SshManualTerminal,
    SshManualOpen,
    RemotePath,
    RemoteCommand,
    PluginName,
    AssistantAsk,
    AssistantEdit,
    AssistantEndpoint,
    AssistantModel,
    AssistantKeyEnv,
    AssistantKey,
    /// Le nom de ce que l'on crée à partir d'un modèle.
    Template,
}

fn fake_commit(subject: String) -> git::Commit {
    git::Commit {
        hash: "0000000".into(),
        parents: Vec::new(),
        subject,
        author: String::new(),
        when: String::new(),
        refs: Vec::new(),
    }
}

impl Workspace {
    pub(super) fn choose_from(
        &mut self,
        choice: GitChoice,
        placeholder: &'static str,
        items: Vec<(String, String, String)>,
        empty: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if items.is_empty() {
            return self.report(empty.to_owned(), cx);
        }
        self.git_choice = Some(choice);
        self.show_palette(Palette::choose, (placeholder, items), window, cx);
    }

    /// Une branche lâchée sur la branche courante : on choisit entre fusionner et rebaser.
    pub(super) fn drop_branch(
        &mut self,
        branch: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let current = self.git.branch.clone();
        self.drop_branch_onto(branch, current, window, cx);
    }

    /// Une branche lâchée sur une autre : se place d'abord sur celle-ci (Git refuse si des changements gênent), puis
    /// propose de fusionner ou de rebaser.
    pub(super) fn switch_then_drop(
        &mut self,
        target: String,
        branch: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(root) = self.repository(cx) else {
            return;
        };
        if !git::branches(&root).iter().any(|(name, _)| *name == target) {
            return self.report(
                format!("« {target} » n'est pas une branche locale : basculez d'abord dessus"),
                cx,
            );
        }
        match git::switch(&root, &target, false) {
            Ok(()) => {
                self.after_git(Ok(format!("Sur la branche {target}")), window, cx);
                self.drop_branch_onto(branch, target, window, cx);
            }
            Err(error) => self.after_git(Err(error), window, cx),
        }
    }

    fn drop_branch_onto(
        &mut self,
        branch: String,
        current: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let items = vec![
            (
                "merge".to_owned(),
                format!("Fusionner « {branch} » dans « {current} »"),
                "un aperçu des conflits s'affiche d'abord".to_owned(),
            ),
            (
                "rebase".to_owned(),
                format!("Rebaser « {current} » sur « {branch} »"),
                "réécrit les commits de la branche actuelle".to_owned(),
            ),
        ];
        self.merge_target = Some(branch);
        self.choose_from(
            GitChoice::DropHow,
            "Que faire de cette branche ?",
            items,
            "",
            window,
            cx,
        );
    }

    pub(super) fn ask_text(
        &mut self,
        ask: GitAsk,
        placeholder: impl Into<SharedString>,
        initial: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.git_ask = Some(ask);
        self.show_palette(Palette::ask, (placeholder.into(), initial), window, cx);
    }

    /// La vue Commit, ouverte au besoin.
    fn commit_view(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Entity<crate::commit::CommitView>> {
        if self.commit.is_none() {
            self.toggle_commit(window, cx);
        }
        self.commit.as_ref().map(|(view, _)| view.clone())
    }

    fn reload_history(&mut self, cx: &mut Context<Self>) {
        if let Some((view, _)) = &self.commit {
            view.update(cx, |view, cx| view.show_history(true, cx));
        }
    }

    // — Mises de côté —

    pub(super) fn stash_named(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.repository(cx).is_some() {
            self.ask_text(
                GitAsk::Stash,
                "Nom de la mise de côté (facultatif)…",
                String::new(),
                window,
                cx,
            );
        }
    }

    pub(super) fn choose_stash(
        &mut self,
        choice: GitChoice,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(root) = self.root.clone() else {
            return;
        };
        let items = gitops::stashes(&root)
            .into_iter()
            .map(|s| {
                (
                    s.index.to_string(),
                    s.message,
                    format!("stash@{{{}}} · {}", s.index, s.when),
                )
            })
            .collect();
        self.choose_from(
            choice,
            "Mise de côté…",
            items,
            "Aucune mise de côté",
            window,
            cx,
        );
    }

    // — Étiquettes —

    pub(super) fn tag_here(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.repository(cx).is_some() {
            self.ask_text(
                GitAsk::TagAt("HEAD".into()),
                "Nom de l'étiquette…",
                String::new(),
                window,
                cx,
            );
        }
    }

    pub(super) fn choose_tag(
        &mut self,
        choice: GitChoice,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(root) = self.root.clone() else {
            return;
        };
        let mut items: Vec<_> = gitops::tags(&root)
            .into_iter()
            .map(|t| (t.name.clone(), t.name, t.subject))
            .collect();
        if matches!(choice, GitChoice::TagPush) && !items.is_empty() {
            items.insert(
                0,
                ("*".into(), "Toutes les étiquettes".into(), String::new()),
            );
        }
        self.choose_from(choice, "Étiquette…", items, "Aucune étiquette", window, cx);
    }

    // — Branches —

    pub(super) fn choose_branch_to(
        &mut self,
        choice: GitChoice,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(root) = self.repository(cx) else {
            return;
        };
        let items = gitops::branch_states(&root)
            .into_iter()
            .filter(|(_, current, _)| !current || matches!(choice, GitChoice::BranchRename))
            .map(|(name, current, merged)| {
                let detail = match (current, merged, &choice) {
                    (true, ..) => "branche actuelle",
                    (_, true, GitChoice::BranchDelete) => "fusionnée : suppression sans risque",
                    (_, false, GitChoice::BranchDelete) => {
                        "NON fusionnée : ses commits seront perdus"
                    }
                    _ => "",
                };
                (name.clone(), name, detail.to_owned())
            })
            .collect();
        let placeholder = match choice {
            GitChoice::BranchDelete => "Branche à supprimer…",
            GitChoice::BranchRename => "Branche à renommer…",
            _ => "Comparer la branche actuelle avec…",
        };
        self.choose_from(
            choice,
            placeholder,
            items,
            "Il n'y a pas d'autre branche",
            window,
            cx,
        );
    }

    // — Annuler, retrouver —

    pub(super) fn undo_commit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(root) = self.repository(cx) else {
            return;
        };
        let result = gitops::undo_commit(&root);
        self.after_git(result, window, cx);
        self.reload_history(cx);
        self.refresh_git(cx);
    }

    pub(super) fn show_reflog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(root) = self.repository(cx) else {
            return;
        };
        let items = gitops::reflog(&root, 200)
            .into_iter()
            .map(|e| {
                let short = e.hash.get(..7).unwrap_or(&e.hash).to_owned();
                (
                    e.hash.clone(),
                    format!("{} : {}", e.selector, e.action),
                    format!("{short} · {}", e.when),
                )
            })
            .collect();
        self.choose_from(
            GitChoice::Reflog,
            "Retrouver un état passé : le choisir crée une branche dessus…",
            items,
            "Le reflog est vide",
            window,
            cx,
        );
    }

    pub(super) fn choose_restore_commit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.repository(cx).is_none() {
            return;
        }
        let Some(path) = self.active_path() else {
            return self.report("Ouvrez d'abord le fichier à restaurer", cx);
        };
        let items = git::file_log(&path, None)
            .into_iter()
            .map(|(c, _)| {
                let detail = format!("{} · {} · {}", c.short(), c.author, c.when);
                (c.hash, c.subject, detail)
            })
            .collect();
        self.choose_from(
            GitChoice::RestoreFile,
            "Restaurer ce fichier tel qu'il était dans…",
            items,
            "Aucun commit n'a touché ce fichier",
            window,
            cx,
        );
    }

    pub(super) fn confirm_force_push(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.repository(cx).is_none() {
            return;
        }
        let items = vec![(
            "oui".to_owned(),
            "Envoyer en écrasant la branche distante".to_owned(),
            "refusé si quelqu'un d'autre y a envoyé quelque chose depuis votre dernier fetch"
                .to_owned(),
        )];
        self.choose_from(GitChoice::ForcePush, "Confirmer…", items, "", window, cx);
    }

    // — Comparer —

    /// Montre une liste de commits dans la vue Commit.
    fn show_in_commit(
        &mut self,
        title: String,
        real: bool,
        log: Task<Vec<(git::Commit, String)>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(view) = self.commit_view(window, cx) {
            view.update(cx, |view, cx| view.show_scope(title, real, log, cx));
        }
    }

    pub(super) fn choose_compare_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.tabs.get(self.active).is_none() {
            return self.report("Ouvrez un fichier à comparer", cx);
        }
        self.choose_branch_to(GitChoice::CompareFile, window, cx);
    }

    // — Bisect —

    pub(super) fn bisect_start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(root) = self.repository(cx) else {
            return;
        };
        let items = git::log(&root, 300)
            .into_iter()
            .map(|c| {
                let detail = format!("{} · {} · {}", c.short(), c.author, c.when);
                (c.hash, c.subject, detail)
            })
            .collect();
        self.choose_from(
            GitChoice::BisectGood,
            "Un commit où tout marchait encore (le commit actuel sera le mauvais)…",
            items,
            "Aucun commit",
            window,
            cx,
        );
    }

    pub(super) fn bisect_mark(
        &mut self,
        verdict: Option<&'static str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(root) = self.repository(cx) else {
            return;
        };
        let result = match verdict {
            Some(verdict) => gitops::bisect_mark(&root, verdict),
            None => gitops::bisect_end(&root),
        };
        self.after_git(result, window, cx);
        self.refresh_git(cx);
    }

    // — Distant, arbres de travail, fichiers ignorés —

    pub(super) fn choose_remote_branch(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(root) = self.repository(cx) else {
            return;
        };
        let items = gitops::remote_branches(&root)
            .into_iter()
            .map(|name| {
                (
                    name.clone(),
                    name,
                    "créer la branche locale qui la suit".to_owned(),
                )
            })
            .collect();
        self.choose_from(
            GitChoice::TrackRemote,
            "Branche distante à récupérer…",
            items,
            "Aucune branche distante nouvelle (faites un fetch)",
            window,
            cx,
        );
    }

    /// Les commits à envoyer (`outgoing`) ou à recevoir, avec leurs différences.
    pub(super) fn show_sync_range(
        &mut self,
        outgoing: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(root) = self.repository(cx) else {
            return;
        };
        if !self.git.upstream {
            return self.report("Cette branche ne suit pas de branche distante", cx);
        }
        let (range, title) = if outgoing {
            ("@{upstream}..HEAD", "Commits à envoyer")
        } else {
            (
                "HEAD..@{upstream}",
                "Commits à recevoir (faites un fetch pour les voir à jour)",
            )
        };
        let log = cx.background_spawn(async move { git::range_log(&root, range) });
        self.show_in_commit(title.to_owned(), outgoing, log, window, cx);
    }

    pub(super) fn choose_worktree(
        &mut self,
        choice: GitChoice,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(root) = self.root.clone() else {
            return;
        };
        let remove = matches!(choice, GitChoice::WorktreeRemove);
        let items = gitops::worktrees(&root)
            .into_iter()
            .filter(|w| !(remove && w.main))
            .map(|w| {
                let place = w.path.display().to_string();
                (place.clone(), w.branch, place)
            })
            .collect();
        self.choose_from(
            choice,
            "Arbre de travail…",
            items,
            "Pas d'autre arbre de travail",
            window,
            cx,
        );
    }

    pub(super) fn add_worktree(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.repository(cx).is_some() {
            self.ask_text(
                GitAsk::Worktree,
                "Nouvelle branche, dans un nouvel arbre de travail à côté du projet…",
                String::new(),
                window,
                cx,
            );
        }
    }

    /// Ajoute le fichier ou dossier visé dans l'arbre à `.gitignore`.
    pub(super) fn tree_ignore(&mut self, cx: &mut Context<Self>) {
        let (Some(root), Some(target)) = (self.root.clone(), self.target.clone()) else {
            return;
        };
        match gitops::ignore(&root, &target) {
            Ok(message) => {
                self.refresh_git(cx);
                self.refresh_tree(cx);
                self.report(message, cx)
            }
            Err(error) => self.report(format!("Git : {error}"), cx),
        }
    }

    // — Réponses de la palette —

    /// Une ligne choisie dans une liste de [`Palette::choose`].
    pub(super) fn chosen(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(choice) = self.git_choice.take() else {
            return;
        };
        // SSH se passe de projet : on peut ouvrir un dossier distant depuis l'écran d'accueil.
        match choice {
            GitChoice::SshTerminal => return self.ssh_terminal_chosen(key, window, cx),
            GitChoice::SshHost => return self.ssh_host_chosen(key, window, cx),
            GitChoice::SshDir => return self.ssh_dir_chosen(key, window, cx),
            GitChoice::Plugin => return self.plugin_chosen(key, window, cx),
            GitChoice::PluginRun => return self.run_plugin_chosen(key, cx),
            GitChoice::AssistantConsent => return self.assistant_consent(key, window, cx),
            GitChoice::Update => return self.update_chosen(key, window, cx),
            GitChoice::Module => return self.reveal_in_tree(Path::new(key), cx),
            GitChoice::Template(ref dir) => {
                if let Some(chosen) = super::templates::Chosen::from_id(key) {
                    self.ask_template(chosen, dir.clone(), window, cx);
                }
                return;
            }
            GitChoice::AssistantSetup => return self.assistant_setup_chosen(key, window, cx),
            _ => {}
        }
        let Some(root) = self.root.clone() else {
            return;
        };
        let index = key.parse::<usize>().unwrap_or(usize::MAX);
        let result = match choice {
            GitChoice::Snippet => return self.insert_snippet(key, None, window, cx),
            GitChoice::BlameLine => return self.open_annotation(key, window, cx),
            GitChoice::SshTerminal
            | GitChoice::SshHost
            | GitChoice::SshDir
            | GitChoice::Plugin
            | GitChoice::PluginRun
            | GitChoice::AssistantConsent
            | GitChoice::AssistantSetup
            | GitChoice::Update
            | GitChoice::Module
            | GitChoice::Template(_) => unreachable!(),
            GitChoice::MergeHow => return self.run_merge(key, window, cx),
            GitChoice::RebaseHow => return self.run_rebase(window, cx),
            GitChoice::DropHow => {
                let Some(branch) = self.merge_target.take() else {
                    return;
                };
                return match key {
                    "rebase" => self.rebase_onto(&branch, window, cx),
                    _ => self.merge_branch(&branch, window, cx),
                };
            }
            GitChoice::StashApply => gitops::stash_apply(&root, index, false),
            GitChoice::StashPop => gitops::stash_apply(&root, index, true),
            GitChoice::StashDrop => gitops::stash_drop(&root, index),
            GitChoice::StashShow => {
                let patch = gitops::stash_show(&root, index);
                let commit = fake_commit(format!("stash@{{{index}}}"));
                let log = Task::ready(vec![(commit, patch)]);
                return self.show_in_commit(format!("stash@{{{index}}}"), false, log, window, cx);
            }
            GitChoice::TagDelete => gitops::delete_tag(&root, key),
            GitChoice::TagPush => {
                let task = gitops::push_tags((key != "*").then_some(key));
                return match task {
                    Ok(task) => self.run_task(task, cx),
                    Err(error) => self.report(format!("Git : {error}"), cx),
                };
            }
            GitChoice::BranchDelete => {
                let merged = gitops::branch_states(&root)
                    .into_iter()
                    .any(|(name, _, merged)| name == key && merged);
                gitops::delete_branch(&root, key, !merged)
            }
            GitChoice::BranchRename => {
                return self.ask_text(
                    GitAsk::RenameBranch(key.to_owned()),
                    "Nouveau nom de la branche…",
                    key.to_owned(),
                    window,
                    cx,
                );
            }
            GitChoice::BisectGood => gitops::bisect_start(&root, "HEAD", key),
            GitChoice::Compare => {
                let other = key.to_owned();
                let top = root;
                let log = cx.background_spawn(async move {
                    gitops::compare(&top, &other).unwrap_or_default()
                });
                let title = format!("Branche actuelle (←) et {key} (→)");
                return self.show_in_commit(title, true, log, window, cx);
            }
            GitChoice::CompareFile => {
                let Some(path) = self
                    .tabs
                    .get(self.active)
                    .map(|t| t.document.path().to_path_buf())
                else {
                    return;
                };
                let name = path
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned();
                let (other, target, title) = (key.to_owned(), path, format!("{name} contre {key}"));
                let log = cx.background_spawn(async move {
                    let patch = gitops::file_against(&target, &other).unwrap_or_default();
                    vec![(
                        fake_commit(format!("{name} : ce qui change par rapport à {other}")),
                        patch,
                    )]
                });
                return self.show_in_commit(title, false, log, window, cx);
            }
            GitChoice::Reflog => {
                self.branch_from = Some(key.to_owned());
                return self.show_palette(
                    Palette::path,
                    (Mode::BranchAt, String::new()),
                    window,
                    cx,
                );
            }
            GitChoice::RestoreFile => match self.active_path() {
                Some(path) => gitops::restore_file_from(&path, key)
                    .map(|()| "Fichier restauré (prêt à valider)".to_owned()),
                None => Err("aucun fichier ouvert".into()),
            },
            GitChoice::ForcePush => return self.run_task(gitops::force_push(), cx),
            GitChoice::TrackRemote => gitops::track_branch(&root, key),
            GitChoice::WorktreeOpen => {
                return self.open_repository(std::path::PathBuf::from(key), cx);
            }
            GitChoice::WorktreeRemove => gitops::remove_worktree(&root, Path::new(key)),
        };
        self.after_git(result, window, cx);
        self.refresh_git(cx);
    }

    /// Un texte saisi pour une demande de [`GitAsk`].
    pub(super) fn asked(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ask) = self.git_ask.take() else {
            return;
        };
        match ask {
            GitAsk::SshManualTerminal => return self.ssh_terminal_chosen(text.trim(), window, cx),
            GitAsk::SshManualOpen => return self.ssh_host_chosen(text.trim(), window, cx),
            GitAsk::RemotePath => return self.ssh_path_typed(text.trim(), window, cx),
            GitAsk::RemoteCommand => return self.remote_run(text, cx),
            GitAsk::PluginName => return self.plugin_named(text, window, cx),
            GitAsk::Template => return self.create_from_template(text, window, cx),
            GitAsk::AssistantAsk => {
                return self.assistant_start(
                    assistant::Job::Ask(text.trim().to_owned()),
                    window,
                    cx,
                );
            }
            GitAsk::AssistantEdit => {
                return self.assistant_start(
                    assistant::Job::Edit(text.trim().to_owned()),
                    window,
                    cx,
                );
            }
            ask @ (GitAsk::AssistantEndpoint
            | GitAsk::AssistantModel
            | GitAsk::AssistantKeyEnv
            | GitAsk::AssistantKey) => return self.assistant_setting_typed(&ask, text, cx),
            _ => {}
        }
        let Some(root) = self.root.clone() else {
            return;
        };
        let result = match ask {
            GitAsk::Stash => gitops::stash_push(&root, text),
            GitAsk::Worktree => match gitops::add_worktree(&root, text) {
                Ok(path) => {
                    self.report(format!("Arbre de travail {}", path.display()), cx);
                    return self.open_repository(path, cx);
                }
                Err(error) => Err(error),
            },
            GitAsk::SshManualTerminal
            | GitAsk::SshManualOpen
            | GitAsk::RemotePath
            | GitAsk::RemoteCommand
            | GitAsk::PluginName
            | GitAsk::AssistantAsk
            | GitAsk::AssistantEdit
            | GitAsk::AssistantEndpoint
            | GitAsk::AssistantModel
            | GitAsk::AssistantKeyEnv
            | GitAsk::AssistantKey
            | GitAsk::Template => return,
            GitAsk::TagAt(target) => gitops::create_tag(&root, text, &target, ""),
            GitAsk::RenameBranch(old) => gitops::rename_branch(&root, &old, text),
            GitAsk::Reword { hash, body } => {
                let message = if body.is_empty() {
                    text.to_owned()
                } else {
                    format!("{text}\n\n{body}")
                };
                let result = gitops::rewrite(&root, &hash, &Rewrite::Reword(message));
                self.after_git(result, window, cx);
                self.reload_history(cx);
                return self.refresh_git(cx);
            }
        };
        self.after_git(result, window, cx);
        self.refresh_git(cx);
        self.reload_history(cx);
    }

    // — Depuis la vue Commit —

    pub(super) fn rewrite_commit(
        &mut self,
        hash: &str,
        op: Rewrite,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(root) = self.repository(cx) else {
            return;
        };
        let result = gitops::rewrite(&root, hash, &op);
        self.after_git(result, window, cx);
        self.reload_history(cx);
        self.refresh_git(cx);
    }

    pub(super) fn reword_commit(
        &mut self,
        hash: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(root) = self.repository(cx) else {
            return;
        };
        match gitops::message(&root, hash) {
            Ok((subject, body)) => self.ask_text(
                GitAsk::Reword {
                    hash: hash.to_owned(),
                    body,
                },
                "Nouveau titre du commit…",
                subject,
                window,
                cx,
            ),
            Err(error) => self.report(format!("Git : {error}"), cx),
        }
    }

    /// Ouvre l'éditeur du rebase interactif depuis `hash`.
    pub(super) fn start_interactive(&mut self, hash: &str, cx: &mut Context<Self>) {
        let Some(root) = self.repository_quiet() else {
            return self.report("Enregistrez d'abord les fichiers modifiés (⌥⌘S)", cx);
        };
        match gitops::plan_commits(&root, hash) {
            Ok(commits) if commits.len() > 1 => {
                if let Some((view, _)) = &self.commit {
                    view.update(cx, |view, cx| view.start_plan(commits, cx));
                }
            }
            Ok(_) => self.report("Un seul commit : rien à réordonner ni à fusionner", cx),
            Err(error) => self.report(format!("Git : {error}"), cx),
        }
    }

    pub(super) fn apply_plan(
        &mut self,
        first: &str,
        steps: Vec<(String, gitops::Plan)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(root) = self.repository(cx) else {
            return;
        };
        let result = gitops::rebase_plan(&root, first, &steps);
        self.after_git(result, window, cx);
        self.reload_history(cx);
        self.refresh_git(cx);
    }

    fn repository_quiet(&self) -> Option<PathBuf> {
        (!self.tabs.iter().any(|t| t.modified))
            .then(|| self.root.clone())
            .flatten()
    }

    pub(super) fn tag_commit(&mut self, hash: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.ask_text(
            GitAsk::TagAt(hash.to_owned()),
            "Nom de l'étiquette…",
            String::new(),
            window,
            cx,
        );
    }

    pub(super) fn reset_to(
        &mut self,
        hash: &str,
        mode: Reset,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(root) = self.repository(cx) else {
            return;
        };
        let result = gitops::reset(&root, hash, mode);
        self.after_git(result, window, cx);
        self.reload_history(cx);
        self.refresh_git(cx);
    }
}

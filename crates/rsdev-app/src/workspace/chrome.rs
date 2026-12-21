//! Ce qu'on fait avec l'habillage : panneaux, thème, palettes d'actions et mémoire de session.

use std::path::Path;

use rsdev_core::state::{Session, State};

use super::*;
use crate::palette::Command;

/// Les actions proposées par « Chercher partout », avec leur raccourci.
pub(super) fn commands() -> Vec<(&'static str, &'static str, Box<dyn Action>)> {
    fn entry(
        name: &'static str,
        keys: &'static str,
        action: impl Action,
    ) -> (&'static str, &'static str, Box<dyn Action>) {
        (name, keys, Box::new(action))
    }
    vec![
        entry("Ouvrir un dossier…", "⌘O", OpenFolder),
        entry("Ouvrir dans une nouvelle fenêtre…", "⇧⌘O", NewWindow),
        entry("Nouveau fichier…", "⌘N", NewFile),
        entry("Renommer le fichier…", "⌥⇧F6", MoveFile),
        entry("Enregistrer", "⌘S", Save),
        entry("Tout enregistrer", "⌥⌘S", SaveAll),
        entry("Fermer l'onglet", "⌘W", CloseTab),
        entry("Aller au fichier…", "⌘P", FindFile),
        entry("Fichiers récents…", "⌘E", RecentFiles),
        entry("Aller à la ligne…", "⌘L", GoToLine),
        entry("Aller au symbole…", "⌥⌘O", FindSymbol),
        entry("Structure du fichier…", "⌘F12", FileStructure),
        entry("Chercher dans le projet…", "⇧⌘F", FindText),
        entry(
            "Chercher dans tous les projets ouverts…",
            "⌥⇧⌘F",
            FindEverywhere,
        ),
        entry("TODO et FIXME du projet…", "⇧⌘T", FindTodos),
        entry("Scinder l'éditeur (ou réunir)", "⌘\\", SplitEditor),
        entry("Aller aux implémentations", "⌥⌘B", FindImplementations),
        entry("Qui appelle cette fonction", "⌃⌥H", FindCallers),
        entry("Envoyer la requête HTTP du curseur", "⌥⌘↩", SendRequest),
        entry("Agrandir le code", "⌘+", ZoomIn),
        entry("Réduire le code", "⌘-", ZoomOut),
        entry("Taille du code d'origine", "", ZoomReset),
        entry(
            "Formater à l'enregistrement (activer ou non)",
            "",
            ToggleFormatOnSave,
        ),
        entry("Point d'arrêt : condition…", "⇧⌘F8", BreakpointCondition),
        entry("Git : récupérer (fetch)", "", GitFetch),
        entry("Git : mettre à jour (pull)", "", GitPull),
        entry("Git : envoyer (push)", "⇧⌘K", GitPush),
        entry("Problème suivant", "F2", NextProblem),
        entry("Problème précédent", "⇧F2", PreviousProblem),
        entry("Nouveau brouillon…", "⇧⌘N", NewScratch),
        entry(
            "Enregistrement automatique (activer ou non)",
            "",
            ToggleAutosave,
        ),
        entry("Historique local du fichier…", "", LocalHistory),
        entry("Poser ou retirer un marque-page", "F3", ToggleBookmark),
        entry("Marque-pages du projet…", "⌘F3", ShowBookmarks),
        entry("Git : cloner un dépôt…", "", GitClone),
        entry("Git : fusionner une branche…", "", GitMerge),
        entry("Git : rebase sur une branche…", "", GitRebase),
        entry("Git : modification suivante", "⌃⌥⇧↓", NextChange),
        entry("Git : modification précédente", "⌃⌥⇧↑", PreviousChange),
        entry("Git : annuler la modification", "⌥⌘Z", RevertChange),
        entry("Git : mettre de côté sous un nom…", "", GitStashNamed),
        entry("Git : reprendre une mise de côté…", "", GitStashApply),
        entry(
            "Git : reprendre et retirer une mise de côté…",
            "",
            GitStashPop,
        ),
        entry("Git : voir une mise de côté…", "", GitStashShow),
        entry("Git : supprimer une mise de côté…", "", GitStashDrop),
        entry("Git : défaire le dernier commit", "", GitUndoCommit),
        entry("Git : retrouver un état passé (reflog)…", "", GitReflog),
        entry(
            "Git : restaurer ce fichier depuis un commit…",
            "",
            GitRestoreFile,
        ),
        entry("Git : comparer avec une branche…", "", GitCompare),
        entry(
            "Git : comparer ce fichier avec une branche…",
            "",
            GitCompareFile,
        ),
        entry("Git : poser une étiquette…", "", GitTagCreate),
        entry("Git : supprimer une étiquette…", "", GitTagDelete),
        entry("Git : envoyer des étiquettes…", "", GitTagPush),
        entry("Git : supprimer une branche…", "", GitBranchDelete),
        entry("Git : renommer une branche…", "", GitBranchRename),
        entry(
            "Git : envoyer en forçant (avec protection)…",
            "",
            GitForcePush,
        ),
        entry("Git : chercher un défaut (bisect)…", "", GitBisectStart),
        entry("Git : bisect, ce commit est bon", "", GitBisectGood),
        entry("Git : bisect, ce commit est mauvais", "", GitBisectBad),
        entry("Git : bisect, passer ce commit", "", GitBisectSkip),
        entry("Git : bisect, terminer", "", GitBisectEnd),
        entry(
            "Git : récupérer une branche distante…",
            "",
            GitCheckoutRemote,
        ),
        entry("Git : commits à envoyer", "", GitOutgoing),
        entry("Git : commits à recevoir", "", GitIncoming),
        entry("Git : ouvrir un arbre de travail…", "", GitWorktreeOpen),
        entry("Git : nouvel arbre de travail…", "", GitWorktreeAdd),
        entry("Git : retirer un arbre de travail…", "", GitWorktreeRemove),
        entry("Git : historique du fichier", "", FileHistory),
        entry("Git : historique de la sélection", "", SelectionHistory),
        entry("Aller au type", "⌃⇧B", GoToType),
        entry("Élargir la sélection", "⌥↑", ExpandSelection),
        entry("Rétrécir la sélection", "⌥↓", ShrinkSelection),
        entry("Types inférés (afficher ou non)", "", ToggleHints),
        entry("Fichier lié (gabarit, style, test)", "⌃⌘↑", OpenRelated),
        entry("Commenter ou décommenter", "⌘/", ToggleComment),
        entry("Dupliquer la ligne", "⌘D", DuplicateLine),
        entry(
            "Sélectionner l'occurrence suivante",
            "⌃G",
            SelectNextOccurrence,
        ),
        entry(
            "Sélectionner toutes les occurrences",
            "⌃⌘G",
            SelectAllOccurrences,
        ),
        entry("Insérer un extrait de code…", "⌃J", InsertSnippet),
        entry("Supprimer la ligne", "⌃⇧K", DeleteLine),
        entry("Monter la ligne", "⌥⇧⌘↑", MoveLineUp),
        entry("Descendre la ligne", "⌥⇧⌘↓", MoveLineDown),
        entry("Git : abandonner la fusion ou le rebase", "", GitAbortMerge),
        entry("Git : résoudre les conflits", "", GitResolveConflicts),
        entry("Git : terminer la fusion ou le rebase", "", GitContinue),
        entry("Git : mettre de côté (stash)", "", GitStash),
        entry("Git : reprendre (stash pop)", "", GitUnstash),
        entry("Remplacer dans le projet…", "⇧⌘H", ReplaceInFiles),
        entry("Aperçu Markdown", "⇧⌘M", TogglePreview),
        entry("Retour", "⌥⌘←", GoBack),
        entry("Avancer", "⌥⌘→", GoForward),
        entry("Actions rapides", "⌥⏎", CodeActions),
        entry("Renommer le symbole…", "⇧F6", Rename),
        entry("Trouver les usages", "⌥F7", FindUsages),
        entry("Reformater le fichier", "⌥⌘L", Format),
        entry("Commit et historique", "⌘K", ToggleCommit),
        entry("Branches…", "⇧⌘B", Branches),
        entry("Lancer", "⌘R", RunFirst),
        entry("Lancer tous les tests", "⌃R", RunTests),
        entry(
            "Sécurité : dépendances, failles et audit",
            "",
            ToggleSecurity,
        ),
        entry(
            "Panneau Qualité : outils, propositions, analyse",
            "",
            ToggleQuality,
        ),
        entry("Sécurité : réanalyser le projet", "", SecurityRescan),
        entry(
            "Sécurité : chercher les failles connues",
            "",
            SecurityVulnerabilities,
        ),
        entry("Sécurité : chercher les mises à jour", "", SecurityUpdates),
        entry("Sécurité : copier le rapport", "", SecurityReport),
        entry("Sécurité : exporter le SBOM (CycloneDX)", "", SecuritySbom),
        entry("Sécurité : exporter en SARIF", "", SecuritySarif),
        entry(
            "Sécurité : chercher les secrets dans l'historique Git",
            "",
            SecurityHistory,
        ),
        entry(
            "Sécurité : écrire les licences tierces",
            "",
            SecurityNotices,
        ),
        entry(
            "Qualité : corriger le fichier (linter + formatage)",
            "",
            QualityFix,
        ),
        entry(
            "Qualité : analyser le fichier avec le linter",
            "",
            QualityLint,
        ),
        entry(
            "Qualité : formater tout le projet",
            "",
            QualityFormatProject,
        ),
        entry("Qualité : analyser tout le projet", "", QualityCheckProject),
        entry("Qualité : corriger tout le projet", "", QualityFixProject),
        entry(
            "Corriger à l'enregistrement (activer ou non)",
            "",
            ToggleFixOnSave,
        ),
        entry("Analyse du linter (activer ou non)", "", ToggleLint),
        entry("Lancer le test sous le curseur", "⌃⇧R", RunTestAtCursor),
        entry("Déboguer", "⇧⌘D", StartDebug),
        entry("Point d'arrêt", "⌘F8", ToggleBreakpoint),
        entry("Arrêter le débogage", "⌘F2", StopDebug),
        entry("Panneau Projet", "⌘1", ToggleSidebar),
        entry("Panneau Exécution", "⌘J", TogglePanel),
        entry("Choisir la commande à lancer…", "⌃⌥R", ChooseTask),
        entry("Réglages…", "⌘,", ShowSettings),
        entry("Conteneurs Docker", "", ShowDocker),
        entry("Pull requests et issues GitHub", "", ShowGithub),
        entry("Pods Kubernetes", "", ShowKube),
        entry(
            "Git : annoter le fichier (blame, teinte d'ancienneté)",
            "",
            ToggleAnnotation,
        ),
        entry(
            "Git : annotation colorée par auteur ou par ancienneté",
            "",
            ToggleAnnotateMode,
        ),
        entry(
            "Git : montrer le commit de la ligne du curseur",
            "",
            ShowLineCommit,
        ),
        entry(
            "Git : copier le hash du commit de la ligne",
            "",
            CopyLineHash,
        ),
        entry(
            "Git : parcourir l'annotation du fichier…",
            "",
            BrowseAnnotation,
        ),
        entry("SSH : ouvrir un terminal sur un hôte…", "", SshTerminal),
        entry("SSH : ouvrir un dossier distant…", "", SshOpenFolder),
        entry(
            "SSH : terminal sur le serveur, dans ce projet",
            "",
            RemoteTerminal,
        ),
        entry("SSH : recevoir les changements du serveur", "", RemotePull),
        entry("SSH : tout envoyer au serveur", "", RemotePushAll),
        entry("SSH : lancer une commande sur le serveur…", "", RemoteRun),
        entry("Greffons : gérer, créer, recharger…", "", PluginsManage),
        entry("Greffons : lancer une commande…", "", PluginsRun),
        entry("Kiln : chercher une mise à jour", "", CheckUpdate),
        entry("Kiln : installer la mise à jour prête", "", InstallUpdate),
        entry(
            "Kiln : activer ou couper la recherche de mise à jour au démarrage",
            "",
            ToggleUpdateCheck,
        ),
        entry(
            "Outils des langages : vérifier et installer…",
            "",
            ShowTools,
        ),
        entry(
            "Nouveau à partir d'un modèle (composant, service, classe…)",
            "",
            NewFromTemplate,
        ),
        entry("Projet : technologies et modules détectés", "", ShowStack),
        entry("Créer le test du fichier ouvert", "", CreateTest),
        entry(
            "Assistant : expliquer la sélection (ou le fichier)",
            "",
            AssistantExplain,
        ),
        entry(
            "Assistant : poser une question sur la sélection…",
            "",
            AssistantAsk,
        ),
        entry("Assistant : modifier la sélection…", "", AssistantEdit),
        entry(
            "Assistant : proposer un message de commit",
            "",
            AssistantCommit,
        ),
        entry(
            "Assistant : régler le fournisseur, la clé et l'accord…",
            "",
            AssistantSetup,
        ),
        entry("Couverture de code : mesurer", "", RunCoverage),
        entry("Couverture de code : effacer", "", ClearCoverage),
        entry(
            "Base de données (PostgreSQL, MySQL, SQL Server)…",
            "",
            ShowPostgres,
        ),
        entry(
            "Paramètres de la fonction appelée",
            "⇧⌘Espace",
            ShowParameters,
        ),
        entry("Fermer les autres onglets", "", CloseOtherTabs),
        entry("Fermer tous les onglets", "", CloseAllTabs),
        entry("Rouvrir le dernier fichier fermé", "⌥⌘T", ReopenTab),
        entry("Panneau Services", "⌘8", ToggleServices),
        entry("Dépôts des projets ouverts", "⌘9", ShowRepositories),
        entry("Panneau Problèmes", "⌘6", ToggleProblems),
        entry("Terminal", "⌃`", ToggleTerminal),
        entry("Thème clair ou sombre", "", ToggleTheme),
        entry("Quitter Kiln", "⌘Q", Quit),
    ]
}

impl Workspace {
    pub(crate) fn toggle_sidebar(&mut self, cx: &mut Context<Self>) {
        // La vue Commit masque le projet : y revenir le remontre.
        if self.commit.take().is_some() {
            self.sidebar = true;
        } else {
            self.sidebar = !self.sidebar;
        }
        self.persist(cx);
        cx.notify();
    }

    pub(super) fn toggle_panel(&mut self, panel: Panel, cx: &mut Context<Self>) {
        self.commit = None;
        self.panel = (self.panel != Some(panel)).then_some(panel);
        if self.panel == Some(Panel::Services) {
            self.services.update(cx, |services, cx| services.open(cx));
        }
        if self.panel == Some(Panel::Quality) {
            self.quality_view.update(cx, |quality, cx| quality.open(cx));
        }
        if self.panel == Some(Panel::Security) {
            self.security.update(cx, |security, cx| security.open(cx));
        }
        cx.notify();
    }

    pub(super) fn collapse_all(&mut self, cx: &mut Context<Self>) {
        self.expanded.clear();
        self.refresh_tree(cx);
    }

    pub(super) fn toggle_theme(&mut self, cx: &mut Context<Self>) {
        self.set_light(cx.theme().is_dark(), cx);
        cx.refresh_windows();
    }

    pub(super) fn problem_count(&self) -> usize {
        use lsp_types::DiagnosticSeverity as Severity;
        self.servers
            .values()
            .flat_map(|s| s.diagnostics.values().flatten())
            .chain(self.lint.values().flatten())
            .filter(|d| matches!(d.severity, Some(Severity::ERROR | Severity::WARNING)))
            .count()
    }

    pub(super) fn open_commands(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let commands: Vec<Command> = commands()
            .into_iter()
            .map(|(name, keys, _)| Command { name, keys })
            .collect();
        let root = self.root.clone().unwrap_or_default();
        self.show_palette(Palette::commands, (commands, root), window, cx);
    }

    pub(super) fn run_command(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some((_, _, action)) = commands().into_iter().nth(ix) else {
            return;
        };
        self.focus_editor(window, cx);
        // Après la fermeture de la palette, quand le focus est revenu dans la fenêtre.
        window.defer(cx, move |window, cx| window.dispatch_action(action, cx));
    }

    pub(super) fn open_recent(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(root) = self.root.clone() else {
            return;
        };
        // Le fichier actif est placé en dernier : Entrée revient au précédent.
        let mut files = self.recent_files.clone();
        if let Some(tab) = self.tabs.get(self.active)
            && files.first().is_some_and(|p| p == tab.document.path())
        {
            files.rotate_left(1);
        }
        self.show_palette(Palette::recent, (files, root), window, cx);
    }

    pub(super) fn ask_line(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.tabs.is_empty() {
            return;
        }
        self.show_palette(Palette::path, (Mode::Line, String::new()), window, cx);
    }

    /// « ligne » ou « ligne:colonne », à partir de 1.
    pub(super) fn go_to_line(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        let mut parts = text.split(':').map(|p| p.trim().parse::<u32>().ok());
        let Some(Some(line)) = parts.next() else {
            return self.report("Numéro de ligne attendu", cx);
        };
        let column = parts.next().flatten().unwrap_or(1);
        if let Some(tab) = self.tabs.get(self.active) {
            let path = tab.document.path().to_path_buf();
            let at = (line.saturating_sub(1), column.saturating_sub(1));
            self.open_at(path, Some(at), window, cx);
        }
    }

    /// Branche la mémoire sur un fichier. Les tests n'en ont pas : ils n'écrivent rien.
    pub(crate) fn use_store(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        self.state = State::load(&path);
        self.load_plugins();
        self.store = Some(path);
        self.sidebar = !self.state.hide_sidebar;
        self.apply_theme(window, cx);
        crate::lsp::HINTS.store(!self.state.hide_hints, std::sync::atomic::Ordering::Relaxed);
        match self.root.clone() {
            Some(root) => self.restore(&root, window, cx),
            None => cx.notify(),
        }
    }

    /// Rouvre les onglets et les points d'arrêt laissés dans ce dossier.
    pub(super) fn restore(&mut self, root: &Path, window: &mut Window, cx: &mut Context<Self>) {
        let session = self.state.sessions.get(root).cloned().unwrap_or_default();
        self.breakpoints = session.breakpoints;
        self.conditions = session.conditions;
        self.bookmarks = session.bookmarks;
        let active = session.tabs.get(session.active).cloned();
        for path in session.tabs.iter().filter(|p| p.is_file()) {
            self.open_file(path.clone(), window, cx);
        }
        if let Some(ix) = self
            .tabs
            .iter()
            .position(|t| Some(t.document.path()) == active.as_deref())
        {
            self.activate(ix, window, cx);
        }
        if let Some(store) = &self.store {
            let mut saved = State::load(store);
            saved.opened(root);
            if let Err(error) = saved.save(store) {
                self.report(format!("Réglages non enregistrés : {error}"), cx);
            }
            self.state = saved;
        }
        self.persist(cx);
    }

    pub(super) fn persist(&mut self, cx: &mut Context<Self>) {
        let Some(store) = self.store.clone() else {
            return;
        };
        let previous = State::load(&store);
        let mut state = previous.clone();
        state.hide_sidebar = !self.sidebar;
        state
            .tools_offered
            .extend(self.state.tools_offered.iter().cloned());
        state.no_update_check = self.state.no_update_check;
        state.trusted_plugins = self.state.trusted_plugins.clone();
        state.assistant = self.state.assistant.clone();
        if let Some(root) = &self.root {
            state.sessions.insert(
                root.clone(),
                Session {
                    tabs: self
                        .tabs
                        .iter()
                        .map(|t| t.document.path().to_path_buf())
                        .collect(),
                    active: self.active,
                    breakpoints: self.breakpoints.clone(),
                    conditions: self.conditions.clone(),
                    bookmarks: self.bookmarks.clone(),
                },
            );
        }
        if (state != previous || !store.exists())
            && let Err(error) = state.save(&store)
        {
            self.report(format!("Réglages non enregistrés : {error}"), cx);
        }
        self.state = state;
    }
}

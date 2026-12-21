//! La fenêtre : l'arbre à gauche, les onglets et l'éditeur à droite, la sortie des commandes en bas.

use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    path::{Path, PathBuf},
    rc::Rc,
    sync::Arc,
};

use futures::StreamExt as _;

use gpui_kit::component::{
    ActiveTheme as _, GlobalState, IconName, Sizable as _, TitleBar,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::{
        Editor, EditorState, GoToDefinition, GutterDecorationCollection, Input, InputEvent,
        InputState, Position,
    },
    list::ListItem,
    menu::AppMenuBar,
    resizable::{h_resizable, resizable_panel, v_resizable},
    tree::{TreeEvent, TreeState, tree},
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use rsdev_core::{
    document::{Document, Error},
    git,
    language::language_for,
    lsp::{self, Client, uri},
    state::State,
};
use serde_json::json;

use crate::{
    commit::{CommitEvent, CommitView},
    docker_view::{Docker, DockerEvent},
    frame,
    github_view::{Github, GithubEvent},
    kube_view::{Kube, KubeEvent},
    lsp::Provider,
    palette::{Mode, Palette, PaletteEvent},
    quality_view::{Quality, QualityEvent},
    replace_view::{Replace, ReplaceEvent},
    repositories_view::{Repositories, RepositoriesEvent},
    runner::{Runner, RunnerEvent},
    security_view::{Security, SecurityCommand, SecurityEvent},
    services_model::ServicesEvent,
    services_view::Services,
    terminal::TerminalView,
    tests_view::{Tests, TestsEvent},
};

mod annotate;
mod assistant;
mod bookmarks;
mod branches;
mod chrome;
mod comfort;
mod context;
mod coverage;
mod debugger;
mod files;
mod gitmore;
mod gutter;
mod lines;
mod local_history;
mod merging;
mod navigate;
mod operations;
mod plugins;
mod projects;
mod quality;
mod refactor;
mod replacing;
mod server;
mod settings;
mod signature;
mod split;
mod ssh;
mod structure;
mod templates;
mod terminals;
mod testing;
#[cfg(test)]
mod tests;
mod tools;
mod updates;
mod view;
mod viewers;

pub use projects::{ProjectTab, WorkspaceEvent};

actions!(
    rsdev,
    [
        ToggleCommit,
        GoBack,
        GoForward,
        FindSymbol,
        FileStructure,
        ToggleProblems,
        NewFile,
        MoveFile,
        Branches,
        ToggleBreakpoint,
        BreakpointCondition,
        ToggleSidebar,
        RunTests,
        ToggleSecurity,
        ToggleQuality,
        SecurityRescan,
        SecurityVulnerabilities,
        SecurityUpdates,
        SecurityReport,
        SecuritySbom,
        SecuritySarif,
        SecurityHistory,
        SecurityNotices,
        QualityFix,
        QualityLint,
        QualityFormatProject,
        QualityCheckProject,
        QualityFixProject,
        RunTestAtCursor,
        ToggleServices,
        NewWindow,
        NextProject,
        TreeNewFile,
        NewFromTemplate,
        ShowStack,
        CreateTest,
        TreeCreateTest,
        TreeRename,
        TreeCopyPath,
        TreeReveal,
        TreeDelete,
        FindTodos,
        ReplaceInFiles,
        TogglePreview,
        PreviousProject,
        ToggleTheme,
        SearchEverywhere,
        RecentFiles,
        GoToLine,
        StartDebug,
        Resume,
        StepOver,
        StepInto,
        StepOut,
        StopDebug,
        SaveAll,
        FindUsages,
        Rename,
        Format,
        CodeActions,
        ZoomIn,
        ZoomOut,
        ZoomReset,
        ToggleFormatOnSave,
        ToggleFixOnSave,
        ToggleLint,
        SplitEditor,
        FindImplementations,
        FindCallers,
        SendRequest,
        GitMerge,
        GitRebase,
        GitClone,
        OpenRelated,
        ToggleComment,
        DuplicateLine,
        SelectNextOccurrence,
        SelectAllOccurrences,
        InsertSnippet,
        DeleteLine,
        MoveLineUp,
        MoveLineDown,
        NextChange,
        PreviousChange,
        RevertChange,
        ExpandSelection,
        ShrinkSelection,
        ToggleHints,
        FileHistory,
        SelectionHistory,
        GoToType,
        GitStashNamed,
        GitStashApply,
        GitStashPop,
        GitStashDrop,
        GitStashShow,
        GitTagCreate,
        GitTagDelete,
        GitTagPush,
        GitBranchDelete,
        GitBranchRename,
        GitUndoCommit,
        GitReflog,
        GitRestoreFile,
        GitCompare,
        GitCompareFile,
        GitBisectStart,
        GitBisectGood,
        GitBisectBad,
        GitBisectSkip,
        GitBisectEnd,
        GitForcePush,
        GitCheckoutRemote,
        GitOutgoing,
        GitIncoming,
        GitWorktreeOpen,
        GitWorktreeAdd,
        GitWorktreeRemove,
        TreeIgnore,
        GitAbortMerge,
        GitResolveConflicts,
        GitContinue,
        GitStash,
        GitUnstash,
        LocalHistory,
        ToggleBookmark,
        ShowBookmarks,
        NextProblem,
        PreviousProblem,
        NewScratch,
        ToggleAutosave,
        ShowSettings,
        ShowParameters,
        ShowDocker,
        ShowGithub,
        ShowKube,
        SshTerminal,
        SshOpenFolder,
        RemoteTerminal,
        RemotePull,
        RemotePushAll,
        RemoteRun,
        PluginsManage,
        PluginsRun,
        AssistantExplain,
        AssistantAsk,
        AssistantEdit,
        AssistantCommit,
        AssistantSetup,
        CheckUpdate,
        ShowTools,
        InstallUpdate,
        ToggleUpdateCheck,
        ToggleAnnotation,
        ToggleAnnotateMode,
        ShowLineCommit,
        CopyLineHash,
        BrowseAnnotation,
        RunCoverage,
        ClearCoverage,
        ShowPostgres,
        CloseOtherTabs,
        CloseAllTabs,
        ReopenTab,
        ChooseTask,
        ShowRepositories,
        FindEverywhere,
        GitFetch,
        GitPull,
        GitPush
    ]
);
actions!(
    rsdev,
    [
        OpenFolder,
        Save,
        CloseTab,
        Quit,
        FindFile,
        FindText,
        RunFirst,
        TogglePanel,
        ToggleTerminal
    ]
);

const CONTEXT: &str = "RSDev";

const MAC: bool = cfg!(target_os = "macos");

pub fn bind_keys(cx: &mut App) {
    // GPUI garde ces textes : ils sont écrits une fois, au démarrage.
    let key = |mac_keys: &str| -> &'static str {
        rsdev_core::platform::key_binding(mac_keys, MAC).leak()
    };
    cx.bind_keys([
        KeyBinding::new(key("cmd-o"), OpenFolder, Some(CONTEXT)),
        KeyBinding::new(key("cmd-0"), ToggleCommit, Some(CONTEXT)),
        KeyBinding::new(key("cmd-k"), ToggleCommit, Some(CONTEXT)),
        KeyBinding::new(key("alt-cmd-s"), SaveAll, Some(CONTEXT)),
        KeyBinding::new(key("alt-f7"), FindUsages, Some(CONTEXT)),
        KeyBinding::new(key("alt-cmd-b"), FindImplementations, Some(CONTEXT)),
        KeyBinding::new(key("ctrl-alt-h"), FindCallers, Some(CONTEXT)),
        KeyBinding::new(key("shift-f6"), Rename, Some(CONTEXT)),
        KeyBinding::new(key("f2"), NextProblem, Some(CONTEXT)),
        KeyBinding::new(key("shift-f2"), PreviousProblem, Some(CONTEXT)),
        KeyBinding::new(key("cmd-shift-n"), NewScratch, Some(CONTEXT)),
        KeyBinding::new(key("alt-cmd-l"), Format, Some(CONTEXT)),
        KeyBinding::new(key("alt-enter"), CodeActions, Some(CONTEXT)),
        KeyBinding::new(key("alt-cmd-left"), GoBack, Some(CONTEXT)),
        KeyBinding::new(key("alt-cmd-right"), GoForward, Some(CONTEXT)),
        KeyBinding::new(key("alt-cmd-o"), FindSymbol, Some(CONTEXT)),
        KeyBinding::new(key("cmd-f12"), FileStructure, Some(CONTEXT)),
        KeyBinding::new(key("cmd-6"), ToggleProblems, Some(CONTEXT)),
        KeyBinding::new(key("cmd-n"), NewFile, Some(CONTEXT)),
        KeyBinding::new(key("alt-shift-f6"), MoveFile, Some(CONTEXT)),
        KeyBinding::new(key("cmd-shift-b"), Branches, Some(CONTEXT)),
        KeyBinding::new(key("cmd-9"), ShowRepositories, Some(CONTEXT)),
        KeyBinding::new(key("cmd-shift-k"), GitPush, Some(CONTEXT)),
        KeyBinding::new(key("cmd-f8"), ToggleBreakpoint, Some(CONTEXT)),
        KeyBinding::new(key("cmd-shift-f8"), BreakpointCondition, Some(CONTEXT)),
        KeyBinding::new(key("cmd-shift-d"), StartDebug, Some(CONTEXT)),
        KeyBinding::new(key("f9"), Resume, Some(CONTEXT)),
        KeyBinding::new(key("f8"), StepOver, Some(CONTEXT)),
        KeyBinding::new(key("f7"), StepInto, Some(CONTEXT)),
        KeyBinding::new(key("shift-f8"), StepOut, Some(CONTEXT)),
        KeyBinding::new(key("cmd-f2"), StopDebug, Some(CONTEXT)),
        KeyBinding::new(key("cmd-1"), ToggleSidebar, Some(CONTEXT)),
        KeyBinding::new(key("cmd-8"), ToggleServices, Some(CONTEXT)),
        KeyBinding::new(key("cmd-shift-m"), TogglePreview, Some(CONTEXT)),
        KeyBinding::new(key("cmd-shift-t"), FindTodos, Some(CONTEXT)),
        KeyBinding::new(key("cmd-shift-h"), ReplaceInFiles, Some(CONTEXT)),
        KeyBinding::new(key("cmd-shift-o"), NewWindow, Some(CONTEXT)),
        KeyBinding::new(key("cmd-alt-]"), NextProject, Some(CONTEXT)),
        KeyBinding::new(key("cmd-alt-["), PreviousProject, Some(CONTEXT)),
        // Dans le terminal, ⌃R reste la recherche dans l'historique du shell.
        KeyBinding::new(key("ctrl-r"), RunTests, Some("RSDev && !Terminal")),
        KeyBinding::new(
            key("ctrl-shift-r"),
            RunTestAtCursor,
            Some("RSDev && !Terminal"),
        ),
        KeyBinding::new(key("cmd-shift-a"), SearchEverywhere, Some(CONTEXT)),
        KeyBinding::new(key("cmd-e"), RecentFiles, Some(CONTEXT)),
        KeyBinding::new(key("cmd-l"), GoToLine, Some(CONTEXT)),
        KeyBinding::new(key("cmd-s"), Save, Some(CONTEXT)),
        KeyBinding::new(key("f3"), ToggleBookmark, Some(CONTEXT)),
        KeyBinding::new(key("cmd-f3"), ShowBookmarks, Some(CONTEXT)),
        KeyBinding::new(key("cmd-="), ZoomIn, Some(CONTEXT)),
        KeyBinding::new(key("cmd-+"), ZoomIn, Some(CONTEXT)),
        KeyBinding::new(key("cmd--"), ZoomOut, Some(CONTEXT)),
        KeyBinding::new(key("cmd-\\"), SplitEditor, Some(CONTEXT)),
        KeyBinding::new(key("cmd-w"), CloseTab, Some(CONTEXT)),
        KeyBinding::new(key("cmd-q"), Quit, Some(CONTEXT)),
        KeyBinding::new(key("cmd-p"), FindFile, Some(CONTEXT)),
        KeyBinding::new(key("cmd-shift-f"), FindText, Some(CONTEXT)),
        KeyBinding::new(key("cmd-alt-shift-f"), FindEverywhere, Some(CONTEXT)),
        KeyBinding::new(key("cmd-r"), RunFirst, Some(CONTEXT)),
        KeyBinding::new(key("cmd-/"), ToggleComment, Some(CONTEXT)),
        KeyBinding::new(key("cmd-d"), DuplicateLine, Some(CONTEXT)),
        KeyBinding::new(key("ctrl-g"), SelectNextOccurrence, Some(CONTEXT)),
        KeyBinding::new(key("ctrl-j"), InsertSnippet, Some(CONTEXT)),
        KeyBinding::new(key("ctrl-cmd-g"), SelectAllOccurrences, Some(CONTEXT)),
        KeyBinding::new(key("ctrl-shift-k"), DeleteLine, Some(CONTEXT)),
        KeyBinding::new(key("cmd-alt-shift-up"), MoveLineUp, Some(CONTEXT)),
        KeyBinding::new(key("cmd-alt-shift-down"), MoveLineDown, Some(CONTEXT)),
        // L'éditeur prend ce raccourci pour remplacer dans le fichier : il reste à la recherche
        // dans le projet, comme dans les IDE JetBrains.
        KeyBinding::new(key("cmd-shift-f"), FindText, Some("Input")),
        KeyBinding::new(key("ctrl-alt-shift-down"), NextChange, Some(CONTEXT)),
        KeyBinding::new(key("ctrl-alt-shift-up"), PreviousChange, Some(CONTEXT)),
        KeyBinding::new(key("cmd-alt-z"), RevertChange, Some(CONTEXT)),
        KeyBinding::new(key("alt-up"), ExpandSelection, Some("RSDev > Input")),
        KeyBinding::new(key("alt-down"), ShrinkSelection, Some("RSDev > Input")),
        KeyBinding::new(key("cmd-b"), GoToDefinition, Some("Input")),
        KeyBinding::new(key("ctrl-shift-b"), GoToType, Some(CONTEXT)),
        KeyBinding::new(key("ctrl-cmd-up"), OpenRelated, Some(CONTEXT)),
        KeyBinding::new(key("cmd-shift-space"), ShowParameters, Some(CONTEXT)),
        KeyBinding::new(key("cmd-alt-t"), ReopenTab, Some(CONTEXT)),
        KeyBinding::new(key("cmd-,"), ShowSettings, Some(CONTEXT)),
        KeyBinding::new(key("ctrl-alt-r"), ChooseTask, Some(CONTEXT)),
        KeyBinding::new(key("cmd-alt-enter"), SendRequest, Some(CONTEXT)),
        KeyBinding::new(key("cmd-j"), TogglePanel, Some(CONTEXT)),
        KeyBinding::new(key("alt-f12"), ToggleTerminal, Some(CONTEXT)),
        KeyBinding::new(key("ctrl-`"), ToggleTerminal, Some(CONTEXT)),
    ]);
    cx.set_menus(menus());
    // Windows et Linux n'ont pas de barre système : la barre de titre la dessine d'après cette liste.
    GlobalState::global_mut(cx).set_app_menus(menus().into_iter().map(Menu::owned).collect());
    // Hors du Mac, ces raccourcis sont des touches Ctrl : le terminal doit les recevoir, pas l'application.
    if !MAC {
        cx.bind_keys(
            ('a'..='z')
                .map(|c| KeyBinding::new(format!("ctrl-{c}").leak(), NoAction, Some("Terminal"))),
        );
    }
}

/// La barre des menus : les actions rangées par usage, les rares dans des sous-menus.
fn menus() -> Vec<Menu> {
    fn a(name: &'static str, action: impl Action) -> MenuItem {
        MenuItem::action(name, action)
    }
    let sub =
        |name: &'static str, items: Vec<MenuItem>| MenuItem::submenu(Menu::new(name).items(items));
    vec![
        Menu::new("Kiln").items([
            a("Chercher une mise à jour…", CheckUpdate),
            a("Outils des langages…", ShowTools),
            a("Réglages…", ShowSettings),
            MenuItem::separator(),
            MenuItem::os_submenu("Services", SystemMenuType::Services),
            MenuItem::separator(),
            a("Quitter Kiln", Quit),
        ]),
        Menu::new("Fichier").items([
            a("Nouveau fichier…", NewFile),
            a("Nouveau brouillon…", NewScratch),
            MenuItem::separator(),
            a("Ouvrir un dossier…", OpenFolder),
            a("Ouvrir un dossier distant (SSH)…", SshOpenFolder),
            a("Ouvrir dans une nouvelle fenêtre…", NewWindow),
            a("Fichiers récents…", RecentFiles),
            a("Cloner un dépôt…", GitClone),
            MenuItem::separator(),
            a("Enregistrer", Save),
            a("Tout enregistrer", SaveAll),
            a("Enregistrement automatique", ToggleAutosave),
            a("Renommer le fichier…", MoveFile),
            a("Historique local…", LocalHistory),
            MenuItem::separator(),
            a("Fermer l'onglet", CloseTab),
            a("Fermer les autres onglets", CloseOtherTabs),
            a("Fermer tous les onglets", CloseAllTabs),
            a("Rouvrir le dernier onglet fermé", ReopenTab),
        ]),
        Menu::new("Édition").items([
            a("Commenter ou décommenter", ToggleComment),
            a("Dupliquer la ligne", DuplicateLine),
            a("Sélectionner l'occurrence suivante", SelectNextOccurrence),
            a("Sélectionner toutes les occurrences", SelectAllOccurrences),
            a("Insérer un extrait de code…", InsertSnippet),
            a("Supprimer la ligne", DeleteLine),
            a("Monter la ligne", MoveLineUp),
            a("Descendre la ligne", MoveLineDown),
            MenuItem::separator(),
            a("Élargir la sélection", ExpandSelection),
            a("Rétrécir la sélection", ShrinkSelection),
            MenuItem::separator(),
            a("Reformater", Format),
            MenuItem::separator(),
            a("Chercher dans le projet…", FindText),
            a("Chercher dans tous les projets…", FindEverywhere),
            a("Remplacer dans le projet…", ReplaceInFiles),
            a("Trouver les TODO", FindTodos),
        ]),
        Menu::new("Affichage").items([
            a("Projet", ToggleSidebar),
            a("Sortie", TogglePanel),
            a("Terminal", ToggleTerminal),
            a("Problèmes", ToggleProblems),
            MenuItem::separator(),
            a("Commit et historique", ToggleCommit),
            a("Dépôts des projets ouverts", ShowRepositories),
            a("Services", ToggleServices),
            a("Conteneurs Docker", ShowDocker),
            a("Pull requests et issues GitHub", ShowGithub),
            a("Pods Kubernetes", ShowKube),
            a("Bases de données…", ShowPostgres),
            a("Sécurité", ToggleSecurity),
            a("Qualité", ToggleQuality),
            a("Aperçu Markdown", TogglePreview),
            MenuItem::separator(),
            a("Séparer l'éditeur", SplitEditor),
            a("Types inférés dans le code", ToggleHints),
            a("Thème clair ou sombre", ToggleTheme),
            MenuItem::separator(),
            a("Agrandir le code", ZoomIn),
            a("Réduire le code", ZoomOut),
            a("Taille d'origine", ZoomReset),
        ]),
        Menu::new("Naviguer").items([
            a("Chercher partout…", SearchEverywhere),
            a("Aller au fichier…", FindFile),
            a("Aller au symbole…", FindSymbol),
            a("Aller à la ligne…", GoToLine),
            a("Structure du fichier…", FileStructure),
            a("Fichier lié", OpenRelated),
            MenuItem::separator(),
            a("Retour", GoBack),
            a("Avancer", GoForward),
            a("Projet suivant", NextProject),
            a("Projet précédent", PreviousProject),
            MenuItem::separator(),
            a("Problème suivant", NextProblem),
            a("Problème précédent", PreviousProblem),
            a("Poser ou retirer un marque-page", ToggleBookmark),
            a("Marque-pages…", ShowBookmarks),
        ]),
        Menu::new("Code").items([
            a("Actions rapides", CodeActions),
            a("Renommer…", Rename),
            a("Paramètres de la fonction", ShowParameters),
            MenuItem::separator(),
            a("Trouver les usages", FindUsages),
            a("Implémentations", FindImplementations),
            a("Aller au type", GoToType),
            a("Qui appelle cette fonction", FindCallers),
            MenuItem::separator(),
            sub(
                "Qualité",
                vec![
                    a("Corriger le fichier", QualityFix),
                    a("Analyser le fichier", QualityLint),
                    a("Formater le projet", QualityFormatProject),
                    a("Analyser le projet", QualityCheckProject),
                    a("Corriger le projet", QualityFixProject),
                    MenuItem::separator(),
                    a("Formater à l'enregistrement", ToggleFormatOnSave),
                    a("Corriger à l'enregistrement", ToggleFixOnSave),
                    a("Analyser avec le linter", ToggleLint),
                ],
            ),
        ]),
        Menu::new("Git").items([
            a("Commit et historique…", ToggleCommit),
            a("Branches…", Branches),
            MenuItem::separator(),
            sub(
                "Synchroniser",
                vec![
                    a("Récupérer (fetch)", GitFetch),
                    a("Mettre à jour (pull)", GitPull),
                    a("Envoyer (push)", GitPush),
                    a("Envoyer en forçant (avec protection)…", GitForcePush),
                    MenuItem::separator(),
                    a("Commits à envoyer", GitOutgoing),
                    a("Commits à recevoir", GitIncoming),
                ],
            ),
            sub(
                "Fusion et rebase",
                vec![
                    a("Fusionner une branche…", GitMerge),
                    a("Rejouer sur une branche (rebase)…", GitRebase),
                    MenuItem::separator(),
                    a("Résoudre les conflits…", GitResolveConflicts),
                    a("Terminer la fusion ou le rebase", GitContinue),
                    a("Abandonner la fusion ou le rebase", GitAbortMerge),
                ],
            ),
            sub(
                "Branches",
                vec![
                    a("Récupérer une branche distante…", GitCheckoutRemote),
                    a("Renommer une branche…", GitBranchRename),
                    a("Supprimer une branche…", GitBranchDelete),
                    MenuItem::separator(),
                    a("Comparer avec une branche…", GitCompare),
                    a("Comparer ce fichier avec une branche…", GitCompareFile),
                ],
            ),
            sub(
                "Mise de côté (stash)",
                vec![
                    a("Mettre de côté", GitStash),
                    a("Mettre de côté sous un nom…", GitStashNamed),
                    a("Reprendre une mise de côté…", GitStashApply),
                    a("Voir une mise de côté…", GitStashShow),
                    a("Supprimer une mise de côté…", GitStashDrop),
                    a("Reprendre la dernière (stash pop)", GitUnstash),
                ],
            ),
            sub(
                "Étiquettes",
                vec![
                    a("Poser une étiquette…", GitTagCreate),
                    a("Supprimer une étiquette…", GitTagDelete),
                    a("Envoyer des étiquettes…", GitTagPush),
                ],
            ),
            sub(
                "Arbres de travail",
                vec![
                    a("Ouvrir un arbre de travail…", GitWorktreeOpen),
                    a("Nouvel arbre de travail…", GitWorktreeAdd),
                    a("Retirer un arbre de travail…", GitWorktreeRemove),
                ],
            ),
            sub(
                "Chercher un défaut (bisect)",
                vec![
                    a("Commencer…", GitBisectStart),
                    a("Ce commit est bon", GitBisectGood),
                    a("Ce commit est mauvais", GitBisectBad),
                    a("Passer ce commit", GitBisectSkip),
                    a("Terminer", GitBisectEnd),
                ],
            ),
            MenuItem::separator(),
            a("Historique du fichier", FileHistory),
            a("Annoter le fichier (blame)", ToggleAnnotation),
            a("Parcourir l'annotation…", BrowseAnnotation),
            a("Historique de la sélection", SelectionHistory),
            a("Restaurer ce fichier depuis un commit…", GitRestoreFile),
            a("Retrouver un état passé (reflog)…", GitReflog),
            a("Défaire le dernier commit", GitUndoCommit),
            MenuItem::separator(),
            a("Modification suivante", NextChange),
            a("Modification précédente", PreviousChange),
            a("Annuler la modification", RevertChange),
        ]),
        Menu::new("Sécurité").items([
            a("Panneau Sécurité", ToggleSecurity),
            MenuItem::separator(),
            a("Réanalyser le projet", SecurityRescan),
            a("Chercher les failles connues", SecurityVulnerabilities),
            a("Chercher les mises à jour", SecurityUpdates),
            a(
                "Chercher les secrets dans l'historique Git",
                SecurityHistory,
            ),
            MenuItem::separator(),
            a("Copier le rapport", SecurityReport),
            a("Exporter le SBOM (CycloneDX)", SecuritySbom),
            a("Exporter en SARIF", SecuritySarif),
            a("Écrire les licences tierces", SecurityNotices),
        ]),
        Menu::new("Exécuter").items([
            a("Lancer", RunFirst),
            a("Choisir la commande…", ChooseTask),
            a("Lancer les tests", RunTests),
            a("Lancer le test sous le curseur", RunTestAtCursor),
            a("Couverture de code : mesurer", RunCoverage),
            a("Couverture de code : effacer", ClearCoverage),
            a("Envoyer la requête HTTP", SendRequest),
            MenuItem::separator(),
            a("Déboguer", StartDebug),
            a("Point d'arrêt", ToggleBreakpoint),
            a("Condition du point d'arrêt…", BreakpointCondition),
            sub(
                "Pas à pas",
                vec![
                    a("Continuer", Resume),
                    a("Pas", StepOver),
                    a("Entrer", StepInto),
                    a("Sortir", StepOut),
                    a("Arrêter le débogage", StopDebug),
                ],
            ),
        ]),
    ]
}

struct OpenTab {
    document: Document,
    editor: Entity<EditorState>,
    modified: bool,
    /// Le dernier texte vu, pour savoir quelles lignes ont bougé.
    text: SharedString,
    /// Les marques Git de la marge.
    changes: GutterDecorationCollection,
    /// Les pastilles de points d'arrêt de la marge.
    breakpoints: std::rc::Rc<debugger::BreakpointGutter>,
    /// La teinte de couverture : lignes exécutées par les tests ou non.
    coverage: std::rc::Rc<coverage::CoverageGutter>,
    /// Le blâme de chaque ligne du texte ouvert.
    annotation: std::rc::Rc<annotate::LiveBlame>,
    _changes: Subscription,
    _cursor: Subscription,
}

/// Une action destructrice demandée une première fois : la répéter la confirme.
#[derive(Clone, PartialEq)]
enum Pending {
    Overwrite(PathBuf),
    Close(PathBuf),
    Quit,
}

/// Le serveur de langage Rust du projet ouvert.
struct Server {
    spec: &'static lsp::Spec,
    client: Arc<Client>,
    ready: bool,
    /// L'unité des colonnes, connue après la poignée de main.
    encoding: lsp::Encoding,
    version: i32,
    diagnostics: HashMap<PathBuf, Vec<lsp_types::Diagnostic>>,
    activity: Option<String>,
    _events: Task<()>,
}

#[derive(Clone, Copy, PartialEq)]
enum Panel {
    Docker,
    Github,
    Kube,
    Repositories,
    Replace,
    Services,
    Tests,
    Security,
    Quality,
    Output,
    Terminal,
    Problems,
    Debug,
}

pub struct Workspace {
    /// La barre des menus, hors du Mac.
    menu_bar: Option<Entity<AppMenuBar>>,
    root: Option<PathBuf>,
    tree: Entity<TreeState>,
    expanded: HashSet<SharedString>,
    git: Rc<git::Status>,
    git_refresh: Task<()>,
    /// Qui a écrit les lignes des fichiers ouverts, pour la barre d'état.
    blame: HashMap<PathBuf, Vec<String>>,
    /// Le détail de l'annotation de chaque fichier ouvert : commit, auteur, date de chaque ligne.
    blame_details: HashMap<PathBuf, Vec<git::BlameLine>>,
    /// La marge est-elle teintée selon l'ancienneté des lignes ?
    annotate: bool,
    /// Ce que la teinte de la marge dit : l'ancienneté de la ligne, ou son auteur.
    annotate_mode: annotate::Mode,
    /// L'infobulle ouverte sur la colonne d'annotation.
    blame_hover: Option<annotate::BlameHover>,
    /// Les technologies du dossier ouvert, module par module.
    stack: std::rc::Rc<rsdev_core::stack::Stack>,
    detecting: Task<()>,
    /// Ce que l'on est en train de nommer : le modèle et son dossier.
    template: Option<(templates::Chosen, PathBuf)>,
    /// La ligne sur laquelle la souris attend que l'infobulle s'ouvre.
    blame_pending: Option<(usize, Task<()>)>,
    /// L'hôte dont on parcourt les dossiers, pour ouvrir un dossier distant.
    ssh_host: Option<String>,
    plugins: Vec<rsdev_core::plugins::Plugin>,
    assistant_job: Option<assistant::Job>,
    update_release: Option<rsdev_core::update::Release>,
    /// Une version téléchargée et vérifiée, prête à remplacer l'application.
    ready_update: Option<rsdev_core::update::Package>,
    /// La fenêtre des outils des langages.
    tools: Option<tools::ToolsScreen>,
    /// Le passage d'un arrêt à l'autre (Tab) d'un extrait qui vient d'être inséré, avec l'onglet concerné.
    snippet_session: Option<(usize, rsdev_core::snippets::Session)>,
    plugin_errors: Vec<String>,
    /// Le contenu validé des fichiers ouverts, pour marquer ce qui a changé.
    committed: HashMap<PathBuf, String>,
    blaming: Task<()>,
    tabs: Vec<OpenTab>,
    active: usize,
    split: Option<split::Split>,
    status: SharedString,
    pending: Option<Pending>,
    focus: FocusHandle,
    history: navigate::History,
    /// Le panneau Projet est visible.
    sidebar: bool,
    state: State,
    /// Où écrire `state` ; absent dans les tests.
    store: Option<PathBuf>,
    /// Les fichiers consultés, le dernier en premier.
    recent_files: Vec<PathBuf>,
    /// Les lignes marquées (à partir de 0), gardées d'une session à l'autre.
    breakpoints: BTreeMap<PathBuf, BTreeSet<u32>>,
    debugger: debugger::Debugger,
    conditions: BTreeMap<PathBuf, BTreeMap<u32, String>>,
    bookmarks: BTreeMap<PathBuf, BTreeSet<u32>>,
    viewer: Option<viewers::Viewer>,
    /// Les expressions suivies pendant le débogage.
    watches: Vec<String>,
    watch: Entity<InputState>,
    /// La page Réglages : la catégorie affichée et le champ de recherche.
    settings_category: rsdev_core::settings::Category,
    settings_search: Entity<InputState>,
    symbols: Task<()>,
    git_choice: Option<gitmore::GitChoice>,
    git_ask: Option<gitmore::GitAsk>,
    /// Les symboles des fichiers, pour situer le curseur.
    outlines: HashMap<PathBuf, Vec<lsp_types::DocumentSymbol>>,
    outlining: Task<()>,
    selections: structure::Selections,
    commit: Option<(Entity<CommitView>, Subscription)>,
    conflicts: Option<(Entity<crate::conflicts::ConflictView>, Subscription)>,
    /// Fusion, rebase… ouverts et à terminer.
    operation: Option<rsdev_core::merge::Operation>,
    /// La branche visée par la fusion ou le rebase en préparation.
    merge_target: Option<String>,
    palette: Option<(Entity<Palette>, Subscription)>,
    runner: Entity<Runner>,
    /// La dernière commande choisie : ⌘R la relance.
    last_task: Option<rsdev_core::task::Task>,
    /// Les fichiers fermés, le dernier à la fin.
    closed: Vec<PathBuf>,
    /// Le commit sur lequel créer la branche qu'on nomme.
    branch_from: Option<String>,
    /// Le dossier en cours de clonage, à ouvrir une fois prêt.
    cloning: Option<PathBuf>,
    signature: Option<rsdev_core::lsp::signature::Signature>,
    asking_signature: Option<gpui_kit::Task<()>>,
    tests: Entity<Tests>,
    security: Entity<Security>,
    quality_view: Entity<Quality>,
    /// Les problèmes du linter du projet (ESLint, Ruff), par fichier.
    lint: HashMap<PathBuf, Vec<lsp_types::Diagnostic>>,
    /// Les outils déjà signalés comme introuvables : on ne le répète pas à chaque enregistrement.
    quality_warned: HashSet<String>,
    /// L'empreinte du texte que le linter a déjà analysé, par fichier : un texte inchangé n'est pas relancé.
    lint_hash: HashMap<PathBuf, u64>,
    /// Les fichiers dont l'analyse est en cours, et ceux qui ont changé pendant ce temps (à relancer ensuite).
    lint_running: HashSet<PathBuf>,
    lint_dirty: HashSet<PathBuf>,
    /// L'attente après la dernière frappe, avant d'analyser.
    lint_timer: Option<gpui_kit::Task<()>>,
    replace: Entity<Replace>,
    repositories: Entity<Repositories>,
    docker: Entity<Docker>,
    github: Entity<Github>,
    kube: Entity<Kube>,
    /// La dernière couverture mesurée : fichier → lignes exécutées.
    coverage: rsdev_core::coverage::Coverage,
    coverage_running: bool,
    services: Entity<Services>,
    /// Les onglets de projet de la fenêtre, et le rang de celui-ci.
    projects: (Vec<ProjectTab>, usize),
    /// Ce que vise le menu contextuel de l'arbre.
    target: Option<PathBuf>,
    /// Le fichier ou dossier en cours de renommage depuis l'arbre.
    moving: Option<PathBuf>,
    /// L'aperçu des fichiers Markdown est affiché.
    preview: bool,
    panel: Option<Panel>,
    terminals: Vec<Entity<TerminalView>>,
    active_terminal: usize,
    /// Un serveur par langage rencontré, par nom.
    servers: HashMap<&'static str, Server>,
    _subscriptions: Vec<Subscription>,
}

impl Workspace {
    pub fn new(root: Option<PathBuf>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let tree = cx.new(|cx| TreeState::new(cx));
        let runner = cx.new(|_| Runner::default());
        let tests = cx.new(|_| Tests::default());
        let security = cx.new(|_| Security::default());
        let quality_view = cx.new(|_| Quality::default());
        let replace = cx.new(|cx| Replace::new(window, cx));
        let repositories = cx.new(|_| Repositories::default());
        let docker = cx.new(|_| Docker::default());
        let github = cx.new(|cx| Github::new(window, cx));
        let kube = cx.new(|cx| Kube::new(window, cx));
        let services = cx.new(|cx| Services::new(window, cx));
        let watch = cx.new(|cx| InputState::new(window, cx).placeholder("Suivre une expression…"));
        let settings_search =
            cx.new(|cx| InputState::new(window, cx).placeholder("Chercher un réglage…"));
        let subscriptions = vec![
            // Le thème du système change : on le suit si c'est le réglage choisi.
            cx.observe_window_appearance(window, |this, window, cx| {
                if this.state.follow_system {
                    this.apply_theme(window, cx);
                }
            }),
            cx.subscribe_in(&settings_search, window, |_, _, event, _, cx| {
                if matches!(event, InputEvent::Change) {
                    cx.notify();
                }
            }),
            cx.subscribe_in(&docker, window, |this, _, event, _, cx| match event {
                DockerEvent::Logs(task) => this.run_task(task.clone(), cx),
            }),
            cx.subscribe_in(&kube, window, |this, _, event, _, cx| match event {
                KubeEvent::Logs(task) => this.run_task(task.clone(), cx),
            }),
            cx.subscribe_in(&github, window, |this, _, event, window, cx| match event {
                GithubEvent::Changed(message) => this.after_git(Ok(message.clone()), window, cx),
            }),
            cx.subscribe_in(
                &repositories,
                window,
                |this, _, event, window, cx| match event {
                    RepositoriesEvent::Open(path) => this.open_repository(path.clone(), cx),
                    RepositoriesEvent::Synced => this.refresh_from_disk(window, cx),
                },
            ),
            cx.subscribe_in(&watch, window, |this, _, event, window, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    this.add_watch(window, cx);
                }
            }),
            cx.subscribe_in(&replace, window, |this, _, event, window, cx| match event {
                ReplaceEvent::Open(path, at) => this.open_at(path.clone(), Some(*at), window, cx),
                ReplaceEvent::Apply(files) => this.replace_in(files, window, cx),
            }),
            cx.subscribe(&services, |this, _, event, cx| match event {
                ServicesEvent::Report(message) => this.report(message.clone(), cx),
            }),
            cx.subscribe_in(&tests, window, |this, _, event, window, cx| match event {
                TestsEvent::Open(path, at) => this.open_at(path.clone(), Some(*at), window, cx),
                TestsEvent::Find(name) => this.find_test(name, window, cx),
                TestsEvent::Run(filter) => this.rerun_tests(filter.clone(), cx),
                TestsEvent::Finished => this.refresh_from_disk(window, cx),
            }),
            cx.subscribe_in(
                &security,
                window,
                |this, _, event, window, cx| match event {
                    SecurityEvent::Open(path, at) => {
                        this.open_at(path.clone(), Some(*at), window, cx)
                    }
                    SecurityEvent::Run(task) => this.run_task(task.clone(), cx),
                    SecurityEvent::Notice(message) => this.report(message.clone(), cx),
                    SecurityEvent::Changed => this.refresh_security_marks(cx),
                },
            ),
            cx.subscribe_in(
                &quality_view,
                window,
                |this, _, event, window, cx| match event {
                    QualityEvent::Open(path, at) => {
                        this.open_at(path.clone(), Some(*at), window, cx)
                    }
                    QualityEvent::Run(task) => this.run_task(task.clone(), cx),
                    QualityEvent::Notice(message) => this.report(message.clone(), cx),
                },
            ),
            cx.subscribe_in(&runner, window, |this, _, event, window, cx| match event {
                RunnerEvent::Open(path, at) => this.open_at(path.clone(), Some(*at), window, cx),
                RunnerEvent::Run(task) => this.run_chosen(task.clone(), cx),
                RunnerEvent::Finished => {
                    this.refresh_from_disk(window, cx);
                    this.open_clone(cx);
                }
                RunnerEvent::Close => {
                    this.panel = None;
                    cx.notify();
                }
            }),
            cx.subscribe(&tree, |this, _, event, cx| this.on_tree_event(event, cx)),
            // Au retour dans la fenêtre, le disque a pu changer (terminal, git, autre éditeur).
            cx.observe_window_activation(window, |this, window, cx| {
                if window.is_window_active() {
                    this.refresh_from_disk(window, cx);
                } else {
                    this.autosave(cx);
                }
            }),
        ];

        let focus = cx.focus_handle();
        focus.focus(window, cx);

        let mut this = Self {
            menu_bar: (!MAC).then(|| AppMenuBar::new(cx)),
            root: None,
            tree,
            expanded: HashSet::new(),
            git: Rc::default(),
            git_refresh: Task::ready(()),
            blame: HashMap::new(),
            blame_details: HashMap::new(),
            annotate: false,
            annotate_mode: annotate::Mode::Age,
            blame_hover: None,
            stack: Default::default(),
            detecting: Task::ready(()),
            template: None,
            blame_pending: None,
            ssh_host: None,
            plugins: Vec::new(),
            assistant_job: None,
            update_release: None,
            ready_update: None,
            tools: None,
            snippet_session: None,
            plugin_errors: Vec::new(),
            committed: HashMap::new(),
            blaming: Task::ready(()),
            tabs: Vec::new(),
            active: 0,
            split: None,
            status: crate::appearance::keys("⌘O ouvre un dossier"),
            pending: None,
            focus,
            history: Default::default(),
            sidebar: true,
            state: State::default(),
            store: None,
            recent_files: Vec::new(),
            breakpoints: BTreeMap::new(),
            debugger: Default::default(),
            conditions: BTreeMap::new(),
            bookmarks: BTreeMap::new(),
            viewer: None,
            watches: Vec::new(),
            watch,
            settings_category: rsdev_core::settings::Category::Appearance,
            settings_search,
            symbols: Task::ready(()),
            git_choice: None,
            git_ask: None,
            outlines: HashMap::new(),
            outlining: Task::ready(()),
            selections: Default::default(),
            commit: None,
            conflicts: None,
            operation: None,
            merge_target: None,
            palette: None,
            runner,
            last_task: None,
            closed: Vec::new(),
            branch_from: None,
            cloning: None,
            signature: None,
            asking_signature: None,
            tests,
            security,
            quality_view,
            lint: HashMap::new(),
            quality_warned: HashSet::new(),
            lint_hash: HashMap::new(),
            lint_running: HashSet::new(),
            lint_dirty: HashSet::new(),
            lint_timer: None,
            replace,
            repositories,
            docker,
            github,
            kube,
            coverage: BTreeMap::new(),
            coverage_running: false,
            services,
            projects: (Vec::new(), 0),
            target: None,
            moving: None,
            preview: false,
            panel: None,
            terminals: Vec::new(),
            active_terminal: 0,
            servers: HashMap::new(),
            _subscriptions: subscriptions,
        };
        if let Some(root) = root {
            this.set_root(root, cx);
        }
        this
    }

    fn set_root(&mut self, root: PathBuf, cx: &mut Context<Self>) {
        let root = match rsdev_core::platform::canonical(&root) {
            Ok(path) if path.is_dir() => path,
            _ => return self.report(format!("{} n'est pas un dossier", root.display()), cx),
        };
        if self.tabs.iter().any(|t| t.modified) {
            return self.report(
                "Enregistrez ou fermez les fichiers modifiés avant de changer de dossier",
                cx,
            );
        }
        self.persist(cx);
        self.recent_files.clear();
        self.tabs.clear();
        self.split = None;
        self.history = Default::default();
        self.commit = None;
        self.active = 0;
        self.status = root.display().to_string().into();
        self.git = Rc::default();
        self.blame.clear();
        self.blame_details.clear();
        self.committed.clear();
        self.servers.clear();
        self.breakpoints.clear();
        self.conditions.clear();
        self.bookmarks.clear();
        self.viewer = None;
        self.watches.clear();
        self.debugger = Default::default();
        self.terminals.clear();
        self.active_terminal = 0;
        self.panel = None;
        self.runner
            .update(cx, |runner, cx| runner.set_project(root.clone(), cx));
        self.services
            .update(cx, |services, _| services.set_project(root.clone()));
        self.tests
            .update(cx, |tests, _| tests.set_project(root.clone()));
        let (scan, suggest) = (self.state.security_scan_on_open, self.state.suggest_tools);
        self.security.update(cx, |security, cx| {
            security.set_project(root.clone());
            if scan {
                security.open(cx);
            }
        });
        self.quality_view.update(cx, |quality, cx| {
            quality.set_project(root.clone());
            if suggest {
                quality.open(cx);
            }
        });
        self.replace
            .update(cx, |view, _| view.set_project(root.clone()));
        self.root = Some(root);
        self.load_plugins();
        cx.emit(WorkspaceEvent::Renamed);
        self.expanded.clear();
        self.stack = Default::default();
        self.detect_stack(cx);
        self.refresh_tree(cx);
        self.refresh_git(cx);
    }

    fn refresh_tree(&mut self, cx: &mut Context<Self>) {
        let Some(root) = &self.root else { return };
        let items = crate::tree::items(root, &self.expanded);
        self.tree.update(cx, |tree, cx| {
            let selected = tree.selected_item().cloned();
            tree.set_items(items, cx);
            tree.set_selected_item(selected.as_ref(), cx);
        });
    }

    fn toggle_commit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.commit.take().is_some() {
            return self.focus_editor(window, cx);
        }
        let Some(root) = self.root.clone() else {
            return self.report("Ouvrez d'abord un dossier (⌘O)", cx);
        };
        // Les différences doivent montrer le code affiché.
        if !self.save_all(cx) {
            return;
        }
        let view = cx.new(|cx| CommitView::new(root, window, cx));
        let subscription =
            cx.subscribe_in(&view, window, |this, _, event, window, cx| match event {
                CommitEvent::Committed(summary) => {
                    this.refresh_git(cx);
                    this.report(summary.clone(), cx);
                }
                CommitEvent::Applied(summary) => {
                    this.refresh_from_disk(window, cx);
                    this.refresh_git(cx);
                    this.report(summary.clone(), cx);
                }
                CommitEvent::Rewrite(hash, op) => this.rewrite_commit(hash, op.clone(), window, cx),
                CommitEvent::Reword(hash) => this.reword_commit(hash, window, cx),
                CommitEvent::TagAt(hash) => this.tag_commit(hash, window, cx),
                CommitEvent::DropBranch(branch) => this.drop_branch(branch.clone(), window, cx),
                CommitEvent::SwitchAndDrop(target, branch) => {
                    this.switch_then_drop(target.clone(), branch.clone(), window, cx)
                }
                CommitEvent::ResetTo(hash, mode) => this.reset_to(hash, *mode, window, cx),
                CommitEvent::Push => this.sync(git::Remote::Push, cx),
                CommitEvent::Conflicts => {
                    this.refresh_from_disk(window, cx);
                    this.show_conflicts(window, cx);
                }
                CommitEvent::Interactive(hash) => this.start_interactive(hash, cx),
                CommitEvent::ApplyPlan(first, steps) => {
                    this.apply_plan(first, steps.clone(), window, cx)
                }
                CommitEvent::BranchFrom(hash) => {
                    this.branch_from = Some(hash.clone());
                    this.show_palette(Palette::path, (Mode::BranchAt, String::new()), window, cx);
                }
                CommitEvent::Restored => {
                    this.refresh_from_disk(window, cx);
                    this.report("Changements abandonnés", cx);
                }
                CommitEvent::Failed(error) => this.report(format!("Git : {error}"), cx),
                CommitEvent::Close => {
                    this.commit = None;
                    this.focus_editor(window, cx);
                }
            });
        self.commit = Some((view, subscription));
        cx.notify();
    }

    fn focus_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.tabs.is_empty() {
            self.focus.focus(window, cx);
            cx.notify();
        } else {
            self.activate(self.active, window, cx);
        }
    }

    fn refresh_git(&mut self, cx: &mut Context<Self>) {
        let Some(root) = self.root.clone() else {
            return;
        };
        let status = cx.background_spawn(async move {
            (git::status(&root), rsdev_core::merge::operation(&root))
        });
        // Remplacer la tâche abandonne la lecture précédente.
        self.git_refresh = cx.spawn(async move |this, cx| {
            let (status, operation) = status.await;
            let status = status.unwrap_or_default();
            this.update(cx, |this, cx| {
                this.git = Rc::new(status);
                this.operation = operation;
                cx.notify();
            })
            .ok();
        });
    }

    /// Relit l'arbre, Git et les onglets sans modification.
    pub(super) fn sync(&mut self, kind: git::Remote, cx: &mut Context<Self>) {
        if self.git.branch.is_empty() {
            return self.report("Ce dossier n'est pas un dépôt Git", cx);
        }
        self.run_task(git::remote(kind, self.git.upstream), cx);
    }

    fn load_blame(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let now = std::time::UNIX_EPOCH
            .elapsed()
            .map_or(0, |since| since.as_secs() as i64);
        let file = path.clone();
        let blame = cx.background_spawn(async move {
            (
                git::blame_details(&file, now),
                rsdev_core::changes::committed(&file),
            )
        });
        self.blaming = cx.spawn(async move |this, cx| {
            let (details, committed) = blame.await;
            let now = std::time::UNIX_EPOCH
                .elapsed()
                .map_or(0, |s| s.as_secs() as i64);
            let blame: Vec<String> = details.iter().map(|l| l.label(now)).collect();
            this.update(cx, |this, cx| {
                match committed {
                    Some(text) => this.committed.insert(path.clone(), text),
                    None => this.committed.remove(&path),
                };
                this.mark_changes(&path, cx);
                this.blame.insert(path.clone(), blame);
                this.blame_details.insert(path, details);
                this.apply_annotation(cx);
                cx.notify();
            })
            .ok();
        });
    }

    /// L'auteur de la ligne du curseur, tant que le fichier est tel qu'enregistré.
    fn line_blame(&self, cx: &App) -> Option<String> {
        let tab = self.tabs.get(self.active)?;
        let line = tab.editor.read(cx).cursor_position().line as usize;
        let now = std::time::UNIX_EPOCH
            .elapsed()
            .map_or(0, |s| s.as_secs() as i64);
        tab.annotation
            .line(line)
            .map(|l| l.label(now))
            .or_else(|| self.blame.get(tab.document.path())?.get(line).cloned())
    }

    fn refresh_from_disk(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.detect_stack(cx);
        self.refresh_tree(cx);
        self.refresh_git(cx);
        let mut reloaded = Vec::new();
        for tab in self.tabs.iter_mut().filter(|t| !t.modified) {
            if tab.document.reload().unwrap_or(false) {
                let text = tab.document.saved_text().to_owned();
                tab.editor
                    .update(cx, |editor, cx| editor.set_value(text.clone(), window, cx));
                reloaded.push((tab.document.path().to_path_buf(), text));
            }
        }
        for (path, text) in reloaded {
            if let Some(ix) = self.tabs.iter().position(|t| t.document.path() == path) {
                self.follow_lines(ix, text.clone().into(), cx);
            }
            self.sync_changed(&path, &text);
        }
        if let Some(tab) = self.tabs.get(self.active) {
            self.load_blame(tab.document.path().to_path_buf(), cx);
        }
        if let Some((view, _)) = &self.commit {
            view.update(cx, |view, cx| view.refresh(cx));
        }
        cx.notify();
    }

    fn on_tree_event(&mut self, event: &TreeEvent, cx: &mut Context<Self>) {
        match event {
            TreeEvent::Expanded(id) => self.expanded.insert(id.clone()),
            TreeEvent::Collapsed(id) => self.expanded.remove(id),
        };
        self.refresh_tree(cx);
    }

    fn report(&mut self, message: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.status = crate::appearance::keys(&message.into());
        cx.notify();
    }

    pub(crate) fn open_file(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        self.commit = None;
        self.pending = None;
        if self.open_viewer(&path, window, cx) {
            return;
        }
        if let Some(ix) = self.tabs.iter().position(|t| t.document.path() == path) {
            return self.activate(ix, window, cx);
        }
        let document = match Document::open(&path) {
            Ok(document) => document,
            Err(error) => return self.report(format!("{} : {error}", path.display()), cx),
        };
        let editor = cx.new(|cx| {
            EditorState::new(window, cx)
                .language(language_for(document.path()))
                .line_number(self.state.line_numbers)
                .searchable(true)
                .folding(self.state.folding)
                .indent_guides(self.state.indent_guides)
                .soft_wrap(self.state.soft_wrap)
                .show_whitespaces(self.state.show_whitespace)
                .tab_size(self.tab_size())
                .default_value(document.saved_text().to_owned())
        });
        let changes = cx.subscribe_in(
            &editor,
            window,
            |this, editor, event, window, cx| match event {
                InputEvent::Change => this.on_edit(editor, cx),
                InputEvent::Focus => this.focus_pane(editor, window, cx),
                _ => {}
            },
        );
        self.wire_definitions(&editor, window, cx);
        // La barre d'état suit le curseur.
        let cursor = cx.observe(&editor, |_, _, cx| cx.notify());
        let editor_text = editor.read(cx).value();
        let marks = editor.update(cx, |editor, cx| {
            editor.create_gutter_decorations_collection(Vec::new(), cx)
        });
        let pins = std::rc::Rc::new(debugger::BreakpointGutter::default());
        editor.update(cx, |editor, cx| {
            // La collection vit autant que l'éditeur : inutile de la garder.
            editor.create_line_decorations_collection(pins.clone(), cx);
        });
        let heat = std::rc::Rc::new(annotate::LiveBlame::default());
        let tint = std::rc::Rc::new(coverage::CoverageGutter::default());
        editor.update(cx, |editor, cx| {
            editor.create_line_decorations_collection(tint.clone(), cx);
        });
        self.tabs.push(OpenTab {
            document,
            editor,
            modified: false,
            text: editor_text,
            changes: marks,
            breakpoints: pins,
            coverage: tint,
            annotation: heat,
            _changes: changes,
            _cursor: cursor,
        });
        self.start_server(self.tabs.len() - 1, cx);
        self.sync_open(self.tabs.len() - 1, cx);
        self.apply_diagnostics(self.tabs.len() - 1, cx);
        self.apply_coverage(cx);
        self.activate(self.tabs.len() - 1, window, cx);
    }

    fn activate(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.forget_signature();
        let Some(path) = self.tabs.get(ix).map(|t| t.document.path().to_path_buf()) else {
            return;
        };
        self.keep_panes(&path);
        self.viewer = None;
        let tab = &self.tabs[ix];
        self.active = ix;
        self.status = tab.document.path().display().to_string().into();
        tab.editor.update(cx, |editor, cx| editor.focus(window, cx));
        self.recent_files.retain(|p| p != &path);
        self.recent_files.insert(0, path.clone());
        self.load_blame(path.clone(), cx);
        self.lint_file(path.clone(), cx);
        self.load_outline(path, cx);
        self.persist(cx);
        cx.notify();
    }

    fn on_edit(&mut self, editor: &Entity<EditorState>, cx: &mut Context<Self>) {
        self.pending = None;
        if let Some(ix) = self.tabs.iter().position(|t| &t.editor == editor) {
            let text = editor.read(cx).value();
            self.follow_lines(ix, text, cx);
            let path = self.tabs[ix].document.path().to_path_buf();
            self.mark_changes(&path, cx);
        }
        if let Some(tab) = self.tabs.iter_mut().find(|t| &t.editor == editor) {
            let text = editor.read(cx).value();
            tab.modified = tab.document.is_modified(&text);
            let path = tab.document.path().to_path_buf();
            self.sync_changed(&path, &text);
            self.schedule_lint(path.clone(), cx);
            self.load_outline(path, cx);
            self.follow_signature(editor, cx);
            // Le blâme suit ce que l'on tape : les lignes qui n'ont pas bougé gardent leur auteur.
            self.apply_annotation(cx);
            cx.notify();
        }
    }

    fn save(&mut self, _: &Save, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.tabs.get_mut(self.active) else {
            return;
        };
        let path = tab.document.path().to_path_buf();
        let force = self.pending == Some(Pending::Overwrite(path.clone()));
        let text = tab.editor.read(cx).value();
        self.pending = None;
        let before = tab.document.saved_text().to_owned();
        match tab.document.save(&text, force) {
            Ok(()) => {
                tab.modified = false;
                self.keep_version(&path, &before, cx);
                self.keep_version(&path, &text, cx);
                self.sync_saved(&path);
                self.remote_push_saved(&path, cx);
                self.plugin_hooks(&path, window, cx);
                self.security.update(cx, |security, cx| security.rescan(cx));
                self.refresh_git(cx);
                self.load_blame(path.clone(), cx);
                // Un manifeste change ce que le projet est, donc ce que « Nouveau » propose.
                if path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(rsdev_core::stack::is_manifest)
                {
                    self.detect_stack(cx);
                }
                self.report(format!("{} enregistré", path.display()), cx);
                self.format_saved(path, window, cx);
            }
            Err(Error::Conflict) => {
                self.pending = Some(Pending::Overwrite(path));
                self.report(
                    "Le fichier a changé sur le disque : ⌘S de nouveau pour l'écraser",
                    cx,
                );
            }
            Err(error) => self.report(format!("Échec de l'enregistrement : {error}"), cx),
        }
    }

    fn close_active(&mut self, _: &CloseTab, window: &mut Window, cx: &mut Context<Self>) {
        // ⌘W ferme d'abord ce qui est devant.
        if self.viewer.take().is_some() {
            self.focus_editor(window, cx);
            return cx.notify();
        }
        self.close(self.active, window, cx);
    }

    pub(crate) fn close(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.tabs.get(ix) else { return };
        let path = tab.document.path().to_path_buf();
        if tab.modified && self.pending != Some(Pending::Close(path.clone())) {
            self.activate(ix, window, cx);
            self.pending = Some(Pending::Close(path));
            return self.report(
                "Non enregistré : fermez de nouveau pour abandonner les modifications",
                cx,
            );
        }
        self.pending = None;
        // Les changements abandonnés ne doivent pas laisser les marques déplacées.
        if self.tabs[ix].modified {
            let saved = self.tabs[ix].document.saved_text().to_owned();
            self.follow_lines(ix, saved.into(), cx);
        }
        self.tabs.remove(ix);
        self.remember_closed(path.clone());
        self.forget_pane(&path);
        if let Some(server) = self.server_for(&path).filter(|s| s.ready) {
            server.client.notify(
                "textDocument/didClose",
                json!({"textDocument": {"uri": uri::from_path(&path)}}),
            );
        }
        if ix < self.active {
            self.active -= 1;
        }
        if self.tabs.is_empty() {
            self.active = 0;
            self.focus.focus(window, cx);
            cx.notify();
        } else {
            self.activate(self.active.min(self.tabs.len() - 1), window, cx);
        }
    }

    /// Vrai s'il est possible de quitter : rien à perdre, ou demande répétée.
    pub(crate) fn confirm_quit(&mut self, cx: &mut Context<Self>) -> bool {
        if self.pending == Some(Pending::Quit) || !self.tabs.iter().any(|t| t.modified) {
            return true;
        }
        self.pending = Some(Pending::Quit);
        self.report(
            "Des fichiers ne sont pas enregistrés : quittez de nouveau pour les abandonner",
            cx,
        );
        false
    }

    /// Quitter ferme toutes les fenêtres : aucune ne doit avoir de fichier à perdre.
    fn quit(&mut self, _: &Quit, _: &mut Window, cx: &mut Context<Self>) {
        let mut ready = self.confirm_quit(cx);
        let this = cx.entity().entity_id();
        for other in frame::workspaces(cx) {
            if other.entity_id() != this {
                ready &= other.update(cx, |other, cx| other.confirm_quit(cx));
            }
        }
        if ready {
            cx.quit();
        }
    }

    /// Ouvre un fichier et place le curseur (ligne et colonne à partir de 0).
    pub(crate) fn open_at(
        &mut self,
        path: PathBuf,
        at: Option<(u32, u32)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.remember(cx);
        self.move_to(path, at, window, cx);
    }

    fn move_to(
        &mut self,
        path: PathBuf,
        at: Option<(u32, u32)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_file(path.clone(), window, cx);
        if let Some((line, column)) = at
            && let Some(tab) = self.tabs.iter().find(|t| t.document.path() == path)
        {
            tab.editor.update(cx, |editor, cx| {
                editor.set_cursor_position(Position::new(line, column), window, cx);
            });
        }
    }

    pub(crate) fn root(&self) -> Option<&Path> {
        self.root.as_deref()
    }

    pub(crate) fn active_editor(&self) -> Option<Entity<EditorState>> {
        self.tabs.get(self.active).map(|t| t.editor.clone())
    }

    // — Palette —

    pub(crate) fn open_palette(&mut self, mode: Mode, window: &mut Window, cx: &mut Context<Self>) {
        let Some(root) = self.root.clone() else {
            return self.report("Ouvrez d'abord un dossier (⌘O)", cx);
        };
        self.show_palette(
            move |(mode, root), window, cx| Palette::new(mode, root, window, cx),
            (mode, root),
            window,
            cx,
        );
    }

    fn show_palette<T>(
        &mut self,
        build: impl FnOnce(T, &mut Window, &mut Context<Palette>) -> Palette,
        input: T,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let palette = cx.new(|cx| build(input, window, cx));
        let subscription = cx.subscribe_in(&palette, window, |this, _, event, window, cx| {
            if let PaletteEvent::Query(query) = event {
                return this.query_symbols(query, cx);
            }
            this.palette = None;
            match event {
                PaletteEvent::Open(path, at) => this.open_at(path.clone(), *at, window, cx),
                PaletteEvent::Rename(name) => {
                    if !this.tabs.is_empty() {
                        this.activate(this.active, window, cx);
                    }
                    this.rename_to(name.clone(), window, cx);
                }
                PaletteEvent::Query(_) => {}
                PaletteEvent::Command(ix) => this.run_command(*ix, window, cx),
                PaletteEvent::Line(text) => {
                    this.focus_editor(window, cx);
                    this.go_to_line(text, window, cx);
                }
                PaletteEvent::Branch(name, create) => {
                    if !this.tabs.is_empty() {
                        this.activate(this.active, window, cx);
                    } else {
                        this.focus.focus(window, cx);
                    }
                    this.switch_branch(name, *create, window, cx);
                }
                PaletteEvent::Rebase(branch) => {
                    this.focus_editor(window, cx);
                    this.rebase_onto(branch, window, cx);
                }
                PaletteEvent::Connect(url) => this.connect_postgres(url.clone(), window, cx),
                PaletteEvent::Run(label) => {
                    this.focus_editor(window, cx);
                    this.run_named(Some(label), cx);
                }
                PaletteEvent::Chosen(key) => {
                    this.focus_editor(window, cx);
                    this.chosen(key, window, cx);
                }
                PaletteEvent::Version(version) => {
                    this.focus_editor(window, cx);
                    this.load_version(version, window, cx);
                }
                PaletteEvent::Merge(branch) => {
                    this.focus_editor(window, cx);
                    this.merge_branch(branch, window, cx);
                }
                PaletteEvent::Path(mode, name) => {
                    if !this.tabs.is_empty() {
                        this.activate(this.active, window, cx);
                    } else {
                        this.focus.focus(window, cx);
                    }
                    match mode {
                        Mode::Condition => this.set_condition(name.clone(), cx),
                        Mode::Scratch => this.new_scratch(name, window, cx),
                        Mode::BranchAt => this.branch_at(name, window, cx),
                        Mode::Clone => this.clone_repository(name, cx),
                        Mode::Ask => this.asked(name, window, cx),
                        mode => this.use_path(*mode, name, window, cx),
                    }
                }
                PaletteEvent::Dismiss if this.tabs.is_empty() => this.focus.focus(window, cx),
                PaletteEvent::Dismiss => this.activate(this.active, window, cx),
            }
            cx.notify();
        });
        self.palette = Some((palette, subscription));
        cx.notify();
    }

    pub(crate) fn palette(&self) -> Option<Entity<Palette>> {
        self.palette.as_ref().map(|(p, _)| p.clone())
    }

    // — Commandes —

    /// Enregistre ce qui est modifié avant de lancer : la commande doit voir le code affiché.
    fn save_all(&mut self, cx: &mut Context<Self>) -> bool {
        for ix in 0..self.tabs.len() {
            if !self.tabs[ix].modified {
                continue;
            }
            let text = self.tabs[ix].editor.read(cx).value();
            let path = self.tabs[ix].document.path().to_path_buf();
            let before = self.tabs[ix].document.saved_text().to_owned();
            if let Err(error) = self.tabs[ix].document.save(&text, false) {
                self.report(format!("{} : {error}", path.display()), cx);
                return false;
            }
            self.tabs[ix].modified = false;
            self.keep_version(&path, &before, cx);
            self.keep_version(&path, &text, cx);
            self.sync_saved(&path);
            self.security.update(cx, |security, cx| security.rescan(cx));
        }
        true
    }

    pub(crate) fn run_task(&mut self, task: rsdev_core::task::Task, cx: &mut Context<Self>) {
        if self.save_all(cx) {
            self.panel = Some(Panel::Output);
            self.runner.update(cx, |runner, cx| runner.run(&task, cx));
            cx.notify();
        }
    }

    /// Lance une commande choisie, que ⌘R relancera.
    pub(crate) fn run_chosen(&mut self, task: rsdev_core::task::Task, cx: &mut Context<Self>) {
        // Une commande de greffon qui le demande part de fichiers enregistrés.
        let wants_save = self
            .plugin_tasks()
            .iter()
            .any(|p| p.task.label == task.label && p.save_first);
        if wants_save && !self.save_all(cx) {
            return;
        }
        self.last_task = Some(task.clone());
        self.run_task(task, cx);
    }

    /// Les commandes du fichier ouvert et de son sous-projet, puis celles de la racine.
    fn all_tasks(&self, cx: &Context<Self>) -> Vec<rsdev_core::task::Task> {
        let mut tasks = match (&self.root, self.active_path()) {
            (Some(root), Some(path)) => rsdev_core::task::for_file(root, &path),
            _ => Vec::new(),
        };
        tasks.extend(self.runner.read(cx).tasks().iter().cloned());
        tasks.extend(self.plugin_tasks().into_iter().map(|p| p.task));
        tasks
    }

    /// Sans nom : la dernière commande choisie, sinon celle du fichier JavaScript ouvert, sinon la première du projet.
    pub(crate) fn run_named(&mut self, label: Option<&str>, cx: &mut Context<Self>) {
        let last = self.last_task.as_ref().filter(|_| label.is_none());
        let task = last.cloned().or_else(|| {
            self.all_tasks(cx)
                .into_iter()
                .find(|t| label.is_none_or(|l| t.label == l))
        });
        match task {
            Some(task) => self.run_chosen(task, cx),
            None => self.report("Aucune commande détectée dans ce projet", cx),
        }
    }

    pub(super) fn choose_task(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let labels: Vec<String> = self.all_tasks(cx).into_iter().map(|t| t.label).collect();
        if labels.is_empty() {
            return self.report("Aucune commande détectée dans ce projet", cx);
        }
        self.show_palette(Palette::tasks, labels, window, cx);
    }

    pub(crate) fn toggle_terminal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.panel == Some(Panel::Terminal) {
            self.panel = None;
            match self.tabs.is_empty() {
                true => self.focus.focus(window, cx),
                false => self.activate(self.active, window, cx),
            }
        } else if let Some(terminal) = self.open_terminal(cx) {
            self.panel = Some(Panel::Terminal);
            terminal.update(cx, |terminal, cx| terminal.focus(window, cx));
        }
        cx.notify();
    }
}

impl Workspace {
    fn register_actions(&mut self, root: Div, cx: &mut Context<Self>) -> Div {
        root.on_action(cx.listener(Self::open_folder))
            .on_action(
                cx.listener(|this, _: &ToggleCommit, window, cx| this.toggle_commit(window, cx)),
            )
            .on_action(cx.listener(|this, _: &SaveAll, _, cx| {
                if this.save_all(cx) {
                    this.refresh_git(cx);
                    this.report("Tout est enregistré", cx);
                }
            }))
            .on_action(cx.listener(|this, _: &FindUsages, window, cx| this.find_usages(window, cx)))
            .on_action(cx.listener(|this, _: &Rename, window, cx| this.start_rename(window, cx)))
            .on_action(cx.listener(|this, _: &Format, window, cx| this.format(window, cx)))
            .on_action(
                cx.listener(|this, _: &CodeActions, window, cx| this.show_actions(window, cx)),
            )
            .on_action(cx.listener(|this, _: &GoBack, window, cx| this.go(true, window, cx)))
            .on_action(cx.listener(|this, _: &GoForward, window, cx| this.go(false, window, cx)))
            .on_action(
                cx.listener(|this, _: &FindSymbol, window, cx| this.open_symbols(window, cx)),
            )
            .on_action(
                cx.listener(|this, _: &FileStructure, window, cx| this.file_structure(window, cx)),
            )
            .on_action(cx.listener(|this, _: &ToggleProblems, _, cx| this.toggle_problems(cx)))
            .on_action(
                cx.listener(|this, _: &NewFile, window, cx| {
                    this.ask_path(Mode::NewFile, window, cx)
                }),
            )
            .on_action(cx.listener(|this, _: &MoveFile, window, cx| {
                this.ask_path(Mode::MoveFile, window, cx)
            }))
            .on_action(cx.listener(|this, _: &Branches, window, cx| this.choose_branch(window, cx)))
            .on_action(cx.listener(|this, _: &ToggleBreakpoint, _, cx| this.toggle_breakpoint(cx)))
            .on_action(
                cx.listener(|this, _: &StartDebug, window, cx| this.start_debugging(window, cx)),
            )
            .on_action(cx.listener(|this, _: &Resume, _, cx| this.resume("continue", cx)))
            .on_action(cx.listener(|this, _: &StepOver, _, cx| this.resume("next", cx)))
            .on_action(cx.listener(|this, _: &StepInto, _, cx| this.resume("stepIn", cx)))
            .on_action(cx.listener(|this, _: &StepOut, _, cx| this.resume("stepOut", cx)))
            .on_action(cx.listener(|this, _: &StopDebug, _, cx| this.stop_debugging(cx)))
            .on_action(cx.listener(Self::save))
            .on_action(cx.listener(Self::close_active))
            .on_action(cx.listener(Self::quit))
            .on_action(cx.listener(|this, _: &FindFile, window, cx| {
                this.open_palette(Mode::Files, window, cx)
            }))
            .on_action(cx.listener(|this, _: &FindText, window, cx| {
                this.open_palette(Mode::Text, window, cx)
            }))
            .on_action(cx.listener(|this, _: &RunFirst, _, cx| this.run_named(None, cx)))
            .on_action(cx.listener(|this, _: &ChooseTask, window, cx| this.choose_task(window, cx)))
            .on_action(cx.listener(|this, _: &TogglePanel, _, cx| {
                this.panel = match this.panel {
                    Some(Panel::Output) => None,
                    _ => Some(Panel::Output),
                };
                cx.notify();
            }))
            .on_action(
                cx.listener(|this, _: &ToggleTerminal, window, cx| {
                    this.toggle_terminal(window, cx)
                }),
            )
            .on_action(cx.listener(|this, _: &ToggleSidebar, _, cx| this.toggle_sidebar(cx)))
            .on_action(
                cx.listener(|this, _: &NewFromTemplate, window, cx| {
                    this.choose_template(window, cx)
                }),
            )
            .on_action(cx.listener(|this, _: &ShowStack, window, cx| this.show_stack(window, cx)))
            .on_action(
                cx.listener(|this, _: &TreeNewFile, window, cx| this.tree_new_file(window, cx)),
            )
            .on_action(cx.listener(|this, _: &TreeRename, window, cx| this.tree_rename(window, cx)))
            .on_action(cx.listener(|this, _: &TreeCopyPath, _, cx| this.tree_copy_path(cx)))
            .on_action(cx.listener(|this, _: &TreeReveal, _, cx| this.tree_reveal(cx)))
            .on_action(cx.listener(|this, _: &TreeDelete, window, cx| this.tree_delete(window, cx)))
            .on_action(cx.listener(|this, _: &TreeCreateTest, window, cx| {
                if let Some(file) = this.target.clone() {
                    this.create_test(file, window, cx)
                }
            }))
            .on_action(cx.listener(|this, _: &CreateTest, window, cx| {
                match this.tabs.get(this.active) {
                    Some(tab) => {
                        let file = tab.document.path().to_path_buf();
                        this.create_test(file, window, cx)
                    }
                    None => this.report("Ouvrez d'abord un fichier", cx),
                }
            }))
            .on_action(cx.listener(|this, _: &FindTodos, window, cx| this.find_todos(window, cx)))
            .on_action(cx.listener(|this, _: &FindEverywhere, window, cx| {
                let roots = this.project_roots();
                this.show_palette(Palette::everywhere, roots, window, cx)
            }))
            .on_action(cx.listener(|this, _: &ShowRepositories, _, cx| this.show_repositories(cx)))
            .on_action(cx.listener(|this, _: &ShowDocker, _, cx| this.show_docker(cx)))
            .on_action(cx.listener(|this, _: &ShowGithub, _, cx| this.show_github(cx)))
            .on_action(cx.listener(|this, _: &ShowKube, _, cx| this.show_kube(cx)))
            .on_action(
                cx.listener(|this, _: &SshTerminal, window, cx| this.ssh_terminal(window, cx)),
            )
            .on_action(cx.listener(|this, _: &SshOpenFolder, window, cx| this.ssh_open(window, cx)))
            .on_action(
                cx.listener(|this, _: &RemoteTerminal, window, cx| {
                    this.remote_terminal(window, cx)
                }),
            )
            .on_action(cx.listener(|this, _: &RemotePull, window, cx| this.remote_pull(window, cx)))
            .on_action(cx.listener(|this, _: &RemotePushAll, _, cx| this.remote_push_all(cx)))
            .on_action(
                cx.listener(|this, _: &RemoteRun, window, cx| this.remote_command(window, cx)),
            )
            .on_action(
                cx.listener(|this, _: &PluginsManage, window, cx| this.plugins_manage(window, cx)),
            )
            .on_action(cx.listener(|this, _: &PluginsRun, window, cx| this.plugins_run(window, cx)))
            .on_action(
                cx.listener(|this, _: &CheckUpdate, window, cx| this.check_update(window, cx)),
            )
            .on_action(cx.listener(|this, _: &ShowTools, _, cx| this.show_tools(cx)))
            .on_action(cx.listener(|this, _: &InstallUpdate, _, cx| this.install_update(cx)))
            .on_action(
                cx.listener(|this, _: &ToggleUpdateCheck, _, cx| this.toggle_update_check(cx)),
            )
            .on_action(cx.listener(|this, _: &AssistantExplain, window, cx| {
                this.assistant_start(assistant::Job::Explain, window, cx)
            }))
            .on_action(cx.listener(|this, _: &AssistantAsk, window, cx| {
                this.assistant_ask_text(false, window, cx)
            }))
            .on_action(cx.listener(|this, _: &AssistantEdit, window, cx| {
                this.assistant_ask_text(true, window, cx)
            }))
            .on_action(cx.listener(|this, _: &AssistantCommit, window, cx| {
                this.assistant_start(assistant::Job::Commit, window, cx)
            }))
            .on_action(
                cx.listener(|this, _: &AssistantSetup, window, cx| {
                    this.assistant_setup(window, cx)
                }),
            )
            .on_action(cx.listener(|this, _: &ToggleAnnotation, _, cx| this.toggle_annotation(cx)))
            .on_action(
                cx.listener(|this, _: &ToggleAnnotateMode, _, cx| this.toggle_annotate_mode(cx)),
            )
            .on_action(
                cx.listener(|this, _: &ShowLineCommit, window, cx| {
                    this.show_line_commit(window, cx)
                }),
            )
            .on_action(cx.listener(|this, _: &CopyLineHash, _, cx| this.copy_line_hash(cx)))
            .on_action(cx.listener(|this, _: &BrowseAnnotation, window, cx| {
                this.browse_annotation(window, cx)
            }))
            .on_action(cx.listener(|this, _: &RunCoverage, _, cx| this.run_coverage(cx)))
            .on_action(cx.listener(|this, _: &ClearCoverage, _, cx| this.clear_coverage(cx)))
            .on_action(cx.listener(|this, _: &GitClone, window, cx| {
                this.show_palette(Palette::path, (Mode::Clone, String::new()), window, cx)
            }))
            .on_action(cx.listener(|this, _: &ToggleComment, window, cx| {
                this.edit_lines(lines::LineEdit::Comment, window, cx)
            }))
            .on_action(cx.listener(|this, _: &DuplicateLine, window, cx| {
                this.edit_lines(lines::LineEdit::Duplicate, window, cx)
            }))
            .on_action(cx.listener(|this, _: &SelectNextOccurrence, _, cx| {
                this.select_occurrences(false, cx)
            }))
            .on_action(cx.listener(|this, _: &SelectAllOccurrences, _, cx| {
                this.select_occurrences(true, cx)
            }))
            .on_action(
                cx.listener(|this, _: &InsertSnippet, window, cx| this.snippet_command(window, cx)),
            )
            .on_action(cx.listener(|this, _: &DeleteLine, window, cx| {
                this.edit_lines(lines::LineEdit::Delete, window, cx)
            }))
            .on_action(cx.listener(|this, _: &MoveLineUp, window, cx| {
                this.edit_lines(lines::LineEdit::Up, window, cx)
            }))
            .on_action(cx.listener(|this, _: &MoveLineDown, window, cx| {
                this.edit_lines(lines::LineEdit::Down, window, cx)
            }))
            .on_action(
                cx.listener(|this, _: &OpenRelated, window, cx| this.open_related(window, cx)),
            )
            .on_action(
                cx.listener(|this, _: &ShowPostgres, window, cx| this.choose_postgres(window, cx)),
            )
            .on_action(cx.listener(|this, _: &NextProblem, window, cx| {
                this.jump_to_problem(true, window, cx)
            }))
            .on_action(cx.listener(|this, _: &PreviousProblem, window, cx| {
                this.jump_to_problem(false, window, cx)
            }))
            .on_action(cx.listener(|this, _: &NewScratch, window, cx| {
                this.show_palette(Palette::path, (Mode::Scratch, "rs".into()), window, cx)
            }))
            .on_action(cx.listener(|this, _: &ToggleAutosave, _, cx| this.toggle_autosave(cx)))
            .on_action(cx.listener(|this, _: &ShowSettings, _, cx| this.show_settings(cx)))
            .on_action(cx.listener(|this, _: &ShowParameters, _, cx| this.ask_signature(cx)))
            .on_action(cx.listener(|this, _: &CloseOtherTabs, window, cx| {
                this.close_others(true, window, cx)
            }))
            .on_action(cx.listener(|this, _: &CloseAllTabs, window, cx| {
                this.close_others(false, window, cx)
            }))
            .on_action(cx.listener(|this, _: &ReopenTab, window, cx| this.reopen_tab(window, cx)))
            .on_action(cx.listener(|this, _: &ToggleBookmark, _, cx| this.toggle_bookmark(cx)))
            .on_action(
                cx.listener(|this, _: &ShowBookmarks, window, cx| this.show_bookmarks(window, cx)),
            )
            .on_action(
                cx.listener(|this, _: &LocalHistory, window, cx| {
                    this.show_local_history(window, cx)
                }),
            )
            .on_action(cx.listener(|this, _: &GitMerge, window, cx| this.choose_merge(window, cx)))
            .on_action(
                cx.listener(|this, _: &GitRebase, window, cx| this.choose_rebase(window, cx)),
            )
            .on_action(
                cx.listener(|this, _: &GitAbortMerge, window, cx| this.abort_operation(window, cx)),
            )
            .on_action(cx.listener(|this, _: &GitResolveConflicts, window, cx| {
                this.open_conflicts(window, cx)
            }))
            .on_action(
                cx.listener(|this, _: &GitContinue, window, cx| {
                    this.continue_operation(window, cx)
                }),
            )
            .on_action(cx.listener(|this, _: &GitStash, window, cx| this.stash(false, window, cx)))
            .on_action(cx.listener(|this, _: &GitUnstash, window, cx| this.stash(true, window, cx)))
            .on_action(cx.listener(|this, _: &SendRequest, _, cx| this.send_request(cx)))
            .on_action(cx.listener(|this, _: &FindImplementations, window, cx| {
                this.find_implementations(window, cx)
            }))
            .on_action(
                cx.listener(|this, _: &FindCallers, window, cx| this.find_callers(window, cx)),
            )
            .on_action(
                cx.listener(|this, _: &SplitEditor, window, cx| this.toggle_split(window, cx)),
            )
            .on_action(cx.listener(|this, _: &ZoomIn, _, cx| this.zoom(Some(1.), cx)))
            .on_action(cx.listener(|this, _: &ZoomOut, _, cx| this.zoom(Some(-1.), cx)))
            .on_action(cx.listener(|this, _: &ZoomReset, _, cx| this.zoom(None, cx)))
            .on_action(
                cx.listener(|this, _: &ToggleFormatOnSave, _, cx| this.toggle_format_on_save(cx)),
            )
            .on_action(cx.listener(|this, _: &ToggleFixOnSave, _, cx| this.toggle_fix_on_save(cx)))
            .on_action(cx.listener(|this, _: &ToggleLint, _, cx| this.toggle_lint(cx)))
            .on_action(cx.listener(|this, _: &BreakpointCondition, window, cx| {
                this.ask_condition(window, cx)
            }))
            .on_action(cx.listener(|this, _: &GitFetch, _, cx| this.sync(git::Remote::Fetch, cx)))
            .on_action(cx.listener(|this, _: &GitPull, _, cx| this.sync(git::Remote::Pull, cx)))
            .on_action(cx.listener(|this, _: &GitPush, _, cx| this.sync(git::Remote::Push, cx)))
            .on_action(
                cx.listener(|this, _: &ReplaceInFiles, window, cx| this.show_replace(window, cx)),
            )
            .on_action(cx.listener(|this, _: &TogglePreview, _, cx| this.toggle_preview(cx)))
            .on_action(cx.listener(|this, _: &NewWindow, window, cx| this.new_window(window, cx)))
            .on_action(cx.listener(|_, _: &NextProject, _, cx| cx.emit(WorkspaceEvent::Cycle(1))))
            .on_action(
                cx.listener(|_, _: &PreviousProject, _, cx| cx.emit(WorkspaceEvent::Cycle(-1))),
            )
            .on_action(
                cx.listener(|this, _: &ToggleServices, _, cx| {
                    this.toggle_panel(Panel::Services, cx)
                }),
            )
            .on_action(
                cx.listener(|this, _: &ToggleQuality, _, cx| this.toggle_panel(Panel::Quality, cx)),
            )
            .on_action(
                cx.listener(|this, _: &ToggleSecurity, _, cx| {
                    this.toggle_panel(Panel::Security, cx)
                }),
            )
            .on_action(cx.listener(|this, _: &RunTests, _, cx| this.run_tests(Vec::new(), cx)))
            .on_action(cx.listener(|this, _: &SecurityRescan, _, cx| {
                this.security_command(SecurityCommand::Rescan, cx)
            }))
            .on_action(cx.listener(|this, _: &SecurityVulnerabilities, _, cx| {
                this.security_command(SecurityCommand::Vulnerabilities, cx)
            }))
            .on_action(cx.listener(|this, _: &SecurityUpdates, _, cx| {
                this.security_command(SecurityCommand::Updates, cx)
            }))
            .on_action(cx.listener(|this, _: &SecurityReport, _, cx| {
                this.security_command(SecurityCommand::Report, cx)
            }))
            .on_action(cx.listener(|this, _: &SecuritySbom, _, cx| {
                this.security_command(SecurityCommand::Sbom, cx)
            }))
            .on_action(cx.listener(|this, _: &SecuritySarif, _, cx| {
                this.security_command(SecurityCommand::Sarif, cx)
            }))
            .on_action(cx.listener(|this, _: &SecurityHistory, _, cx| {
                this.security_command(SecurityCommand::History, cx)
            }))
            .on_action(cx.listener(|this, _: &SecurityNotices, _, cx| {
                this.security_command(SecurityCommand::Notices, cx)
            }))
            .on_action(cx.listener(|this, _: &QualityFix, window, cx| this.quality_fix(window, cx)))
            .on_action(cx.listener(|this, _: &QualityLint, _, cx| this.quality_lint(cx)))
            .on_action(cx.listener(|this, _: &QualityFormatProject, _, cx| {
                this.quality_project("formater le projet", cx)
            }))
            .on_action(cx.listener(|this, _: &QualityCheckProject, _, cx| {
                this.quality_project("analyser le projet", cx)
            }))
            .on_action(cx.listener(|this, _: &QualityFixProject, _, cx| {
                this.quality_project("corriger le projet", cx)
            }))
            .on_action(cx.listener(|this, _: &RunTestAtCursor, _, cx| this.run_test_at_cursor(cx)))
            .on_action(cx.listener(|this, _: &ToggleTheme, _, cx| this.toggle_theme(cx)))
            .on_action(
                cx.listener(|this, _: &SearchEverywhere, window, cx| {
                    this.open_commands(window, cx)
                }),
            )
            .on_action(
                cx.listener(|this, _: &RecentFiles, window, cx| this.open_recent(window, cx)),
            )
            .on_action(
                cx.listener(|this, _: &NextChange, window, cx| this.go_to_change(true, window, cx)),
            )
            .on_action(cx.listener(|this, _: &PreviousChange, window, cx| {
                this.go_to_change(false, window, cx)
            }))
            .on_action(
                cx.listener(|this, _: &RevertChange, window, cx| this.revert_change(window, cx)),
            )
            .on_action(cx.listener(|this, _: &ExpandSelection, window, cx| {
                this.expand_selection(window, cx)
            }))
            .on_action(cx.listener(|this, _: &ShrinkSelection, _, cx| this.shrink_selection(cx)))
            .on_action(cx.listener(|this, _: &FileHistory, window, cx| {
                this.show_file_history(false, window, cx)
            }))
            .on_action(cx.listener(|this, _: &SelectionHistory, window, cx| {
                this.show_file_history(true, window, cx)
            }))
            .on_action(
                cx.listener(|this, _: &GitStashNamed, window, cx| this.stash_named(window, cx)),
            )
            .on_action(cx.listener(|this, _: &GitStashApply, window, cx| {
                this.choose_stash(gitmore::GitChoice::StashApply, window, cx)
            }))
            .on_action(cx.listener(|this, _: &GitStashPop, window, cx| {
                this.choose_stash(gitmore::GitChoice::StashPop, window, cx)
            }))
            .on_action(cx.listener(|this, _: &GitStashDrop, window, cx| {
                this.choose_stash(gitmore::GitChoice::StashDrop, window, cx)
            }))
            .on_action(cx.listener(|this, _: &GitStashShow, window, cx| {
                this.choose_stash(gitmore::GitChoice::StashShow, window, cx)
            }))
            .on_action(cx.listener(|this, _: &GitTagCreate, window, cx| this.tag_here(window, cx)))
            .on_action(cx.listener(|this, _: &GitTagDelete, window, cx| {
                this.choose_tag(gitmore::GitChoice::TagDelete, window, cx)
            }))
            .on_action(cx.listener(|this, _: &GitTagPush, window, cx| {
                this.choose_tag(gitmore::GitChoice::TagPush, window, cx)
            }))
            .on_action(cx.listener(|this, _: &GitBranchDelete, window, cx| {
                this.choose_branch_to(gitmore::GitChoice::BranchDelete, window, cx)
            }))
            .on_action(cx.listener(|this, _: &GitBranchRename, window, cx| {
                this.choose_branch_to(gitmore::GitChoice::BranchRename, window, cx)
            }))
            .on_action(
                cx.listener(|this, _: &GitUndoCommit, window, cx| this.undo_commit(window, cx)),
            )
            .on_action(cx.listener(|this, _: &GitReflog, window, cx| this.show_reflog(window, cx)))
            .on_action(cx.listener(|this, _: &GitRestoreFile, window, cx| {
                this.choose_restore_commit(window, cx)
            }))
            .on_action(cx.listener(|this, _: &GitCompare, window, cx| {
                this.choose_branch_to(gitmore::GitChoice::Compare, window, cx)
            }))
            .on_action(cx.listener(|this, _: &GitCompareFile, window, cx| {
                this.choose_compare_file(window, cx)
            }))
            .on_action(
                cx.listener(|this, _: &GitBisectStart, window, cx| this.bisect_start(window, cx)),
            )
            .on_action(cx.listener(|this, _: &GitBisectGood, window, cx| {
                this.bisect_mark(Some("good"), window, cx)
            }))
            .on_action(cx.listener(|this, _: &GitBisectBad, window, cx| {
                this.bisect_mark(Some("bad"), window, cx)
            }))
            .on_action(cx.listener(|this, _: &GitBisectSkip, window, cx| {
                this.bisect_mark(Some("skip"), window, cx)
            }))
            .on_action(
                cx.listener(|this, _: &GitBisectEnd, window, cx| {
                    this.bisect_mark(None, window, cx)
                }),
            )
            .on_action(
                cx.listener(|this, _: &GitForcePush, window, cx| {
                    this.confirm_force_push(window, cx)
                }),
            )
            .on_action(cx.listener(|this, _: &GitCheckoutRemote, window, cx| {
                this.choose_remote_branch(window, cx)
            }))
            .on_action(cx.listener(|this, _: &GitOutgoing, window, cx| {
                this.show_sync_range(true, window, cx)
            }))
            .on_action(cx.listener(|this, _: &GitIncoming, window, cx| {
                this.show_sync_range(false, window, cx)
            }))
            .on_action(cx.listener(|this, _: &GitWorktreeOpen, window, cx| {
                this.choose_worktree(gitmore::GitChoice::WorktreeOpen, window, cx)
            }))
            .on_action(
                cx.listener(|this, _: &GitWorktreeAdd, window, cx| this.add_worktree(window, cx)),
            )
            .on_action(cx.listener(|this, _: &GitWorktreeRemove, window, cx| {
                this.choose_worktree(gitmore::GitChoice::WorktreeRemove, window, cx)
            }))
            .on_action(cx.listener(|this, _: &TreeIgnore, _, cx| this.tree_ignore(cx)))
            .on_action(cx.listener(|this, _: &GoToType, window, cx| this.go_to_type(window, cx)))
            .on_action(cx.listener(|this, _: &ToggleHints, _, cx| this.toggle_hints(cx)))
            .on_action(cx.listener(|this, _: &GoToLine, window, cx| this.ask_line(window, cx)))
    }
}

#[cfg(test)]
mod shortcut_tests {
    use std::collections::HashMap;

    /// Hors du Mac, ⌘ et Ctrl deviennent la même touche : deux actions ne doivent pas se retrouver sur une combinaison.
    #[test]
    fn no_two_actions_share_a_shortcut_on_windows_and_linux() {
        let source = include_str!("workspace.rs");
        let mut taken: HashMap<Vec<&str>, (String, String)> = HashMap::new();
        for binding in source.split("KeyBinding::new(").skip(1) {
            let Some((keys, rest)) = binding
                .trim_start()
                .strip_prefix("key(\"")
                .and_then(|b| b.split_once("\")"))
            else {
                continue;
            };
            let action = rest
                .trim_start_matches([',', ' ', '\n'])
                .split([',', ')'])
                .next()
                .unwrap_or_default()
                .to_owned();
            let other = rsdev_core::platform::key_binding(keys, false).leak();
            // L'ordre des touches tenues ne compte pas : « alt-ctrl-l » et « ctrl-alt-l » sont la même.
            let mut parts: Vec<&str> = other.split('-').collect();
            parts.sort_unstable();
            if let Some((mac, first)) = taken.insert(parts, (keys.to_owned(), action.clone())) {
                assert_eq!(first, action, "{mac} et {keys} donnent {other}");
            }
        }
        assert!(taken.len() > 60, "{}", taken.len());
    }
}

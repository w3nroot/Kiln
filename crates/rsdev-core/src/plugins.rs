//! Les greffons : un dossier avec un `kiln-plugin.json` qui ajoute des commandes, des actions à l'enregistrement, des
//! serveurs de langage et des extraits de code, sans toucher au code de Kiln.
//!
//! Où ils vivent : ceux de l'utilisateur dans `plugins/` à côté de l'état de Kiln (toujours actifs), ceux d'un projet dans
//! `.kiln/plugins/` (actifs seulement quand l'utilisateur a dit faire confiance au projet : un greffon lance des programmes,
//! on n'exécute pas ce que contient un dépôt cloné sans qu'on l'ait décidé).
//!
//! Un greffon ne lance jamais de shell : chaque commande est un programme et ses arguments, où `{file}`, `{dir}`, `{name}`,
//! `{ext}` et `{project}` sont remplacés tels quels (un nom de fichier étrange ne peut donc rien injecter). Un programme
//! `./outil` est cherché dans le dossier du greffon, de même qu'un argument `./script.py` qui y existe.
//!
//! ```json
//! {
//!   "name": "Majuscules", "version": "1.0.0", "description": "…",
//!   "commands": [{"title": "Tout en majuscules", "run": ["python3", "./up.py", "{file}"], "extensions": ["txt"], "reload": true}],
//!   "on_save": [{"run": ["./lint.sh", "{file}"], "extensions": ["sh"]}],
//!   "servers": [{"name": "lua", "program": "lua-language-server", "languages": {"lua": "lua"}, "install": "brew install lua-language-server"}],
//!   "snippets": "snippets.json"
//! }
//! ```

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::Deserialize;

use crate::task::Task;

pub const MANIFEST: &str = "kiln-plugin.json";

fn yes() -> bool {
    true
}

/// Une commande du greffon, lancée à la demande.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Command {
    pub title: String,
    /// Le programme puis ses arguments.
    pub run: Vec<String>,
    /// Les extensions de fichier pour lesquelles elle a un sens (vide : toutes, et sans fichier ouvert aussi).
    #[serde(default)]
    pub extensions: Vec<String>,
    /// Enregistrer les fichiers avant de la lancer.
    #[serde(default = "yes")]
    pub save_first: bool,
    /// Relire les fichiers du disque quand elle a fini (elle les réécrit).
    #[serde(default)]
    pub reload: bool,
}

/// Une action lancée après chaque enregistrement d'un fichier concerné.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Hook {
    pub run: Vec<String>,
    #[serde(default)]
    pub extensions: Vec<String>,
    #[serde(default)]
    pub reload: bool,
}

/// Un serveur de langage de plus.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct ServerDef {
    pub name: String,
    pub program: String,
    #[serde(default)]
    pub args: Vec<String>,
    /// Extension → identifiant de langage à annoncer au serveur.
    pub languages: BTreeMap<String, String>,
    /// Un fichier que le dossier doit contenir pour que le serveur ait un sens.
    #[serde(default)]
    pub marker: Option<String>,
    /// Comment l'installer s'il manque.
    #[serde(default)]
    pub install: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize)]
#[serde(default)]
pub struct Manifest {
    pub name: String,
    pub version: String,
    pub description: String,
    pub commands: Vec<Command>,
    pub on_save: Vec<Hook>,
    pub servers: Vec<ServerDef>,
    /// Un fichier d'extraits (même format que `snippets.json`), relatif au dossier du greffon.
    pub snippets: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plugin {
    pub dir: PathBuf,
    pub manifest: Manifest,
    /// Vrai pour un greffon de projet (`.kiln/plugins/`).
    pub project: bool,
}

/// Les dossiers des greffons de l'utilisateur.
pub fn user_dir() -> Option<PathBuf> {
    crate::state::default_path().map(|p| p.with_file_name("plugins"))
}

pub fn project_dir(root: &Path) -> PathBuf {
    root.join(".kiln/plugins")
}

/// Lit les greffons d'un dossier : un sous-dossier par greffon. Les manifestes illisibles sont signalés, pas ignorés.
pub fn load_dir(dir: &Path, project: bool) -> (Vec<Plugin>, Vec<String>) {
    let (mut plugins, mut errors) = (Vec::new(), Vec::new());
    let Ok(entries) = std::fs::read_dir(dir) else {
        return (plugins, errors);
    };
    let mut folders: Vec<PathBuf> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .collect();
    folders.sort();
    for folder in folders {
        let file = folder.join(MANIFEST);
        let Ok(text) = std::fs::read_to_string(&file) else {
            continue;
        };
        match serde_json::from_str::<Manifest>(&text) {
            Ok(mut manifest) => {
                if manifest.name.trim().is_empty() {
                    manifest.name = folder
                        .file_name()
                        .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
                }
                plugins.push(Plugin {
                    dir: folder,
                    manifest,
                    project,
                });
            }
            Err(error) => errors.push(format!("{} : {error}", file.display())),
        }
    }
    (plugins, errors)
}

/// Tous les greffons actifs : ceux de l'utilisateur, puis ceux du projet si `trust_project`. Les erreurs de lecture
/// suivent.
pub fn load(root: Option<&Path>, trust_project: bool) -> (Vec<Plugin>, Vec<String>) {
    let (mut plugins, mut errors) =
        user_dir().map_or_else(Default::default, |d| load_dir(&d, false));
    if let (Some(root), true) = (root, trust_project) {
        let (more, more_errors) = load_dir(&project_dir(root), true);
        plugins.extend(more);
        errors.extend(more_errors);
    }
    (plugins, errors)
}

/// Combien de greffons le projet apporte (sans les activer).
pub fn project_count(root: &Path) -> usize {
    load_dir(&project_dir(root), true).0.len()
}

/// Ce que les commandes peuvent désigner.
#[derive(Debug, Clone)]
pub struct Context {
    pub project: PathBuf,
    pub file: Option<PathBuf>,
}

fn matches_extension(extensions: &[String], file: Option<&Path>) -> bool {
    if extensions.is_empty() {
        return true;
    }
    file.and_then(|f| f.extension())
        .and_then(|e| e.to_str())
        .is_some_and(|e| {
            extensions
                .iter()
                .any(|x| x.trim_start_matches('.').eq_ignore_ascii_case(e))
        })
}

/// Remplace les marques d'un argument. `None` si l'argument a besoin d'un fichier et qu'il n'y en a pas.
fn expand(argument: &str, ctx: &Context) -> Option<String> {
    let mut out = argument.to_owned();
    if out.contains("{project}") {
        out = out.replace("{project}", &ctx.project.to_string_lossy());
    }
    for mark in ["{file}", "{dir}", "{name}", "{ext}"] {
        if !out.contains(mark) {
            continue;
        }
        let file = ctx.file.as_deref()?;
        let value = match mark {
            "{file}" => file.to_string_lossy().into_owned(),
            "{dir}" => file
                .parent()
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_default(),
            "{name}" => file
                .file_stem()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default(),
            _ => file
                .extension()
                .map(|e| e.to_string_lossy().into_owned())
                .unwrap_or_default(),
        };
        out = out.replace(mark, &value);
    }
    Some(out)
}

/// Le programme et les arguments d'une commande de greffon, prêts à lancer.
pub fn resolve(
    plugin: &Plugin,
    run: &[String],
    ctx: &Context,
) -> Result<(String, Vec<String>), String> {
    let (program, args) = run.split_first().ok_or("la commande est vide")?;
    let program = if program.starts_with("./") {
        plugin
            .dir
            .join(program.trim_start_matches("./"))
            .to_string_lossy()
            .into_owned()
    } else {
        crate::lsp::find_program(program)
            .map_or_else(|| program.clone(), |p| p.to_string_lossy().into_owned())
    };
    let args = args
        .iter()
        .map(|a| {
            // `python3 ./up.py` : un script du greffon s'écrit relativement à son dossier, s'il y existe.
            let own = a
                .strip_prefix("./")
                .map(|r| plugin.dir.join(r))
                .filter(|p| p.is_file());
            match own {
                Some(path) => Ok(path.to_string_lossy().into_owned()),
                None => expand(a, ctx).ok_or_else(|| format!("« {a} » demande un fichier ouvert")),
            }
        })
        .collect::<Result<Vec<_>, _>>()?;
    Ok((program, args))
}

/// Une commande de greffon prête à lancer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginTask {
    pub task: Task,
    pub reload: bool,
    pub save_first: bool,
}

/// Les commandes qu'on peut lancer maintenant (le fichier ouvert décide des extensions), sous forme de tâches.
pub fn tasks(plugins: &[Plugin], ctx: &Context) -> Vec<PluginTask> {
    let mut out = Vec::new();
    for plugin in plugins {
        for command in &plugin.manifest.commands {
            if !matches_extension(&command.extensions, ctx.file.as_deref()) {
                continue;
            }
            if let Ok((program, args)) = resolve(plugin, &command.run, ctx) {
                out.push(PluginTask {
                    task: Task {
                        dir: None,
                        label: format!("{} : {}", plugin.manifest.name, command.title),
                        program,
                        args,
                    },
                    reload: command.reload,
                    save_first: command.save_first,
                });
            }
        }
    }
    out
}

/// Les actions à lancer après l'enregistrement de `file`.
pub fn hooks<'a>(plugins: &'a [Plugin], file: &Path) -> Vec<(&'a Plugin, &'a Hook)> {
    plugins
        .iter()
        .flat_map(|p| p.manifest.on_save.iter().map(move |h| (p, h)))
        .filter(|(_, h)| matches_extension(&h.extensions, Some(file)))
        .collect()
}

/// Les fichiers d'extraits des greffons.
pub fn snippet_files(plugins: &[Plugin]) -> Vec<PathBuf> {
    plugins
        .iter()
        .filter_map(|p| p.manifest.snippets.as_ref().map(|s| p.dir.join(s)))
        .collect()
}

/// Enregistre les serveurs de langage des greffons (sans effet pour un nom déjà connu).
pub fn register_servers(plugins: &[Plugin]) {
    for plugin in plugins {
        for server in &plugin.manifest.servers {
            crate::lsp::register_server(server);
        }
    }
}

/// Le manifeste d'un greffon d'exemple, écrit par « Greffons : créer un greffon ».
pub fn template(name: &str) -> String {
    format!(
        "{{\n  \"name\": \"{name}\",\n  \"version\": \"0.1.0\",\n  \"description\": \"Décrivez ce que fait ce greffon\",\n  \"commands\": [\n    {{\n      \"title\": \"Afficher le fichier ouvert\",\n      \"run\": [\"echo\", \"fichier : {{file}} dans {{project}}\"],\n      \"save_first\": true\n    }}\n  ],\n  \"on_save\": [],\n  \"servers\": [],\n  \"snippets\": null\n}}\n"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(name: &str) -> PathBuf {
        static COUNT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "kiln-plugins-{name}-{}-{}",
            std::process::id(),
            COUNT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn write(dir: &Path, relative: &str, text: &str) {
        let file = dir.join(relative);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, text).unwrap();
    }

    const MANIFEST_TEXT: &str = r#"{
        "name": "Outils", "version": "1.2.0", "description": "des outils",
        "commands": [
            {"title": "Majuscules", "run": ["python3", "./up.py", "{file}"], "extensions": ["txt", ".md"], "reload": true},
            {"title": "Version", "run": ["git", "-C", "{project}", "--version"], "save_first": false}
        ],
        "on_save": [{"run": ["./check.sh", "{file}"], "extensions": ["sh"]}],
        "servers": [{"name": "lua-essai", "program": "lua-language-server", "languages": {"luaessai": "lua"}, "install": "brew install lua-language-server"}],
        "snippets": "snippets.json"
    }"#;

    #[test]
    fn manifests_are_read_with_their_defaults_and_bad_ones_are_reported() {
        let root = dir("load");
        write(&root, "outils/kiln-plugin.json", MANIFEST_TEXT);
        write(
            &root,
            "sans-nom/kiln-plugin.json",
            r#"{"commands": [{"title": "x", "run": ["true"]}]}"#,
        );
        write(&root, "casse/kiln-plugin.json", "{ pas du json");
        write(&root, "sans-manifeste/readme.txt", "rien");
        let (plugins, errors) = load_dir(&root, false);
        assert_eq!(plugins.len(), 2, "{plugins:?}");
        assert_eq!(errors.len(), 1);
        assert!(errors[0].contains("casse"), "{errors:?}");
        let outils = plugins
            .iter()
            .find(|p| p.manifest.name == "Outils")
            .unwrap();
        assert_eq!(outils.manifest.commands.len(), 2);
        assert!(outils.manifest.commands[0].save_first && outils.manifest.commands[0].reload);
        assert!(!outils.manifest.commands[1].save_first);
        // Sans nom, c'est le nom du dossier.
        assert!(plugins.iter().any(|p| p.manifest.name == "sans-nom"));
        assert_eq!(project_count(&root), 0);
    }

    #[test]
    fn commands_are_filtered_by_file_and_arguments_are_substituted_verbatim() {
        let root = dir("tasks");
        write(&root, "outils/kiln-plugin.json", MANIFEST_TEXT);
        write(&root, "outils/up.py", "print('x')");
        let (plugins, _) = load_dir(&root, false);
        let project = PathBuf::from("/projets/mon app");
        let file = project.join("notes/étrange 'nom'; rm -rf.txt");
        let with_file = Context {
            project: project.clone(),
            file: Some(file.clone()),
        };
        let listed = tasks(&plugins, &with_file);
        assert_eq!(listed.len(), 2);
        let (first, reload) = (&listed[0].task, listed[0].reload);
        assert_eq!(first.label, "Outils : Majuscules");
        assert!(reload && listed[0].save_first && !listed[1].save_first);
        // Le programme `./up.py` est cherché chez le greffon, le fichier passe tel quel dans un seul argument.
        assert_eq!(
            first.args[0],
            plugins[0].dir.join("up.py").to_string_lossy()
        );
        assert_eq!(first.args[1], file.to_string_lossy());
        // Un fichier d'un autre type : la commande des .txt disparaît.
        let rust = Context {
            project: project.clone(),
            file: Some(project.join("main.rs")),
        };
        assert_eq!(tasks(&plugins, &rust).len(), 1);
        // Sans fichier : celle qui n'en demande pas reste, l'autre n'est pas proposée.
        let none = Context {
            project: project.clone(),
            file: None,
        };
        let titles: Vec<String> = tasks(&plugins, &none)
            .into_iter()
            .map(|t| t.task.label)
            .collect();
        assert_eq!(titles, ["Outils : Version"]);
        assert!(
            tasks(&plugins, &none)[0]
                .task
                .args
                .contains(&"/projets/mon app".to_owned())
        );
        assert!(resolve(&plugins[0], &[], &none).is_err());
        let (name, ext) = (
            expand("{name}.{ext} dans {dir}", &with_file).unwrap(),
            expand(
                "{ext}",
                &Context {
                    project,
                    file: Some(PathBuf::from("a/b.TXT")),
                },
            )
            .unwrap(),
        );
        assert_eq!(
            name,
            format!(
                "étrange 'nom'; rm -rf.txt dans /projets/mon app{}notes",
                std::path::MAIN_SEPARATOR
            )
        );
        assert_eq!(ext, "TXT");
    }

    #[test]
    fn save_hooks_follow_extensions_and_snippet_files_resolve_inside_the_plugin() {
        let root = dir("hooks");
        write(&root, "outils/kiln-plugin.json", MANIFEST_TEXT);
        let (plugins, _) = load_dir(&root, false);
        assert_eq!(hooks(&plugins, Path::new("/x/run.sh")).len(), 1);
        assert!(hooks(&plugins, Path::new("/x/run.RS")).is_empty());
        assert_eq!(
            snippet_files(&plugins),
            [plugins[0].dir.join("snippets.json")]
        );
        let template = template("Mon greffon");
        let parsed: Manifest = serde_json::from_str(&template).unwrap();
        assert_eq!(parsed.name, "Mon greffon");
        assert_eq!(parsed.commands.len(), 1);
    }

    #[test]
    fn plugin_servers_are_registered_once_and_never_replace_built_in_ones() {
        let root = dir("servers");
        write(&root, "outils/kiln-plugin.json", MANIFEST_TEXT);
        let (plugins, _) = load_dir(&root, false);
        assert!(crate::lsp::server_for(Path::new("a.luaessai")).is_none());
        register_servers(&plugins);
        register_servers(&plugins);
        let (spec, language) = crate::lsp::server_for(Path::new("dossier/a.luaessai")).unwrap();
        assert_eq!(
            (spec.name, spec.program, language),
            ("lua-essai", "lua-language-server", "lua")
        );
        assert!(spec.install.contains("brew"));
        // Les serveurs livrés gardent la main : un greffon ne détourne pas `.rs`.
        crate::lsp::register_server(&ServerDef {
            name: "intrus".into(),
            program: "intrus".into(),
            args: Vec::new(),
            languages: BTreeMap::from([("rs".to_owned(), "rust".to_owned())]),
            marker: None,
            install: String::new(),
        });
        assert_eq!(
            crate::lsp::server_for(Path::new("a.rs")).unwrap().0.name,
            "rust-analyzer"
        );
    }

    #[test]
    fn project_plugins_only_load_when_trusted() {
        let project = dir("project");
        write(
            &project,
            ".kiln/plugins/p/kiln-plugin.json",
            r#"{"name": "Du dépôt"}"#,
        );
        assert_eq!(project_count(&project), 1);
        let (without, _) = load(Some(&project), false);
        assert!(without.iter().all(|p| !p.project));
        let (with, _) = load(Some(&project), true);
        assert!(
            with.iter()
                .any(|p| p.project && p.manifest.name == "Du dépôt")
        );
    }
}

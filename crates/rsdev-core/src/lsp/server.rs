//! Les serveurs de langage que Kiln sait lancer, et où les trouver.

use std::{
    env, fs,
    path::{Path, PathBuf},
    process::Stdio,
};

#[derive(Debug, PartialEq)]
pub struct Spec {
    /// Le nom montré à l'utilisateur, qui identifie aussi le serveur.
    pub name: &'static str,
    pub program: &'static str,
    pub args: &'static [&'static str],
    /// Les extensions prises en charge, avec l'identifiant de langage à annoncer.
    pub languages: &'static [(&'static str, &'static str)],
    /// Un fichier que le dossier doit contenir pour que le serveur ait un sens.
    pub marker: Option<&'static str>,
    /// Comment l'obtenir s'il manque.
    pub install: &'static str,
}

pub static SERVERS: &[Spec] = &[
    Spec {
        name: "rust-analyzer",
        program: "rust-analyzer",
        args: &[],
        languages: &[("rs", "rust")],
        marker: Some("Cargo.toml"),
        install: "rustup component add rust-analyzer",
    },
    Spec {
        name: "typescript",
        program: "typescript-language-server",
        args: &["--stdio"],
        languages: &[
            ("ts", "typescript"),
            ("mts", "typescript"),
            ("cts", "typescript"),
            ("tsx", "typescriptreact"),
            ("js", "javascript"),
            ("mjs", "javascript"),
            ("cjs", "javascript"),
            ("jsx", "javascriptreact"),
        ],
        marker: None,
        install: "npm install -g typescript-language-server typescript@5",
    },
    // Les modèles d'un projet Angular (`angular.json`) : liaisons, `@if`, composants, pipes.
    Spec {
        name: "angular",
        program: "ngserver",
        args: &["--stdio"],
        languages: &[("html", "html")],
        marker: Some("angular.json"),
        install: "npm install -g @angular/language-server",
    },
    Spec {
        name: "vue",
        program: "vue-language-server",
        args: &["--stdio"],
        languages: &[("vue", "vue")],
        marker: None,
        // La 3 ne travaille plus seule ; après la 2.2.10, une dépendance vient d'un dépôt git, que npm 12 refuse.
        install: "npm install -g @vue/language-server@2.2.10 typescript@5",
    },
    Spec {
        name: "svelte",
        program: "svelteserver",
        args: &["--stdio"],
        languages: &[("svelte", "svelte")],
        marker: None,
        install: "npm install -g svelte-language-server",
    },
    Spec {
        name: "jdtls",
        program: "jdtls",
        args: &[],
        languages: &[("java", "java")],
        marker: None,
        install: "brew install jdtls",
    },
    Spec {
        name: "kotlin",
        program: "kotlin-language-server",
        args: &[],
        languages: &[("kt", "kotlin"), ("kts", "kotlin")],
        marker: None,
        install: "brew install kotlin-language-server",
    },
    Spec {
        name: "gopls",
        program: "gopls",
        args: &[],
        languages: &[("go", "go")],
        marker: None,
        install: "go install golang.org/x/tools/gopls@latest",
    },
    Spec {
        name: "pyright",
        program: "pyright-langserver",
        args: &["--stdio"],
        languages: &[("py", "python")],
        marker: None,
        install: "npm install -g pyright",
    },
    Spec {
        name: "clangd",
        program: "clangd",
        args: &[],
        languages: &[
            ("c", "c"),
            ("h", "c"),
            ("cpp", "cpp"),
            ("cc", "cpp"),
            ("hpp", "cpp"),
        ],
        marker: None,
        install: "xcode-select --install",
    },
    Spec {
        name: "sourcekit-lsp",
        program: "sourcekit-lsp",
        args: &[],
        languages: &[("swift", "swift")],
        marker: None,
        install: "xcode-select --install",
    },
];

/// Les serveurs ajoutés par les greffons : leurs textes sont gardés pour toute la vie du processus, comme ceux de la table
/// ci-dessus, pour que le reste du code les manipule de la même façon.
static EXTRA: std::sync::Mutex<Vec<(&'static Spec, Vec<&'static str>)>> =
    std::sync::Mutex::new(Vec::new());

fn leak(text: &str) -> &'static str {
    Box::leak(text.to_owned().into_boxed_str())
}

/// Ajoute le serveur d'un greffon. Sans effet si le nom existe déjà, et les extensions déjà prises (par un serveur livré ou
/// par un autre greffon) lui sont retirées : un greffon n'en détourne aucune.
pub fn register_server(def: &crate::plugins::ServerDef) {
    let mut extra = EXTRA.lock().unwrap_or_else(|e| e.into_inner());
    if SERVERS.iter().any(|s| s.name == def.name) || extra.iter().any(|(s, _)| s.name == def.name) {
        return;
    }
    let taken = |extension: &str| {
        SERVERS
            .iter()
            .any(|s| s.languages.iter().any(|(e, _)| *e == extension))
            || extra
                .iter()
                .any(|(s, _)| s.languages.iter().any(|(e, _)| *e == extension))
    };
    let languages: Vec<(&'static str, &'static str)> = def
        .languages
        .iter()
        .map(|(e, l)| (e.trim_start_matches('.').to_ascii_lowercase(), l))
        .filter(|(e, _)| !taken(e))
        .map(|(e, l)| (leak(&e), leak(l)))
        .collect();
    if languages.is_empty() {
        return;
    }
    let args: Vec<&'static str> = def.args.iter().map(|a| leak(a)).collect();
    let spec: &'static Spec = Box::leak(Box::new(Spec {
        name: leak(&def.name),
        program: leak(&def.program),
        args: Box::leak(args.clone().into_boxed_slice()),
        languages: Box::leak(languages.into_boxed_slice()),
        marker: def.marker.as_deref().map(leak),
        install: leak(&def.install),
    }));
    extra.push((spec, args));
}

/// Le TypeScript que le serveur Vue doit employer : celui du projet, sinon celui installé à côté du serveur.
pub fn vue_typescript(root: &Path, program: &Path) -> Option<String> {
    let project = root.join("node_modules/typescript/lib");
    let bin = program.parent()?;
    let global = bin.parent()?.join("lib/node_modules/typescript/lib");
    // Sous Windows, npm range les paquets globaux à côté du programme.
    let windows = bin.join("node_modules/typescript/lib");
    [project, global, windows]
        .into_iter()
        .find(|dir| dir.is_dir())
        .map(|dir| dir.display().to_string())
}

/// Sans « mode hybride », le serveur Vue analyse aussi le script, sans greffon TypeScript à côté.
pub fn vue_options(root: &Path, program: &Path) -> Option<serde_json::Value> {
    let tsdk = vue_typescript(root, program)?;
    Some(serde_json::json!({"typescript": {"tsdk": tsdk}, "vue": {"hybridMode": false}}))
}

/// Le dossier du projet d'un fichier : le plus haut, sans sortir de `opened`, qui contient `marker`. Dans un monorepo,
/// `Cargo.toml` ou `angular.json` sont dans un sous-dossier ; dans un espace de travail Cargo, la racine l'emporte.
pub fn project_dir(opened: &Path, file: &Path, marker: &str) -> Option<PathBuf> {
    file.ancestors()
        .skip(1)
        .take_while(|dir| dir.starts_with(opened))
        .filter(|dir| dir.join(marker).is_file())
        .last()
        .map(Path::to_path_buf)
}

/// Le serveur d'un fichier, et l'identifiant de son langage.
pub fn server_for(path: &Path) -> Option<(&'static Spec, &'static str)> {
    let extension = path.extension()?.to_str()?.to_ascii_lowercase();
    let find = |spec: &'static Spec| {
        let (_, language) = spec.languages.iter().find(|(e, _)| *e == extension)?;
        Some((spec, *language))
    };
    SERVERS.iter().find_map(find).or_else(|| {
        let extra = EXTRA.lock().unwrap_or_else(|e| e.into_inner());
        extra.iter().find_map(|(spec, _)| find(spec))
    })
}

/// Vrai si le programme répond, dans `dir` : le relais de rustup existe même quand le composant manque, et un projet
/// qui fixe sa chaîne (`rust-toolchain.toml`) n'a pas forcément `rust-analyzer` dans celle-ci.
fn works(program: &Path, dir: Option<&Path>) -> bool {
    let mut command = crate::platform::command(program);
    if let Some(dir) = dir {
        command.current_dir(dir);
    }
    command
        .arg("--version")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

/// Le `rust-analyzer` de la chaîne par défaut de rustup, hors de tout dossier qui fixe une autre chaîne.
fn default_rust_analyzer() -> Option<PathBuf> {
    let output = crate::platform::command("rustup")
        .args(["which", "rust-analyzer"])
        .current_dir(std::env::temp_dir())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    let path = PathBuf::from(String::from_utf8(output.stdout).ok()?.trim());
    (output.status.success() && path.is_file() && works(&path, None)).then_some(path)
}

/// Les dossiers où chercher : le `PATH`, puis les emplacements usuels, qu'une application
/// lancée depuis le Finder n'a pas dans son `PATH`.
/// Un programme du poste, cherché dans le `PATH` puis aux endroits habituels (nvm, Homebrew…).
pub fn find_program(name: &str) -> Option<PathBuf> {
    let names = crate::platform::file_names(name);
    directories()
        .into_iter()
        .flat_map(|d| names.iter().map(move |n| d.join(n)))
        .find(|p| p.is_file())
}

fn directories() -> Vec<PathBuf> {
    let mut directories: Vec<PathBuf> = env::var_os("PATH")
        .map(|path| env::split_paths(&path).collect())
        .unwrap_or_default();
    if let Some(home) = crate::platform::home() {
        directories.push(home.join(".cargo/bin"));
        directories.push(home.join("go/bin"));
        directories.push(home.join(".local/bin"));
        directories.push(home.join(".dotnet/tools"));
        directories.push(home.join(".dotnet"));
        directories.push(home.join(".bun/bin"));
        directories.extend(sorted(&home.join(".nvm/versions/node"), "v", "bin"));
        directories.extend(sorted(
            &home.join(".vscode/extensions"),
            "rust-lang.rust-analyzer-",
            "server",
        ));
    }
    if cfg!(windows) {
        // Là où les installeurs écrivent sans que le `PATH` d'un programme déjà ouvert le sache.
        for (variable, below) in [
            ("APPDATA", "npm"),
            ("ProgramFiles", "nodejs"),
            ("ProgramFiles", "Go/bin"),
            ("ProgramFiles", "Git/cmd"),
            ("ProgramFiles", "GitHub CLI"),
            ("ProgramFiles", "LLVM/bin"),
            ("ProgramFiles", "dotnet"),
        ] {
            if let Some(base) = env::var_os(variable) {
                directories.push(PathBuf::from(base).join(below));
            }
        }
    } else {
        directories.extend(
            [
                "/opt/homebrew/bin",
                "/usr/local/bin",
                "/usr/local/go/bin",
                "/usr/bin",
                "/snap/bin",
            ]
            .map(PathBuf::from),
        );
    }
    directories
}

/// Les sous-dossiers `child` des entrées commençant par `prefix`, la plus récente d'abord.
fn sorted(parent: &Path, prefix: &str, child: &str) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(parent) else {
        return Vec::new();
    };
    let mut found: Vec<(Vec<u64>, PathBuf)> = entries
        .filter_map(Result::ok)
        .filter(|e| e.file_name().to_string_lossy().starts_with(prefix))
        .map(|e| {
            // Par numéros et non par texte : 0.3.10 vient après 0.3.9.
            let version = e
                .file_name()
                .to_string_lossy()
                .split(|c: char| !c.is_ascii_digit())
                .filter_map(|n| n.parse().ok())
                .collect();
            (version, e.path().join(child))
        })
        .collect();
    found.sort();
    found.into_iter().rev().map(|(_, path)| path).collect()
}

/// Où le serveur Angular cherche TypeScript et `@angular/language-service` : le projet d'abord,
/// puis les modules installés globalement.
/// Le dossier d'où le serveur TypeScript charge `@angular/language-service` comme greffon : il sert alors les
/// modèles écrits en ligne dans les `.ts`. Seulement dans un projet Angular.
pub fn angular_plugin(root: &Path) -> Option<String> {
    if !root.join("angular.json").is_file() {
        return None;
    }
    angular_probes(root)
        .into_iter()
        .map(std::path::PathBuf::from)
        .find(|modules| modules.join("@angular/language-service").is_dir())
        .and_then(|modules| modules.parent().map(|p| p.display().to_string()))
}

pub fn angular_probes(root: &Path) -> Vec<String> {
    let mut places = vec![root.join("node_modules")];
    // Windows : les paquets globaux de npm sont à côté de `ngserver.cmd`, sans lien à suivre.
    if let Some(modules) = SERVERS
        .iter()
        .find(|s| s.name == "angular")
        .and_then(Spec::find)
        .and_then(|program| Some(program.parent()?.join("node_modules")))
        .filter(|modules| modules.join("@angular/language-server").is_dir())
    {
        places.push(modules.join("@angular/language-server/node_modules"));
        places.insert(1, modules);
    }
    if let Some(program) = SERVERS
        .iter()
        .find(|s| s.name == "angular")
        .and_then(Spec::find)
        && let Some(modules) = program.canonicalize().ok().and_then(|p| {
            // …/lib/node_modules/@angular/language-server/bin/ngserver → …/lib/node_modules
            p.ancestors()
                .find(|a| a.file_name().is_some_and(|n| n == "node_modules"))
                .map(Path::to_path_buf)
        })
    {
        places.push(modules);
    }
    // Le serveur embarque lui-même `@angular/language-service` et TypeScript : dernier recours.
    if let Some(program) = SERVERS
        .iter()
        .find(|s| s.name == "angular")
        .and_then(Spec::find)
        && let Some(package) = program.canonicalize().ok().and_then(|p| {
            p.ancestors()
                .find(|a| a.file_name().is_some_and(|n| n == "language-server"))
                .map(Path::to_path_buf)
        })
    {
        places.push(package.join("node_modules"));
    }
    places
        .into_iter()
        .map(|p| p.display().to_string())
        .collect()
}

impl Spec {
    /// Le programme à lancer pour le projet `root` : comme [`Spec::find`], mais `rust-analyzer` est essayé dans le
    /// dossier du projet. Si la chaîne que celui-ci fixe n'a pas le composant, on prend celui de la chaîne par défaut,
    /// qui sait analyser un projet plus ancien.
    pub fn find_in(&self, root: &Path) -> Option<PathBuf> {
        self.search(Some(root)).or_else(|| {
            (self.name == "rust-analyzer")
                .then(default_rust_analyzer)
                .flatten()
        })
    }

    /// Le programme à lancer. `RSDEV_RUST_ANALYZER` et ses semblables l'emportent.
    pub fn find(&self) -> Option<PathBuf> {
        self.search(None)
    }

    fn search(&self, root: Option<&Path>) -> Option<PathBuf> {
        let variable = format!("RSDEV_{}", self.name.to_uppercase().replace('-', "_"));
        if let Some(path) = env::var_os(variable) {
            return Some(path.into());
        }
        directories()
            .into_iter()
            .flat_map(|d| {
                crate::platform::file_names(self.program)
                    .into_iter()
                    .map(move |name| d.join(name))
            })
            .find(|p| p.is_file() && (self.name != "rust-analyzer" || works(p, root)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_project_is_found_in_a_subfolder_and_a_workspace_wins_over_its_members() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        for folder in ["tools/crates/a/src", "web/src"] {
            std::fs::create_dir_all(root.join(folder)).unwrap();
        }
        std::fs::write(root.join("tools/Cargo.toml"), "").unwrap();
        std::fs::write(root.join("tools/crates/a/Cargo.toml"), "").unwrap();
        let file = root.join("tools/crates/a/src/lib.rs");
        assert_eq!(
            project_dir(root, &file, "Cargo.toml"),
            Some(root.join("tools"))
        );
        assert_eq!(
            project_dir(root, &root.join("web/src/a.rs"), "Cargo.toml"),
            None
        );
        // Rien n'est cherché au-dessus du dossier ouvert.
        assert_eq!(
            project_dir(&root.join("tools/crates/a"), &file, "Cargo.toml"),
            Some(root.join("tools/crates/a"))
        );
    }

    /// Un faux `rust-analyzer` qui, comme le relais de rustup, échoue dans un dossier dont la chaîne n'a pas le composant.
    #[cfg(unix)]
    #[test]
    fn rust_analyzer_is_tried_in_the_project_folder() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let program = dir.path().join("rust-analyzer");
        std::fs::write(&program, "#!/bin/sh\n[ ! -f sans-composant ]\n").unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        let pinned = dir.path().join("projet");
        std::fs::create_dir(&pinned).unwrap();
        std::fs::write(pinned.join("sans-composant"), "").unwrap();
        assert!(works(&program, Some(dir.path())));
        assert!(!works(&program, Some(&pinned)));
    }

    #[test]
    fn vue_uses_the_typescript_of_the_project_before_the_global_one() {
        let dir = tempfile::tempdir().unwrap();
        let program = dir.path().join("prefix/bin/vue-language-server");
        let root = dir.path().join("app");
        assert_eq!(vue_typescript(&root, &program), None);
        let global = dir.path().join("prefix/lib/node_modules/typescript/lib");
        std::fs::create_dir_all(&global).unwrap();
        let found = || vue_typescript(&root, &program).map(PathBuf::from);
        assert_eq!(found(), Some(global));
        let local = root.join("node_modules/typescript/lib");
        std::fs::create_dir_all(&local).unwrap();
        assert_eq!(found(), Some(local));
    }

    #[test]
    fn the_angular_plugin_is_only_for_angular_projects_that_have_it() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(angular_plugin(dir.path()), None, "pas de angular.json");
        std::fs::write(dir.path().join("angular.json"), "{}").unwrap();
        std::fs::create_dir_all(dir.path().join("node_modules/@angular/language-service")).unwrap();
        assert_eq!(
            angular_plugin(dir.path()),
            Some(dir.path().display().to_string())
        );
    }

    #[test]
    fn each_extension_has_its_server_and_language() {
        let of = |name: &str| server_for(Path::new(name)).map(|(s, l)| (s.name, l));
        assert_eq!(of("a/b.RS"), Some(("rust-analyzer", "rust")));
        assert_eq!(of("x.tsx"), Some(("typescript", "typescriptreact")));
        assert_eq!(of("Main.java"), Some(("jdtls", "java")));
        assert_eq!(of("app.component.html"), Some(("angular", "html")));
        assert_eq!(of("notes.md"), None);
        assert_eq!(of("Makefile"), None);
    }
}

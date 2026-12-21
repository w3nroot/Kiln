//! Les commandes du projet (Cargo, scripts npm) et leur exécution.

#[cfg(unix)]
use std::os::unix::process::CommandExt;
use std::{
    fs,
    io::{self, BufRead, BufReader, Read},
    path::{Path, PathBuf},
    process::Stdio,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
};

use futures::channel::mpsc::{UnboundedReceiver, UnboundedSender, unbounded};

/// Une commande proposée pour un projet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Task {
    pub label: String,
    pub program: String,
    pub args: Vec<String>,
    /// Où la lancer ; `None` : à la racine du dossier ouvert.
    pub dir: Option<PathBuf>,
}

impl Task {
    fn new(program: &str, args: &[&str]) -> Self {
        Self {
            label: format!("{program} {}", args.join(" ")),
            program: program.into(),
            args: args.iter().map(|a| (*a).into()).collect(),
            dir: None,
        }
    }
}

/// Les commandes que le contenu de `root` permet de lancer.
pub fn detect(root: &Path) -> Vec<Task> {
    let mut tasks = Vec::new();
    if root.join("Cargo.toml").is_file() {
        for command in ["run", "test", "check", "clippy"] {
            tasks.push(Task::new("cargo", &[command]));
        }
        tasks.push(Task::new("cargo", &["build", "--release"]));
    }
    if let Ok(text) = fs::read_to_string(root.join("package.json"))
        && let Ok(json) = serde_json::from_str::<serde_json::Value>(&text)
        && let Some(scripts) = json.get("scripts").and_then(|s| s.as_object())
    {
        tasks.extend(scripts.keys().map(|name| Task::new("npm", &["run", name])));
    }
    if root.join("go.mod").is_file() {
        tasks.push(Task::new("go", &["run", "."]));
        tasks.push(Task::new("go", &["test", "./..."]));
    }
    if root.join("pom.xml").is_file() {
        for phase in ["compile", "test", "package"] {
            tasks.push(Task::new("mvn", &[phase]));
        }
    }
    if root.join("gradlew").is_file() {
        for name in ["build", "test"] {
            tasks.push(Task::new("./gradlew", &[name]));
        }
    }
    // Sans « wrapper », le Gradle du poste.
    else if root.join("build.gradle").is_file() || root.join("build.gradle.kts").is_file() {
        for name in ["build", "test"] {
            tasks.push(Task::new("gradle", &[name]));
        }
    }
    if let Ok(text) = fs::read_to_string(root.join("Makefile")) {
        tasks.extend(make_targets(&text).iter().map(|t| Task::new("make", &[t])));
    }
    tasks
}

/// Les dépendances (et celles de développement) déclarées par le `package.json` de `root`.
pub(crate) fn node_dependencies(root: &Path) -> Vec<String> {
    fs::read_to_string(root.join("package.json"))
        .ok()
        .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
        .map(|json| {
            ["dependencies", "devDependencies"]
                .iter()
                .filter_map(|key| json.get(*key)?.as_object())
                .flat_map(|map| map.keys().cloned().collect::<Vec<_>>())
                .collect::<Vec<_>>()
        })
        .unwrap_or_default()
}

/// Ce que Node sait faire du fichier JavaScript ou TypeScript ouvert : l'exécuter, et s'il s'agit d'un test, le lancer
/// avec l'outil du projet (Vitest, Jest ou Mocha d'après `package.json`, sinon `node --test`).
pub fn javascript_file(root: &Path, path: &Path) -> Vec<Task> {
    let Ok(relative) = path.strip_prefix(root) else {
        return Vec::new();
    };
    let relative = relative.to_string_lossy().into_owned();
    let extension = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or_default();
    if !matches!(extension, "js" | "mjs" | "cjs" | "ts" | "mts" | "cts") {
        return Vec::new();
    }
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or_default();
    let is_test = name.contains(".test.")
        || name.contains(".spec.")
        || relative.split('/').any(|part| part == "__tests__");
    let mut tasks = vec![Task::new("node", &[&relative])];
    if is_test {
        let dependencies = node_dependencies(root);
        let has = |name: &str| dependencies.iter().any(|d| d == name);
        tasks.push(if has("vitest") {
            Task::new("npx", &["vitest", "run", &relative])
        } else if has("jest") {
            Task::new("npx", &["jest", &relative])
        } else if has("mocha") {
            Task::new("npx", &["mocha", &relative])
        } else {
            Task::new("node", &["--test", &relative])
        });
    }
    tasks
}

/// Le dossier d'un projet dans `root`, pour les tests, le débogage et la couverture : celui qui contient `file` et
/// répond à `is_project` (le plus haut avec `outermost`, pour un espace de travail, sinon le plus proche) ; à défaut la
/// racine, puis l'unique sous-dossier qui convient.
pub fn project_of(
    root: &Path,
    file: Option<&Path>,
    outermost: bool,
    is_project: impl Fn(&Path) -> bool,
) -> Option<PathBuf> {
    if let Some(file) = file {
        let mut folders = file
            .ancestors()
            .skip(1)
            .take_while(|d| d.starts_with(root))
            .filter(|d| is_project(d));
        let found = if outermost {
            folders.last()
        } else {
            folders.next()
        };
        if let Some(found) = found {
            return Some(found.to_path_buf());
        }
    }
    if is_project(root) {
        return Some(root.to_path_buf());
    }
    let mut children = fs::read_dir(root)
        .ok()?
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.is_dir() && is_project(path));
    let only = children.next()?;
    children.next().is_none().then_some(only)
}

/// Le projet Cargo que vise `file`, espace de travail compris.
pub fn cargo_project(root: &Path, file: Option<&Path>) -> Option<PathBuf> {
    project_of(root, file, true, |d| d.join("Cargo.toml").is_file())
}

/// Le dossier où les outils d'un fichier non Rust trouvent leur configuration : le plus proche qui a le manifeste de son
/// langage, sinon `root`.
pub fn language_project(root: &Path, file: &Path) -> PathBuf {
    let markers: &[&str] = match file.extension().and_then(|e| e.to_str()) {
        Some("go") => &["go.mod"],
        Some("py") => &[
            "pyproject.toml",
            "requirements.txt",
            "setup.py",
            "pytest.ini",
            "conftest.py",
        ],
        Some("java" | "kt") => &["pom.xml", "gradlew", "build.gradle", "build.gradle.kts"],
        Some("js" | "mjs" | "cjs" | "jsx" | "ts" | "mts" | "cts" | "tsx" | "vue" | "svelte") => {
            &["package.json"]
        }
        _ => return root.to_path_buf(),
    };
    project_of(root, Some(file), false, |d| {
        markers.iter().any(|m| d.join(m).is_file())
    })
    .unwrap_or_else(|| root.to_path_buf())
}

/// Les commandes propres au fichier ouvert : l'exécuter, puis, dans un monorepo, celles du projet le plus proche
/// (un sous-dossier avec son `Cargo.toml`, son `go.mod`…), lancées dans ce sous-dossier. Celles de la racine sont
/// déjà proposées à part.
pub fn for_file(root: &Path, path: &Path) -> Vec<Task> {
    let mut tasks = javascript_file(root, path);
    let Ok(relative) = path.strip_prefix(root) else {
        return tasks;
    };
    let folders = || path.ancestors().skip(1).take_while(|d| d.starts_with(root));
    if path.extension().is_some_and(|e| e == "py") {
        // L'environnement virtuel le plus proche, sinon le Python du poste.
        let python = folders()
            .map(|d| d.join(".venv/bin/python"))
            .find(|p| p.is_file())
            .map_or_else(
                || crate::platform::PYTHON.into(),
                |p| p.display().to_string(),
            );
        let file = relative.to_string_lossy();
        let mut task = Task::new(&python, &[&file]);
        task.label = format!("python {file}");
        tasks.push(task);
    }
    let nearest = folders()
        .take_while(|d| *d != root)
        .map(|d| (d, detect(d)))
        .find(|(_, found)| !found.is_empty());
    if let Some((folder, found)) = nearest {
        let name = folder.strip_prefix(root).unwrap_or(folder).display();
        tasks.extend(found.into_iter().map(|mut task| {
            task.label = format!("{} — {name}", task.label);
            task.dir = Some(folder.to_path_buf());
            task
        }));
    }
    tasks
}

/// Les cibles écrites en toutes lettres d'un Makefile.
fn make_targets(text: &str) -> Vec<&str> {
    let mut targets = Vec::new();
    for line in text.lines() {
        let Some((name, rest)) = line.split_once(':') else {
            continue;
        };
        // `nom := valeur` est une variable ; une cible commence par une lettre ou un chiffre.
        let plain = name.starts_with(|c: char| c.is_ascii_alphanumeric())
            && name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c));
        if plain && !rest.starts_with(['=', ':']) && !targets.contains(&name) {
            targets.push(name);
        }
    }
    targets
}

#[derive(Debug, PartialEq, Eq)]
pub enum Output {
    Line(String),
    /// Code de sortie ; `None` si la commande a été interrompue par un signal.
    Exit(Option<i32>),
}

/// Une commande en cours. La libérer l'arrête, avec tous ses processus fils.
pub struct Running {
    group: i32,
    finished: Arc<AtomicBool>,
}

impl Running {
    pub fn stop(&self) {
        if !self.finished.load(Ordering::SeqCst) {
            #[cfg(unix)]
            // SAFETY: `killpg` ne fait qu'envoyer un signal au groupe créé pour cette commande.
            unsafe {
                libc::killpg(self.group, libc::SIGTERM)
            };
            // Windows n'a pas de groupe de processus : `taskkill /T` arrête aussi les fils.
            #[cfg(windows)]
            let _ = crate::platform::command("taskkill")
                .args(["/T", "/F", "/PID", &self.group.to_string()])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
        }
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        self.stop();
    }
}

fn pump(
    stream: impl Read + Send + 'static,
    sender: UnboundedSender<Output>,
) -> thread::JoinHandle<()> {
    thread::spawn(move || {
        let mut reader = BufReader::new(stream);
        let mut line = Vec::new();
        while reader.read_until(b'\n', &mut line).is_ok_and(|n| n > 0) {
            let text = strip_ansi(String::from_utf8_lossy(&line).trim_end_matches(['\n', '\r']));
            if sender.unbounded_send(Output::Line(text)).is_err() {
                break;
            }
            line.clear();
        }
    })
}

/// Retire les séquences de couleur des terminaux.
pub(crate) fn strip_ansi(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c != '\u{1b}' {
            out.push(c);
        } else if chars.next() == Some('[') {
            chars.find(|c| c.is_ascii_alphabetic());
        }
    }
    out
}

/// Le premier emplacement `fichier:ligne:colonne` d'une ligne de sortie (lignes et colonnes à partir de 1).
pub fn location(line: &str) -> Option<(&str, u32, u32)> {
    line.split_whitespace().find_map(|word| {
        let word = word
            .trim_start_matches('(')
            .trim_end_matches([':', ')', ',']);
        let mut parts = word.rsplitn(3, ':');
        let column = parts.next()?.parse().ok()?;
        let row = parts.next()?.parse().ok()?;
        let path = parts.next()?;
        path.contains('.').then_some((path, row, column))
    })
}

pub fn run(task: &Task, dir: &Path) -> io::Result<(Running, UnboundedReceiver<Output>)> {
    let mut command = crate::platform::command(crate::platform::program(&task.program));
    command
        .args(&task.args)
        .current_dir(dir)
        .env("NO_COLOR", "1")
        // Sans terminal, Git ne doit pas rester à attendre un mot de passe.
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(unix)]
    command.process_group(0);
    let mut child = command.spawn()?;
    let (sender, receiver) = unbounded();
    let pumps = [
        child.stdout.take().map(|s| pump(s, sender.clone())),
        child.stderr.take().map(|s| pump(s, sender.clone())),
    ];
    let finished = Arc::new(AtomicBool::new(false));
    let running = Running {
        group: child.id() as i32,
        finished: finished.clone(),
    };
    thread::spawn(move || {
        for pump in pumps.into_iter().flatten() {
            pump.join().ok();
        }
        let code = child.wait().ok().and_then(|s| s.code());
        finished.store(true, Ordering::SeqCst);
        sender.unbounded_send(Output::Exit(code)).ok();
    });
    Ok((running, receiver))
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures::{StreamExt, executor::block_on};

    #[test]
    fn a_javascript_file_runs_and_its_tests_use_the_project_runner() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let labels = |file: &str| {
            javascript_file(root, &root.join(file))
                .into_iter()
                .map(|t| t.label)
                .collect::<Vec<_>>()
        };
        assert_eq!(labels("src/app.js"), ["node src/app.js"]);
        assert!(labels("notes.md").is_empty());
        assert_eq!(
            labels("src/app.test.js"),
            ["node src/app.test.js", "node --test src/app.test.js"]
        );
        fs::write(
            root.join("package.json"),
            r#"{"devDependencies": {"vitest": "^3"}}"#,
        )
        .unwrap();
        assert_eq!(
            labels("a/__tests__/x.ts")[1],
            "npx vitest run a/__tests__/x.ts"
        );
        fs::write(
            root.join("package.json"),
            r#"{"dependencies": {"jest": "1"}}"#,
        )
        .unwrap();
        assert_eq!(labels("x.spec.mjs")[1], "npx jest x.spec.mjs");
        fs::write(
            root.join("package.json"),
            r#"{"devDependencies": {"mocha": "1"}}"#,
        )
        .unwrap();
        assert_eq!(labels("x.test.cjs")[1], "npx mocha x.test.cjs");
        assert!(javascript_file(root, Path::new("/ailleurs/x.js")).is_empty());
    }

    #[test]
    fn a_file_in_a_monorepo_gets_the_commands_of_its_own_project() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        for folder in ["rs/src", "go", "py", "kt/src"] {
            fs::create_dir_all(root.join(folder)).unwrap();
        }
        fs::write(root.join("rs/Cargo.toml"), "").unwrap();
        fs::write(root.join("go/go.mod"), "").unwrap();
        fs::write(root.join("kt/build.gradle.kts"), "").unwrap();
        let first = |file: &str| for_file(root, &root.join(file)).into_iter().next();
        let cargo = first("rs/src/main.rs").unwrap();
        assert_eq!(cargo.label, "cargo run — rs");
        assert_eq!(cargo.dir, Some(root.join("rs")));
        assert_eq!(first("go/main.go").unwrap().label, "go run . — go");
        assert_eq!(first("kt/src/Main.kt").unwrap().label, "gradle build — kt");
        let python = first("py/main.py").unwrap();
        assert_eq!(
            (python.label.as_str(), python.dir),
            ("python py/main.py", None)
        );
        assert!(first("README.md").is_none());
    }

    #[test]
    fn tests_debugger_and_coverage_find_the_project_of_the_open_file() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        for folder in ["rs/crates/a/src", "web/src", "packages/ui/src", "py/tests"] {
            fs::create_dir_all(root.join(folder)).unwrap();
        }
        for manifest in [
            "rs/Cargo.toml",
            "rs/crates/a/Cargo.toml",
            "packages/ui/package.json",
            "package.json",
        ] {
            fs::write(root.join(manifest), "{}").unwrap();
        }
        let file = root.join("rs/crates/a/src/lib.rs");
        assert_eq!(cargo_project(root, Some(&file)), Some(root.join("rs")));
        // Aucun fichier Rust ouvert : le seul sous-dossier qui est un projet Cargo.
        assert_eq!(cargo_project(root, None), Some(root.join("rs")));
        assert_eq!(
            cargo_project(root, Some(&root.join("web/src/a.ts"))),
            Some(root.join("rs"))
        );
        fs::write(root.join("web/Cargo.toml"), "").unwrap();
        assert_eq!(
            cargo_project(root, None),
            None,
            "deux projets : on ne devine pas"
        );
        let ui = root.join("packages/ui/src/a.test.ts");
        assert_eq!(language_project(root, &ui), root.join("packages/ui"));
        assert_eq!(
            language_project(root, &root.join("py/tests/test_a.py")),
            root
        );
    }

    #[test]
    fn detects_cargo_and_npm_scripts() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("Cargo.toml"), "").unwrap();
        fs::write(
            dir.path().join("package.json"),
            r#"{"scripts":{"build":"ng build"}}"#,
        )
        .unwrap();
        let labels: Vec<_> = detect(dir.path()).into_iter().map(|t| t.label).collect();
        assert_eq!(
            labels,
            [
                "cargo run",
                "cargo test",
                "cargo check",
                "cargo clippy",
                "cargo build --release",
                "npm run build"
            ]
        );
    }

    #[test]
    fn reads_makefile_targets_but_not_variables() {
        let text = "CC := gcc\n.PHONY: all\nall: build\n\techo a:b\nbuild:\n%.o: %.c\nURL ::= x\n";
        assert_eq!(make_targets(text), ["all", "build"]);
    }

    #[test]
    fn finds_compiler_locations() {
        assert_eq!(
            location("  --> src/main.rs:12:5"),
            Some(("src/main.rs", 12, 5))
        );
        assert_eq!(
            location("thread panicked at src/a.rs:3:9:"),
            Some(("src/a.rs", 3, 9))
        );
        assert_eq!(location("Finished in 0:01:02"), None);
    }

    #[cfg(windows)]
    #[test]
    fn a_windows_task_streams_its_output_and_can_be_stopped() {
        let task = Task::new("cmd", &["/c", "echo rouge& exit 3"]);
        let (_running, output) = run(&task, Path::new("C:\\")).unwrap();
        let output: Vec<_> = block_on(output.collect());
        assert_eq!(
            output,
            [Output::Line("rouge".into()), Output::Exit(Some(3))]
        );
        let task = Task::new("cmd", &["/c", "ping -n 30 127.0.0.1 >nul"]);
        let (running, output) = run(&task, Path::new("C:\\")).unwrap();
        let start = std::time::Instant::now();
        running.stop();
        let _: Vec<_> = block_on(output.collect());
        assert!(start.elapsed() < std::time::Duration::from_secs(15));
    }

    #[cfg(unix)]
    #[test]
    fn streams_output_then_the_exit_code() {
        let task = Task::new("sh", &["-c", "printf '\\033[31mrouge\\033[0m\\n'; exit 3"]);
        let (_running, output) = run(&task, Path::new("/")).unwrap();
        let output: Vec<_> = block_on(output.collect());
        assert_eq!(
            output,
            [Output::Line("rouge".into()), Output::Exit(Some(3))]
        );
    }

    #[cfg(unix)]
    #[test]
    fn stopping_ends_the_whole_process_group() {
        let task = Task::new("sh", &["-c", "sleep 30 & wait"]);
        let (running, output) = run(&task, Path::new("/")).unwrap();
        running.stop();
        let output: Vec<_> = block_on(output.collect());
        assert_eq!(output, [Output::Exit(None)]);
    }
}

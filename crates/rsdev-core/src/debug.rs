//! Un client du Debug Adapter Protocol : `lldb-dap` pour Rust, un petit adaptateur pour Node.

use std::{
    collections::HashMap,
    env,
    io::{self, BufReader, Read, Write},
    path::{Path, PathBuf},
    process::{Child, Stdio},
    sync::{Arc, Mutex, mpsc},
    thread,
};

use futures::channel::{
    mpsc::{UnboundedReceiver, UnboundedSender, unbounded},
    oneshot,
};
use serde_json::{Value, json};

use crate::lsp::{read_message, write_message};

#[derive(Debug, PartialEq)]
pub enum Event {
    /// L'adaptateur attend les points d'arrêt.
    Initialized,
    Stopped {
        thread: i64,
        reason: String,
    },
    Continued,
    Output(String),
    /// Le programme s'est terminé.
    Exited(i64),
    /// La session est finie.
    Closed,
}

type Pending = Arc<Mutex<HashMap<i64, oneshot::Sender<Result<Value, String>>>>>;

pub struct Session {
    outgoing: mpsc::Sender<Value>,
    pending: Pending,
    next: Mutex<i64>,
    child: Mutex<Option<Child>>,
}

fn event(message: &Value) -> Option<Event> {
    let body = &message["body"];
    Some(match message["event"].as_str()? {
        "initialized" => Event::Initialized,
        "stopped" => Event::Stopped {
            thread: body["threadId"].as_i64()?,
            reason: body["reason"].as_str().unwrap_or_default().to_owned(),
        },
        "continued" => Event::Continued,
        "output" if body["category"] != "telemetry" => {
            Event::Output(body["output"].as_str()?.to_owned())
        }
        "exited" => Event::Exited(body["exitCode"].as_i64().unwrap_or_default()),
        "terminated" => Event::Closed,
        _ => return None,
    })
}

impl Session {
    pub fn spawn(adapter: &Path, root: &Path) -> io::Result<(Arc<Self>, UnboundedReceiver<Event>)> {
        Self::spawn_with(adapter, &[], root)
    }

    /// Lance un adaptateur qui demande des arguments (Node : le script de l'adaptateur).
    pub fn spawn_with(
        adapter: &Path,
        args: &[&Path],
        root: &Path,
    ) -> io::Result<(Arc<Self>, UnboundedReceiver<Event>)> {
        let mut child = crate::platform::command(adapter)
            .args(args)
            .current_dir(root)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let (Some(input), Some(output)) = (child.stdin.take(), child.stdout.take()) else {
            return Err(io::Error::other(
                "entrée ou sortie de lldb-dap indisponible",
            ));
        };
        let (session, events) = Self::connect(output, input);
        if let Ok(mut slot) = session.child.lock() {
            *slot = Some(child);
        }
        Ok((session, events))
    }

    /// Delve (`dlv dap`) ne parle que par TCP : on le lance sur un port libre, puis on s'y connecte.
    pub fn spawn_dlv(dlv: &Path, root: &Path) -> io::Result<(Arc<Self>, UnboundedReceiver<Event>)> {
        let mut child = crate::platform::command(dlv)
            .args(["dap", "--listen=127.0.0.1:0"])
            .current_dir(root)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let Some(stdout) = child.stdout.take() else {
            return Err(io::Error::other("sortie de dlv indisponible"));
        };
        let mut lines = std::io::BufRead::lines(BufReader::new(stdout));
        let address = loop {
            match lines.next() {
                Some(Ok(line)) => {
                    if let Some((_, address)) = line.split_once("listening at: ") {
                        break address.trim().to_owned();
                    }
                }
                _ => {
                    child.kill().ok();
                    return Err(io::Error::other("dlv n'a pas annoncé son adresse"));
                }
            }
        };
        let stream = std::net::TcpStream::connect(&address)?;
        let (session, events, extra) = Self::connect_with_sender(stream.try_clone()?, stream);
        // Le programme écrit sur la sortie de dlv : c'est celle du programme déboguée.
        thread::spawn(move || {
            for line in lines.map_while(Result::ok) {
                extra.unbounded_send(Event::Output(line + "\n")).ok();
            }
        });
        if let Ok(mut slot) = session.child.lock() {
            *slot = Some(child);
        }
        Ok((session, events))
    }

    pub fn connect(
        output: impl Read + Send + 'static,
        input: impl Write + Send + 'static,
    ) -> (Arc<Self>, UnboundedReceiver<Event>) {
        let (session, events, _) = Self::connect_with_sender(output, input);
        (session, events)
    }

    /// Comme [`connect`](Self::connect), et rend aussi l'émetteur des événements : de quoi en ajouter.
    fn connect_with_sender(
        output: impl Read + Send + 'static,
        mut input: impl Write + Send + 'static,
    ) -> (Arc<Self>, UnboundedReceiver<Event>, UnboundedSender<Event>) {
        let (outgoing, queue) = mpsc::channel::<Value>();
        thread::spawn(move || {
            for message in queue {
                if write_message(&mut input, &message).is_err() {
                    break;
                }
            }
        });
        let pending: Pending = Arc::default();
        let (events, receiver) = unbounded();
        let extra = events.clone();
        let waiting = pending.clone();
        thread::spawn(move || {
            let mut reader = BufReader::new(output);
            while let Ok(Some(message)) = read_message(&mut reader) {
                match message["type"].as_str() {
                    Some("event") => {
                        if let Some(event) = event(&message) {
                            events.unbounded_send(event).ok();
                        }
                    }
                    Some("response") => {
                        let sender = message["request_seq"]
                            .as_i64()
                            .and_then(|seq| waiting.lock().ok()?.remove(&seq));
                        if let Some(sender) = sender {
                            let result = if message["success"] == true {
                                Ok(message["body"].clone())
                            } else {
                                Err(message["body"]["error"]["format"]
                                    .as_str()
                                    .or(message["message"].as_str())
                                    .unwrap_or("erreur")
                                    .to_owned())
                            };
                            sender.send(result).ok();
                        }
                    }
                    _ => {}
                }
            }
            if let Ok(mut waiting) = waiting.lock() {
                waiting.clear();
            }
            events.unbounded_send(Event::Closed).ok();
        });
        let session = Self {
            outgoing,
            pending,
            next: Mutex::new(0),
            child: Mutex::new(None),
        };
        (Arc::new(session), receiver, extra)
    }

    pub fn request(
        &self,
        command: &str,
        arguments: Value,
    ) -> oneshot::Receiver<Result<Value, String>> {
        let (sender, receiver) = oneshot::channel();
        let Ok(mut next) = self.next.lock() else {
            return receiver;
        };
        *next += 1;
        if let Ok(mut pending) = self.pending.lock() {
            pending.insert(*next, sender);
        }
        self.outgoing
            .send(json!({"seq": *next, "type": "request", "command": command, "arguments": arguments}))
            .ok();
        receiver
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        if let Ok(mut child) = self.child.lock()
            && let Some(mut child) = child.take()
        {
            child.kill().ok();
            child.wait().ok();
        }
    }
}

/// `RSDEV_LLDB_DAP`, sinon celui des outils Xcode.
pub fn find_adapter() -> Option<PathBuf> {
    if let Some(path) = env::var_os("RSDEV_LLDB_DAP") {
        return Some(path.into());
    }
    if !cfg!(target_os = "macos") {
        // Les distributions le nomment souvent avec la version de LLVM.
        return ["lldb-dap", "lldb-dap-20", "lldb-dap-19", "lldb-dap-18"]
            .iter()
            .find_map(|name| crate::lsp::find_program(name));
    }
    let output = crate::platform::command("xcrun")
        .args(["-f", "lldb-dap"])
        .output()
        .ok()?;
    let path = PathBuf::from(String::from_utf8(output.stdout).ok()?.trim());
    path.is_file().then_some(path)
}

/// Les commandes qui apprennent à lldb à afficher les types de Rust, comme le fait `rust-lldb`.
pub fn rust_commands(root: &Path) -> Vec<String> {
    let sysroot = crate::platform::command("rustc")
        .current_dir(root)
        .args(["--print", "sysroot"])
        .output()
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok());
    let Some(sysroot) = sysroot else {
        return Vec::new();
    };
    let etc = Path::new(sysroot.trim()).join("lib/rustlib/etc");
    let lookup = etc.join("lldb_lookup.py");
    if !lookup.is_file() {
        return Vec::new();
    }
    let mut commands = vec![format!("command script import \"{}\"", lookup.display())];
    // Les Rust plus anciens rangent l'enregistrement des formats dans un fichier à part.
    let registrations = etc.join("lldb_commands");
    if registrations.is_file() {
        commands.push(format!(
            "command source -s 0 \"{}\"",
            registrations.display()
        ));
    }
    commands
}

/// Les binaires que `cargo build` annonce, dans la sortie `--message-format=json`.
fn executables(output: &str) -> Vec<PathBuf> {
    output
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .filter(|m| m["reason"] == "compiler-artifact")
        .filter(|m| {
            m["target"]["kind"]
                .as_array()
                .is_some_and(|k| k.iter().any(|k| k == "bin"))
        })
        .filter_map(|m| m["executable"].as_str().map(PathBuf::from))
        .collect()
}

const NODE_ADAPTER: &str = include_str!("../assets/node-dap.js");

/// Node et le script de l'adaptateur (écrit dans le dossier temporaire s'il n'y est pas déjà à jour).
pub fn node_adapter() -> Result<(PathBuf, PathBuf), String> {
    let node = crate::lsp::find_program("node").ok_or("node introuvable")?;
    let script = env::temp_dir().join("kiln-node-dap.js");
    if std::fs::read_to_string(&script).ok().as_deref() != Some(NODE_ADAPTER) {
        std::fs::write(&script, NODE_ADAPTER).map_err(|e| e.to_string())?;
    }
    Ok((node, script))
}

/// Ce que le débogueur sait lancer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    Node,
    Python,
    Java,
    Go,
}

impl Target {
    pub fn id(self) -> &'static str {
        match self {
            Target::Node => "node",
            Target::Python => "python",
            Target::Java => "java",
            Target::Go => "go",
        }
    }
}

/// Le dossier d'un programme Go : celui du fichier `.go` ouvert, sinon la racine si elle a un `main.go` ou un `go.mod`.
pub fn go_entry(root: &Path, active: Option<&Path>) -> Option<PathBuf> {
    if let Some(path) =
        active.filter(|p| p.extension().is_some_and(|e| e == "go") && p.starts_with(root))
    {
        return path.parent().map(Path::to_path_buf);
    }
    (root.join("main.go").is_file() || root.join("go.mod").is_file()).then(|| root.to_path_buf())
}

/// Ce qu'on débogue hors Cargo : le fichier ouvert décide (par son extension), sinon ce que le projet sait lancer.
pub fn detect(root: &Path, active: Option<&Path>) -> Option<(Target, PathBuf)> {
    let ext = active
        .filter(|p| p.starts_with(root))
        .and_then(|p| p.extension())
        .map(|e| e.to_string_lossy().into_owned());
    let by_file = match ext.as_deref() {
        Some("py") => python_entry(root, active).map(|p| (Target::Python, p)),
        Some("java") => java_entry(root, active).map(|p| (Target::Java, p)),
        Some("go") => go_entry(root, active).map(|p| (Target::Go, p)),
        Some("js" | "mjs" | "cjs" | "ts" | "mts" | "cts") => {
            node_entry(root, active).map(|p| (Target::Node, p))
        }
        _ => None,
    };
    by_file
        .or_else(|| node_entry(root, None).map(|p| (Target::Node, p)))
        .or_else(|| python_entry(root, None).map(|p| (Target::Python, p)))
        .or_else(|| java_entry(root, None).map(|p| (Target::Java, p)))
        .or_else(|| go_entry(root, None).map(|p| (Target::Go, p)))
}

/// Le dossier où lancer le point d'entrée `entry` : son projet (module Go, paquet npm…), qui peut être un sous-dossier
/// de `root`. `go build` refuse de travailler hors du module.
pub fn working_dir(root: &Path, target: Target, entry: &Path) -> PathBuf {
    if !matches!(target, Target::Go) {
        return crate::task::language_project(root, entry);
    }
    // L'entrée Go est le dossier d'un paquet : on cherche son module à partir d'un fichier qu'il contiendrait.
    let inside = if entry.is_dir() {
        entry.join("main.go")
    } else {
        entry.to_path_buf()
    };
    crate::task::project_of(root, Some(&inside), false, |d| d.join("go.mod").is_file())
        .unwrap_or_else(|| root.to_path_buf())
}

const JAVA_ADAPTER: &str = include_str!("../assets/java-dap.py");

/// Python et le script de l'adaptateur Java (qui compile avec `javac -g` et parle JDWP à la JVM).
pub fn java_adapter() -> Result<(PathBuf, PathBuf), String> {
    for tool in ["javac", "java"] {
        crate::lsp::find_program(tool).ok_or(format!("{tool} introuvable"))?;
    }
    let python = crate::lsp::find_program(crate::platform::PYTHON).ok_or("Python introuvable")?;
    let script = env::temp_dir().join("kiln-java-dap.py");
    if std::fs::read_to_string(&script).ok().as_deref() != Some(JAVA_ADAPTER) {
        std::fs::write(&script, JAVA_ADAPTER).map_err(|e| e.to_string())?;
    }
    Ok((python, script))
}

/// Le programme Java à déboguer : le fichier `.java` ouvert s'il a un `main`, sinon un `Main.java` du projet.
pub fn java_entry(root: &Path, active: Option<&Path>) -> Option<PathBuf> {
    let has_main =
        |p: &Path| std::fs::read_to_string(p).is_ok_and(|t| t.contains("static void main("));
    if let Some(path) =
        active.filter(|p| p.extension().is_some_and(|e| e == "java") && p.starts_with(root))
        && has_main(path)
    {
        return Some(path.to_path_buf());
    }
    [
        "Main.java",
        "src/Main.java",
        "src/main/java/Main.java",
        "App.java",
        "src/main/java/App.java",
    ]
    .iter()
    .map(|name| root.join(name))
    .find(|p| p.is_file() && has_main(p))
}

const PYTHON_ADAPTER: &str = include_str!("../assets/py-dap.py");

/// Python (celui du `.venv` du projet s'il existe) et le script de l'adaptateur.
pub fn python_adapter(root: &Path) -> Result<(PathBuf, PathBuf), String> {
    let venv = root.join(".venv/bin/python3");
    let python = if venv.is_file() {
        venv
    } else {
        crate::lsp::find_program(crate::platform::PYTHON).ok_or("Python introuvable")?
    };
    let script = env::temp_dir().join("kiln-py-dap.py");
    if std::fs::read_to_string(&script).ok().as_deref() != Some(PYTHON_ADAPTER) {
        std::fs::write(&script, PYTHON_ADAPTER).map_err(|e| e.to_string())?;
    }
    Ok((python, script))
}

/// Le programme Python à déboguer : le fichier ouvert, sinon `main.py`, `app.py` ou `__main__.py`.
pub fn python_entry(root: &Path, active: Option<&Path>) -> Option<PathBuf> {
    if let Some(path) =
        active.filter(|p| p.extension().is_some_and(|e| e == "py") && p.starts_with(root))
    {
        return Some(path.to_path_buf());
    }
    ["main.py", "app.py", "__main__.py", "manage.py"]
        .iter()
        .map(|name| root.join(name))
        .find(|p| p.is_file())
}

/// Le programme Node à déboguer : le fichier ouvert s'il est exécutable par Node, sinon le `main` du projet.
pub fn node_entry(root: &Path, active: Option<&Path>) -> Option<PathBuf> {
    let runnable = |p: &Path| {
        p.extension().is_some_and(|e| {
            ["js", "mjs", "cjs", "ts", "mts", "cts"]
                .iter()
                .any(|x| e == *x)
        })
    };
    if let Some(path) = active.filter(|p| runnable(p) && p.starts_with(root)) {
        return Some(path.to_path_buf());
    }
    let package = std::fs::read_to_string(root.join("package.json")).ok()?;
    let main = serde_json::from_str::<Value>(&package)
        .ok()?
        .get("main")
        .and_then(Value::as_str)
        .unwrap_or("index.js")
        .to_owned();
    Some(root.join(main)).filter(|p| p.is_file())
}

/// Compile le projet et rend le binaire à déboguer, ou les erreurs du compilateur.
pub fn build(root: &Path) -> Result<PathBuf, String> {
    let output = crate::platform::command("cargo")
        .current_dir(root)
        .args(["build", "--message-format=json-render-diagnostics"])
        .output()
        .map_err(|e| format!("cargo : {e}"))?;
    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).into_owned());
    }
    let mut found = executables(&String::from_utf8_lossy(&output.stdout));
    // Plusieurs binaires : celui qui porte le nom du dossier, sinon le premier.
    let preferred = found
        .iter()
        .position(|p| p.file_name() == root.file_name())
        .unwrap_or(0);
    if found.is_empty() {
        return Err("ce projet ne produit aucun binaire".into());
    }
    Ok(found.swap_remove(preferred))
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures::{StreamExt as _, executor::block_on};

    #[test]
    fn scripts_are_launched_from_their_own_project() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join("go/cmd/tool")).unwrap();
        std::fs::create_dir_all(root.join("web/src")).unwrap();
        std::fs::write(root.join("go/go.mod"), "module essai").unwrap();
        std::fs::write(root.join("web/package.json"), "{}").unwrap();
        let go = working_dir(root, Target::Go, &root.join("go/cmd/tool"));
        assert_eq!(go, root.join("go"));
        let node = working_dir(root, Target::Node, &root.join("web/src/index.js"));
        assert_eq!(node, root.join("web"));
        let alone = working_dir(root, Target::Python, &root.join("tool.py"));
        assert_eq!(alone, root);
    }

    #[test]
    fn matches_responses_and_reports_events() {
        let mut input = Vec::new();
        for message in [
            json!({"type": "event", "event": "stopped", "body": {"threadId": 7, "reason": "breakpoint"}}),
            json!({"type": "response", "request_seq": 1, "success": false, "message": "non"}),
        ] {
            write_message(&mut input, &message).unwrap();
        }
        let (reader, mut writer) = io::pipe().unwrap();
        let (session, mut events) = Session::connect(reader, io::sink());
        let answer = session.request("launch", json!({}));
        writer.write_all(&input).unwrap();
        drop(writer);
        assert_eq!(block_on(answer).unwrap(), Err("non".to_owned()));
        assert_eq!(
            block_on(events.next()),
            Some(Event::Stopped {
                thread: 7,
                reason: "breakpoint".into()
            })
        );
        assert_eq!(block_on(events.next()), Some(Event::Closed));
    }

    #[test]
    fn only_binaries_are_debuggable() {
        let output = concat!(
            r#"{"reason":"compiler-artifact","target":{"kind":["lib"]},"executable":null}"#,
            "\n",
            r#"{"reason":"compiler-artifact","target":{"kind":["bin"]},"executable":"/t/demo"}"#,
        );
        assert_eq!(executables(output), [PathBuf::from("/t/demo")]);
    }

    #[test]
    fn the_open_file_decides_what_is_debugged() {
        let dir = tempfile::tempdir().unwrap();
        let root = crate::platform::canonical(dir.path()).unwrap();
        std::fs::write(root.join("package.json"), r#"{"main":"app.js"}"#).unwrap();
        std::fs::write(root.join("app.js"), "").unwrap();
        std::fs::write(root.join("outil.py"), "").unwrap();
        std::fs::write(root.join("main.go"), "package main").unwrap();
        let found = |active: Option<&Path>| detect(&root, active);
        assert_eq!(found(None), Some((Target::Node, root.join("app.js"))));
        let py = root.join("outil.py");
        assert_eq!(found(Some(&py)), Some((Target::Python, py.clone())));
        let go = root.join("main.go");
        assert_eq!(found(Some(&go)), Some((Target::Go, root.clone())));
        assert_eq!(detect(dir.path().join("vide").as_path(), None), None);
    }

    /// Un vrai programme Node sous l'adaptateur : arrêt sur une ligne, pile, variables, pas, fin.
    #[test]
    fn node_programs_stop_on_breakpoints_and_step() {
        let Ok((node, script)) = node_adapter() else {
            return;
        };
        let dir = tempfile::tempdir().unwrap();
        let root = crate::platform::canonical(dir.path()).unwrap();
        let program = root.join("essai.js");
        std::fs::write(
            &program,
            "function double(n) {\n  const r = n * 2;\n  return r;\n}\nconst user = { nom: 'Ada', age: 36 };\nconsole.log('début');\nconst total = double(21);\nconsole.log('total', total);\n",
        )
        .unwrap();
        let (session, mut events) = Session::spawn_with(&node, &[&script], &root).unwrap();
        let ask = |command: &str, arguments: Value| {
            block_on(async_timeout(session.request(command, arguments)))
                .unwrap_or_else(|| panic!("{command} sans réponse"))
                .unwrap_or_else(|_| panic!("{command} annulé"))
                .unwrap_or_else(|e| panic!("{command} : {e}"))
        };
        ask("initialize", json!({"adapterID": "node"}));
        let launch = session.request("launch", json!({"program": program, "cwd": root}));
        // L'adaptateur annonce `initialized` une fois attaché à l'inspecteur.
        let mut output = String::new();
        loop {
            match block_on(async_timeout(events.next())).flatten() {
                Some(Event::Initialized) => break,
                Some(Event::Output(text)) => output.push_str(&text),
                other => panic!("attendu : initialized, reçu {other:?}"),
            }
        }
        let set = ask(
            "setBreakpoints",
            json!({"source": {"path": program}, "breakpoints": [{"line": 2}]}),
        );
        assert_eq!(set["breakpoints"][0]["verified"], true);
        ask("configurationDone", json!({}));
        assert!(block_on(async_timeout(launch)).is_some());
        let stopped = loop {
            match block_on(async_timeout(events.next())).flatten() {
                Some(Event::Stopped { thread, reason }) => break (thread, reason),
                Some(Event::Output(text)) => output.push_str(&text),
                Some(Event::Continued) => {}
                other => panic!("attendu : stopped, reçu {other:?}"),
            }
        };
        assert_eq!(stopped, (1, "breakpoint".to_owned()));
        let stack = ask("stackTrace", json!({"threadId": 1, "levels": 10}));
        assert_eq!(stack["stackFrames"][0]["name"], "double");
        assert_eq!(stack["stackFrames"][0]["line"], 2);
        assert_eq!(stack["stackFrames"][1]["line"], 7);
        let scopes = ask("scopes", json!({"frameId": 0}));
        let local = scopes["scopes"][0]["variablesReference"].as_i64().unwrap();
        let vars = ask("variables", json!({"variablesReference": local}));
        let names: Vec<&str> = vars["variables"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v["name"].as_str().unwrap())
            .collect();
        assert!(names.contains(&"n"), "{names:?}");
        assert_eq!(
            ask("evaluate", json!({"expression": "n + 1", "frameId": 0}))["result"],
            "22"
        );
        // Un pas : la ligne suivante.
        ask("next", json!({"threadId": 1}));
        loop {
            match block_on(async_timeout(events.next())).flatten() {
                Some(Event::Stopped { reason, .. }) => {
                    assert_eq!(reason, "step");
                    break;
                }
                Some(Event::Output(text)) => output.push_str(&text),
                Some(Event::Continued) => {}
                other => panic!("attendu : stopped, reçu {other:?}"),
            }
        }
        let stack = ask("stackTrace", json!({"threadId": 1, "levels": 10}));
        assert_eq!(stack["stackFrames"][0]["line"], 3);
        ask("continue", json!({"threadId": 1}));
        let mut closed = false;
        let mut seen = Vec::new();
        while let Some(event) = block_on(async_timeout(events.next())).flatten() {
            seen.push(format!("{event:?}"));
            match event {
                Event::Output(text) => output.push_str(&text),
                Event::Exited(code) => assert_eq!(code, 0),
                Event::Closed => {
                    closed = true;
                    break;
                }
                _ => {}
            }
        }
        assert!(closed, "la session doit se terminer : {seen:?} {output:?}");
        assert!(
            output.contains("début") && output.contains("total 42"),
            "{output:?}"
        );
    }

    /// Un vrai programme Java sous l'adaptateur (`javac` + JDWP) : arrêt sur une ligne, pile, variables, pas, fin.
    #[test]
    fn java_programs_stop_on_breakpoints_and_step() {
        let Ok((python, script)) = java_adapter() else {
            return;
        };
        let dir = tempfile::tempdir().unwrap();
        let root = crate::platform::canonical(dir.path()).unwrap();
        let program = root.join("Main.java");
        std::fs::write(
            &program,
            "public class Main {\n    static int twice(int n) {\n        int r = n * 2;\n        return r;\n    }\n\n    public static void main(String[] args) {\n        String nom = \"Ada\";\n        System.out.println(\"début\");\n        int total = twice(21);\n        System.out.println(\"total \" + total);\n    }\n}\n",
        )
        .unwrap();
        let (session, mut events) = Session::spawn_with(&python, &[&script], &root).unwrap();
        let ask = |command: &str, arguments: Value| {
            block_on(async_timeout(session.request(command, arguments)))
                .unwrap_or_else(|| panic!("{command} sans réponse"))
                .unwrap_or_else(|_| panic!("{command} annulé"))
                .unwrap_or_else(|e| panic!("{command} : {e}"))
        };
        ask("initialize", json!({"adapterID": "java"}));
        let launch = session.request("launch", json!({"program": program, "cwd": root}));
        let mut output = String::new();
        loop {
            match block_on(async_timeout(events.next())).flatten() {
                Some(Event::Initialized) => break,
                Some(Event::Output(text)) => output.push_str(&text),
                other => panic!("attendu : initialized, reçu {other:?} {output:?}"),
            }
        }
        assert!(block_on(async_timeout(launch)).is_some());
        let set = ask(
            "setBreakpoints",
            json!({"source": {"path": program}, "breakpoints": [{"line": 3}]}),
        );
        assert_eq!(set["breakpoints"][0]["verified"], true);
        ask("configurationDone", json!({}));
        let stopped = loop {
            match block_on(async_timeout(events.next())).flatten() {
                Some(Event::Stopped { thread, reason }) => break (thread, reason),
                Some(Event::Output(text)) => output.push_str(&text),
                Some(Event::Continued) => {}
                other => panic!("attendu : stopped, reçu {other:?} {output:?}"),
            }
        };
        assert_eq!(stopped, (1, "breakpoint".to_owned()));
        let stack = ask("stackTrace", json!({"threadId": 1, "levels": 10}));
        assert_eq!(stack["stackFrames"][0]["name"], "Main.twice");
        assert_eq!(stack["stackFrames"][0]["line"], 3);
        assert_eq!(stack["stackFrames"][1]["name"], "Main.main");
        assert_eq!(stack["stackFrames"][1]["line"], 10);
        let scopes = ask("scopes", json!({"frameId": 0}));
        let local = scopes["scopes"][0]["variablesReference"].as_i64().unwrap();
        let vars = ask("variables", json!({"variablesReference": local}));
        assert_eq!(vars["variables"][0]["name"], "n");
        assert_eq!(vars["variables"][0]["value"], "21");
        // Dans `main` : une chaîne.
        let scopes = ask("scopes", json!({"frameId": 1}));
        let local = scopes["scopes"][0]["variablesReference"].as_i64().unwrap();
        let vars = ask("variables", json!({"variablesReference": local}));
        let nom = vars["variables"]
            .as_array()
            .unwrap()
            .iter()
            .find(|v| v["name"] == "nom")
            .unwrap_or_else(|| panic!("{vars}"));
        assert_eq!(nom["value"], "\"Ada\"");
        ask("next", json!({"threadId": 1}));
        loop {
            match block_on(async_timeout(events.next())).flatten() {
                Some(Event::Stopped { reason, .. }) => {
                    assert_eq!(reason, "step");
                    break;
                }
                Some(Event::Output(text)) => output.push_str(&text),
                Some(Event::Continued) => {}
                other => panic!("attendu : stopped, reçu {other:?}"),
            }
        }
        let stack = ask("stackTrace", json!({"threadId": 1, "levels": 10}));
        assert_eq!(stack["stackFrames"][0]["line"], 4);
        ask("continue", json!({"threadId": 1}));
        let mut closed = false;
        while let Some(event) = block_on(async_timeout(events.next())).flatten() {
            match event {
                Event::Output(text) => output.push_str(&text),
                Event::Exited(code) => assert_eq!(code, 0),
                Event::Closed => {
                    closed = true;
                    break;
                }
                _ => {}
            }
        }
        assert!(closed, "la session doit se terminer : {output:?}");
        assert!(
            output.contains("début") && output.contains("total 42"),
            "{output:?}"
        );
    }

    /// Un vrai programme Go sous Delve : arrêt sur une ligne, pile, variables, pas, fin.
    #[test]
    fn go_programs_stop_on_breakpoints_and_step() {
        // Sous un service (le runner de la CI), macOS refuse à Delve le contrôle du programme (`task_for_pid`).
        if std::env::var_os("KILN_SANS_DEBOGAGE").is_some() {
            eprintln!("débogage Go non essayé : KILN_SANS_DEBOGAGE");
            return;
        }
        let (Some(dlv), Some(_)) = (
            crate::lsp::find_program("dlv"),
            crate::lsp::find_program("go"),
        ) else {
            return;
        };
        let dir = tempfile::tempdir().unwrap();
        let root = crate::platform::canonical(dir.path()).unwrap();
        std::fs::write(root.join("go.mod"), "module essai\n\ngo 1.21\n").unwrap();
        let program = root.join("main.go");
        std::fs::write(
            &program,
            "package main\n\nimport \"fmt\"\n\nfunc double(n int) int {\n\tr := n * 2\n\treturn r\n}\n\nfunc main() {\n\tfmt.Println(\"début\")\n\ttotal := double(21)\n\tfmt.Println(\"total\", total)\n}\n",
        )
        .unwrap();
        let (session, mut events) = Session::spawn_dlv(&dlv, &root).unwrap();
        let ask = |command: &str, arguments: Value| {
            block_on(async_timeout(session.request(command, arguments)))
                .unwrap_or_else(|| panic!("{command} sans réponse"))
                .unwrap_or_else(|_| panic!("{command} annulé"))
                .unwrap_or_else(|e| panic!("{command} : {e}"))
        };
        ask(
            "initialize",
            json!({"adapterID": "go", "linesStartAt1": true, "columnsStartAt1": true, "pathFormat": "path"}),
        );
        let launch = session.request(
            "launch",
            json!({"mode": "debug", "program": root, "cwd": root}),
        );
        let mut output = String::new();
        loop {
            match block_on(async_timeout(events.next())).flatten() {
                Some(Event::Initialized) => break,
                Some(Event::Output(text)) => output.push_str(&text),
                other => panic!("attendu : initialized, reçu {other:?} {output:?}"),
            }
        }
        let set = ask(
            "setBreakpoints",
            json!({"source": {"path": program}, "breakpoints": [{"line": 6}]}),
        );
        assert_eq!(set["breakpoints"][0]["verified"], true, "{set}");
        ask("configurationDone", json!({}));
        let _ = block_on(async_timeout(launch));
        let thread = loop {
            match block_on(async_timeout(events.next())).flatten() {
                Some(Event::Stopped { thread, reason }) => {
                    assert_eq!(reason, "breakpoint");
                    break thread;
                }
                Some(Event::Output(text)) => output.push_str(&text),
                Some(Event::Continued) => {}
                other => panic!("attendu : stopped, reçu {other:?} {output:?}"),
            }
        };
        let stack = ask("stackTrace", json!({"threadId": thread, "levels": 10}));
        assert_eq!(stack["stackFrames"][0]["name"], "main.double", "{stack}");
        assert_eq!(stack["stackFrames"][0]["line"], 6);
        let frame = stack["stackFrames"][0]["id"].clone();
        let scopes = ask("scopes", json!({"frameId": frame}));
        let local = scopes["scopes"][0]["variablesReference"].as_i64().unwrap();
        let vars = ask("variables", json!({"variablesReference": local}));
        let n = vars["variables"]
            .as_array()
            .unwrap()
            .iter()
            .find(|v| v["name"] == "n")
            .unwrap_or_else(|| panic!("{vars}"));
        assert_eq!(n["value"], "21");
        ask("next", json!({"threadId": thread}));
        loop {
            match block_on(async_timeout(events.next())).flatten() {
                Some(Event::Stopped { .. }) => break,
                Some(Event::Output(text)) => output.push_str(&text),
                Some(Event::Continued) => {}
                other => panic!("attendu : stopped, reçu {other:?}"),
            }
        }
        let stack = ask("stackTrace", json!({"threadId": thread, "levels": 10}));
        assert_eq!(stack["stackFrames"][0]["line"], 7);
        ask("continue", json!({"threadId": thread}));
        let mut closed = false;
        while let Some(event) = block_on(async_timeout(events.next())).flatten() {
            match event {
                Event::Output(text) => output.push_str(&text),
                Event::Closed => {
                    closed = true;
                    break;
                }
                _ => {}
            }
        }
        assert!(closed, "la session doit se terminer : {output:?}");
        assert!(
            output.contains("début") && output.contains("total 42"),
            "{output:?}"
        );
    }

    /// Un vrai programme Python sous l'adaptateur : arrêt sur une ligne, pile, variables, pas, fin.
    #[test]
    fn python_programs_stop_on_breakpoints_and_step() {
        let dir = tempfile::tempdir().unwrap();
        let root = crate::platform::canonical(dir.path()).unwrap();
        let Ok((python, script)) = python_adapter(&root) else {
            return;
        };
        let program = root.join("essai.py");
        std::fs::write(
            &program,
            "def double(n):\n    r = n * 2\n    return r\n\nuser = {'nom': 'Ada', 'age': 36}\nprint('début')\ntotal = double(21)\nprint('total', total)\n",
        )
        .unwrap();
        let (session, mut events) = Session::spawn_with(&python, &[&script], &root).unwrap();
        let ask = |command: &str, arguments: Value| {
            block_on(async_timeout(session.request(command, arguments)))
                .unwrap_or_else(|| panic!("{command} sans réponse"))
                .unwrap_or_else(|_| panic!("{command} annulé"))
                .unwrap_or_else(|e| panic!("{command} : {e}"))
        };
        ask("initialize", json!({"adapterID": "python"}));
        let launch = session.request("launch", json!({"program": program, "cwd": root}));
        let mut output = String::new();
        loop {
            match block_on(async_timeout(events.next())).flatten() {
                Some(Event::Initialized) => break,
                Some(Event::Output(text)) => output.push_str(&text),
                other => panic!("attendu : initialized, reçu {other:?}"),
            }
        }
        let set = ask(
            "setBreakpoints",
            json!({"source": {"path": program}, "breakpoints": [{"line": 2}]}),
        );
        assert_eq!(set["breakpoints"][0]["verified"], true);
        ask("configurationDone", json!({}));
        assert!(block_on(async_timeout(launch)).is_some());
        let stopped = loop {
            match block_on(async_timeout(events.next())).flatten() {
                Some(Event::Stopped { thread, reason }) => break (thread, reason),
                Some(Event::Output(text)) => output.push_str(&text),
                Some(Event::Continued) => {}
                other => panic!("attendu : stopped, reçu {other:?}"),
            }
        };
        assert_eq!(stopped, (1, "breakpoint".to_owned()));
        let stack = ask("stackTrace", json!({"threadId": 1, "levels": 10}));
        assert_eq!(stack["stackFrames"][0]["name"], "double");
        assert_eq!(stack["stackFrames"][0]["line"], 2);
        assert_eq!(stack["stackFrames"][1]["line"], 7);
        let scopes = ask("scopes", json!({"frameId": 0}));
        let local = scopes["scopes"][0]["variablesReference"].as_i64().unwrap();
        let vars = ask("variables", json!({"variablesReference": local}));
        assert_eq!(vars["variables"][0]["name"], "n");
        assert_eq!(vars["variables"][0]["value"], "21");
        assert_eq!(
            ask("evaluate", json!({"expression": "n + 1", "frameId": 0}))["result"],
            "22"
        );
        ask("next", json!({"threadId": 1}));
        loop {
            match block_on(async_timeout(events.next())).flatten() {
                Some(Event::Stopped { reason, .. }) => {
                    assert_eq!(reason, "step");
                    break;
                }
                Some(Event::Output(text)) => output.push_str(&text),
                other => panic!("attendu : stopped, reçu {other:?}"),
            }
        }
        let stack = ask("stackTrace", json!({"threadId": 1, "levels": 10}));
        assert_eq!(stack["stackFrames"][0]["line"], 3);
        ask("continue", json!({"threadId": 1}));
        let mut closed = false;
        while let Some(event) = block_on(async_timeout(events.next())).flatten() {
            match event {
                Event::Output(text) => output.push_str(&text),
                Event::Exited(code) => assert_eq!(code, 0),
                Event::Closed => {
                    closed = true;
                    break;
                }
                _ => {}
            }
        }
        assert!(closed, "la session doit se terminer : {output:?}");
        assert!(
            output.contains("début") && output.contains("total 42"),
            "{output:?}"
        );
    }

    /// Une attente bornée : un adaptateur muet fait échouer le test au lieu de le bloquer.
    async fn async_timeout<T>(future: impl std::future::Future<Output = T>) -> Option<T> {
        use futures::FutureExt as _;
        let timer = futures::future::poll_fn({
            let start = std::time::Instant::now();
            move |cx| {
                if start.elapsed() > std::time::Duration::from_secs(20) {
                    std::task::Poll::Ready(())
                } else {
                    cx.waker().wake_by_ref();
                    std::thread::sleep(std::time::Duration::from_millis(5));
                    std::task::Poll::Pending
                }
            }
        });
        futures::select! {
            value = Box::pin(future).fuse() => Some(value),
            () = timer.fuse() => None,
        }
    }
}

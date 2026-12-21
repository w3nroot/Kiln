//! Un client du Language Server Protocol, au-dessus de l'entrée et de la sortie d'un serveur.

pub mod edit;
pub mod effort;
mod server;
pub mod signature;
pub mod uri;

static VERSION: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(1);

/// Un numéro de version qui ne revient jamais en arrière, pour tous les documents : les serveurs
/// n'exigent que la croissance, et deux sources d'envoi (l'éditeur, la complétion) peuvent se croiser.
pub fn next_version() -> i32 {
    VERSION.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

pub use server::{
    SERVERS, Spec, angular_plugin, angular_probes, find_program, project_dir, register_server,
    server_for, vue_options, vue_typescript,
};

use std::{
    collections::HashMap,
    io::{self, BufRead, BufReader, Read, Write},
    path::Path,
    process::{Child, Stdio},
    sync::{Arc, Mutex, mpsc},
    thread,
};

use futures::channel::{
    mpsc::{UnboundedReceiver, unbounded},
    oneshot,
};
use serde_json::{Value, json};

/// L'unité des colonnes dans les échanges avec un serveur.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Encoding {
    Utf16,
    Utf32,
}

/// Ce que le serveur envoie de lui-même.
#[derive(Debug)]
pub enum Event {
    /// Le serveur en sait plus : les indications de types sont à redemander.
    HintsChanged,
    Diagnostics(lsp_types::PublishDiagnosticsParams),
    /// Une tâche longue (indexation…) commence, avance ou se termine (`None`).
    Progress(Option<String>),
    Exited,
}

type Pending = Arc<Mutex<HashMap<i64, oneshot::Sender<Result<Value, String>>>>>;

pub struct Client {
    outgoing: mpsc::Sender<Value>,
    pending: Pending,
    next_id: Mutex<i64>,
    child: Mutex<Option<Child>>,
}

pub(crate) fn write_message(writer: &mut impl Write, message: &Value) -> io::Result<()> {
    let body = message.to_string();
    write!(writer, "Content-Length: {}\r\n\r\n{body}", body.len())?;
    writer.flush()
}

/// La taille maximale d'un message d'un serveur de langage (les plus gros : les symboles de tout un espace de travail).
const MAX_MESSAGE_BYTES: usize = 256 * 1024 * 1024;

pub(crate) fn read_message(reader: &mut impl BufRead) -> io::Result<Option<Value>> {
    let mut length = None;
    loop {
        let mut header = String::new();
        if reader.read_line(&mut header)? == 0 {
            return Ok(None);
        }
        let header = header.trim_end();
        if header.is_empty() {
            break;
        }
        if let Some(value) = header.strip_prefix("Content-Length:") {
            length = value.trim().parse::<usize>().ok();
        }
    }
    let length = length.ok_or_else(|| io::Error::other("message sans Content-Length"))?;
    // Un serveur qui annonce une taille démesurée ne doit pas faire allouer toute la mémoire : on borne, et on ne réserve
    // que ce qui arrive vraiment.
    if length > MAX_MESSAGE_BYTES {
        return Err(io::Error::other(format!(
            "message de {length} octets, au-delà de la limite de {MAX_MESSAGE_BYTES}"
        )));
    }
    let mut body = Vec::new();
    reader.take(length as u64).read_to_end(&mut body)?;
    if body.len() != length {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    Ok(Some(serde_json::from_slice(&body)?))
}

impl Client {
    /// Lance `program` dans `root` et échange avec lui.
    pub fn spawn(
        program: &Path,
        args: &[&str],
        root: &Path,
    ) -> io::Result<(Arc<Self>, UnboundedReceiver<Event>)> {
        Self::spawn_with(program, args, root, crate::platform::Priority::Normal, &[])
    }

    /// Comme [`Client::spawn`], à la priorité `priority` ; si le programme de la priorité manque, sans elle.
    pub fn spawn_with(
        program: &Path,
        args: &[&str],
        root: &Path,
        priority: crate::platform::Priority,
        environment: &[(&str, String)],
    ) -> io::Result<(Arc<Self>, UnboundedReceiver<Event>)> {
        match Self::launch(program, args, root, priority, environment) {
            Err(error) if priority != crate::platform::Priority::Normal && program.is_file() => {
                let _ = error;
                Self::launch(
                    program,
                    args,
                    root,
                    crate::platform::Priority::Normal,
                    environment,
                )
            }
            result => result,
        }
    }

    fn launch(
        program: &Path,
        args: &[&str],
        root: &Path,
        priority: crate::platform::Priority,
        environment: &[(&str, String)],
    ) -> io::Result<(Arc<Self>, UnboundedReceiver<Event>)> {
        // Les serveurs écrits pour Node trouvent `node` à côté d'eux.
        let mut search: Vec<_> = program
            .parent()
            .map(Path::to_path_buf)
            .into_iter()
            .collect();
        search.extend(std::env::split_paths(
            &std::env::var_os("PATH").unwrap_or_default(),
        ));
        let mut command = crate::platform::command_with_priority(program, priority);
        if let Ok(path) = std::env::join_paths(search) {
            command.env("PATH", path);
        }
        command.envs(environment.iter().map(|(k, v)| (k, v)));
        let mut child = command
            .args(args)
            .current_dir(root)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let (Some(input), Some(output)) = (child.stdin.take(), child.stdout.take()) else {
            return Err(io::Error::other("entrée ou sortie du serveur indisponible"));
        };
        let (client, events) = Self::connect(output, input);
        if let Ok(mut slot) = client.child.lock() {
            *slot = Some(child);
        }
        Ok((client, events))
    }

    pub fn connect(
        output: impl Read + Send + 'static,
        mut input: impl Write + Send + 'static,
    ) -> (Arc<Self>, UnboundedReceiver<Event>) {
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
        let reader_pending = pending.clone();
        let replies = outgoing.clone();
        thread::spawn(move || {
            let mut reader = BufReader::new(output);
            while let Ok(Some(message)) = read_message(&mut reader) {
                let id = message.get("id").cloned();
                let method = message.get("method").and_then(Value::as_str);
                let params = message.get("params").cloned().unwrap_or(Value::Null);
                match (method, id) {
                    // Une demande du serveur : il attend une réponse, même vide.
                    (Some(method), Some(id)) => {
                        if method == "workspace/inlayHint/refresh" {
                            events.unbounded_send(Event::HintsChanged).ok();
                        }
                        let result = match method {
                            "workspace/configuration" => {
                                let count = params["items"].as_array().map_or(0, Vec::len);
                                Value::Array(vec![Value::Null; count])
                            }
                            _ => Value::Null,
                        };
                        replies
                            .send(json!({"jsonrpc": "2.0", "id": id, "result": result}))
                            .ok();
                    }
                    (Some("textDocument/publishDiagnostics"), None) => {
                        if let Ok(params) = serde_json::from_value(params) {
                            events.unbounded_send(Event::Diagnostics(params)).ok();
                        }
                    }
                    (Some("$/progress"), None) => {
                        let value = &params["value"];
                        let text = (value["kind"] != "end").then(|| {
                            ["title", "message"]
                                .iter()
                                .filter_map(|k| value[*k].as_str())
                                .collect::<Vec<_>>()
                                .join(" ")
                        });
                        events.unbounded_send(Event::Progress(text)).ok();
                    }
                    (None, Some(id)) => {
                        let sender = id
                            .as_i64()
                            .and_then(|id| reader_pending.lock().ok()?.remove(&id));
                        if let Some(sender) = sender {
                            let result = match message.get("error") {
                                Some(error) => {
                                    Err(error["message"].as_str().unwrap_or("erreur").into())
                                }
                                None => Ok(message["result"].clone()),
                            };
                            sender.send(result).ok();
                        }
                    }
                    _ => {}
                }
            }
            // Les demandes sans réponse échouent au lieu d'attendre pour toujours.
            if let Ok(mut pending) = reader_pending.lock() {
                pending.clear();
            }
            events.unbounded_send(Event::Exited).ok();
        });
        let client = Self {
            outgoing,
            pending,
            next_id: Mutex::new(0),
            child: Mutex::new(None),
        };
        (Arc::new(client), receiver)
    }

    pub fn notify(&self, method: &str, params: Value) {
        self.outgoing
            .send(json!({"jsonrpc": "2.0", "method": method, "params": params}))
            .ok();
    }

    /// Envoie une demande. La réponse arrive sur le canal ; il se ferme si le serveur s'arrête.
    pub fn request(&self, method: &str, params: Value) -> oneshot::Receiver<Result<Value, String>> {
        let (sender, receiver) = oneshot::channel();
        let Ok(mut next) = self.next_id.lock() else {
            return receiver;
        };
        *next += 1;
        if let Ok(mut pending) = self.pending.lock() {
            pending.insert(*next, sender);
        }
        self.outgoing
            .send(json!({"jsonrpc": "2.0", "id": *next, "method": method, "params": params}))
            .ok();
        receiver
    }

    /// La poignée de main initiale. Les messages envoyés ensuite partent dans l'ordre.
    pub async fn initialize(
        &self,
        root: &Path,
        options: serde_json::Value,
    ) -> Result<Encoding, String> {
        let params = json!({
            "initializationOptions": options,
            "processId": std::process::id(),
            "rootUri": uri::from_path(root),
            "capabilities": {
                // L'éditeur compte les colonnes en caractères, ce qui correspond à UTF-32.
                "general": {"positionEncodings": ["utf-32", "utf-16"]},
                "window": {"workDoneProgress": true},
                "workspace": {"workspaceEdit": {"documentChanges": true,
                    "resourceOperations": ["create", "rename", "delete"]},
                    "inlayHint": {"refreshSupport": true}},
                "textDocument": {
                    "completion": {"completionItem": {"snippetSupport": false}},
                    "hover": {"contentFormat": ["markdown", "plaintext"]},
                    "definition": {"linkSupport": true},
                    "signatureHelp": {"signatureInformation": {"activeParameterSupport": true}},
                    "documentSymbol": {"hierarchicalDocumentSymbolSupport": true},
                    "publishDiagnostics": {},
                    "inlayHint": {},
                    "selectionRange": {},
                    "typeDefinition": {"linkSupport": true},
                    "codeAction": {
                        "codeActionLiteralSupport": {"codeActionKind": {"valueSet":
                            ["quickfix", "refactor", "refactor.extract", "refactor.inline", "refactor.rewrite", "source"]}},
                        "resolveSupport": {"properties": ["edit"]},
                        "dataSupport": true
                    },
                    "synchronization": {"didSave": true}
                }
            }
        });
        let answer = self
            .request("initialize", params)
            .await
            .map_err(|_| "serveur arrêté")??;
        self.notify("initialized", json!({}));
        // Sans précision du serveur, le protocole compte en UTF-16.
        Ok(match answer["capabilities"]["positionEncoding"].as_str() {
            Some("utf-32") => Encoding::Utf32,
            _ => Encoding::Utf16,
        })
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        if let Ok(mut child) = self.child.lock()
            && let Some(mut child) = child.take()
        {
            child.kill().ok();
            child.wait().ok();
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn an_oversized_or_truncated_message_is_refused() {
        let mut huge = std::io::Cursor::new(b"Content-Length: 99999999999\r\n\r\n{}".to_vec());
        assert!(read_message(&mut huge).is_err());
        let mut cut = std::io::Cursor::new(b"Content-Length: 50\r\n\r\n{}".to_vec());
        assert!(read_message(&mut cut).is_err());
        let mut fine = std::io::Cursor::new(b"Content-Length: 2\r\n\r\n{}".to_vec());
        assert!(read_message(&mut fine).unwrap().is_some());
    }

    use super::*;
    use futures::{StreamExt, executor::block_on};
    use std::io::pipe;

    #[test]
    fn matches_responses_and_forwards_diagnostics() {
        let (client_input, server_output) = pipe().unwrap();
        let (server_input, client_output) = pipe().unwrap();
        let server = thread::spawn(move || {
            let mut output = server_output;
            let request = read_message(&mut BufReader::new(server_input))
                .unwrap()
                .unwrap();
            let diagnostics = json!({"jsonrpc": "2.0", "method": "textDocument/publishDiagnostics",
                "params": {"uri": "file:///a.rs", "diagnostics": []}});
            write_message(&mut output, &diagnostics).unwrap();
            let response = json!({"jsonrpc": "2.0", "id": request["id"], "result": "été"});
            write_message(&mut output, &response).unwrap();
        });
        let (client, mut events) = Client::connect(client_input, client_output);
        let response = block_on(client.request("test", Value::Null))
            .unwrap()
            .unwrap();
        assert_eq!(response, "été");
        assert!(matches!(
            block_on(events.next()),
            Some(Event::Diagnostics(_))
        ));
        server.join().unwrap();
        assert!(matches!(block_on(events.next()), Some(Event::Exited)));
    }

    /// Les vrais serveurs doivent être installés : `cargo test -p rsdev-core -- --ignored`.
    /// Attend une erreur qui contient `error` sur `file`, puis la complétion de `field` au point de `member`.
    fn check_server(files: &[(&str, &str)], file: &str, error: &str, member: &str, field: &str) {
        use std::{sync::mpsc, time::Duration};
        let dir = tempfile::tempdir().unwrap();
        let root = crate::platform::canonical(dir.path()).unwrap();
        for (name, content) in files {
            let path = root.join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, content).unwrap();
        }
        let path = root.join(file);
        let source = std::fs::read_to_string(&path).unwrap();
        let (spec, language) = server_for(&path).unwrap();
        let program = spec.find().expect("serveur installé");
        let (client, mut events) = Client::spawn(&program, spec.args, &root).unwrap();
        let options = match spec.name {
            "vue" => vue_options(&root, &program).expect("TypeScript"),
            _ => Value::Null,
        };
        let wait = Duration::from_secs(180);
        let (done, initialized) = mpsc::channel();
        let (server, folder) = (client.clone(), root.clone());
        thread::spawn(move || done.send(block_on(server.initialize(&folder, options)).map(|_| ())));
        initialized.recv_timeout(wait).unwrap().unwrap();
        let uri = uri::from_path(&path);
        client.notify(
            "textDocument/didOpen",
            json!({"textDocument": {"uri": uri, "languageId": language, "version": 1, "text": source}}),
        );
        let (send, seen) = mpsc::channel();
        thread::spawn(move || {
            while let Some(event) = block_on(events.next()) {
                if let Event::Diagnostics(params) = event {
                    for diagnostic in params.diagnostics {
                        send.send(diagnostic.message).ok();
                    }
                }
            }
        });
        loop {
            let message = seen.recv_timeout(wait).expect("erreur jamais signalée");
            if message.contains(error) {
                break;
            }
        }
        let (line, text) = source
            .lines()
            .enumerate()
            .find(|(_, l)| l.contains(member))
            .unwrap();
        let character = text.find(member).unwrap() + member.find('.').unwrap() + 1;
        // Un serveur qui indexe encore peut répondre à vide : on redemande.
        let mut completion = String::new();
        for _ in 0..30 {
            let (done, answer) = mpsc::channel();
            let pending = client.request(
                "textDocument/completion",
                json!({"textDocument": {"uri": uri}, "position": {"line": line, "character": character}}),
            );
            thread::spawn(move || done.send(block_on(pending)));
            if let Ok(Ok(Ok(result))) = answer.recv_timeout(wait) {
                completion = result.to_string();
            }
            if completion.contains(field) {
                return;
            }
            thread::sleep(Duration::from_secs(2));
        }
        panic!("{field} non proposé : {completion}");
    }

    fn check_component(file: &str, source: &str) {
        let files = [
            ("package.json", r#"{"name":"essai","private":true}"#),
            (
                "tsconfig.json",
                r#"{"compilerOptions":{"strict":true},"include":["**/*"]}"#,
            ),
            (file, source),
        ];
        check_server(&files, file, "not assignable", "person.", "\"firstName\"");
    }

    #[test]
    #[ignore = "demande rust-analyzer"]
    fn real_rust_server_reports_errors_and_completes() {
        check_server(
            &[
                (
                    "Cargo.toml",
                    "[package]\nname = \"essai\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
                ),
                (
                    "src/main.rs",
                    "struct Person {\n    first_name: u8,\n}\n\nfn main() {\n    let _count: i32 = \"trois\";\n    let person = Person { first_name: 1 };\n    let _ = person.first_name;\n}\n",
                ),
            ],
            "src/main.rs",
            "mismatched",
            "person.",
            "first_name",
        );
    }

    #[test]
    #[ignore = "demande gopls"]
    fn real_go_server_reports_errors_and_completes() {
        check_server(
            &[
                ("go.mod", "module essai\n\ngo 1.22\n"),
                (
                    "main.go",
                    "package main\n\ntype Person struct{ FirstName string }\n\nfunc main() {\n\tvar count int = \"trois\"\n\tperson := Person{}\n\tprintln(count, person.FirstName)\n}\n",
                ),
            ],
            "main.go",
            "cannot use",
            "person.",
            "FirstName",
        );
    }

    #[test]
    #[ignore = "demande pyright"]
    fn real_python_server_reports_errors_and_completes() {
        check_server(
            &[(
                "main.py",
                "class Person:\n    first_name: str = \"Ada\"\n\n\ncount: int = \"trois\"\nperson = Person()\nprint(count, person.first_name)\n",
            )],
            "main.py",
            "not assignable",
            "person.",
            "first_name",
        );
    }

    #[test]
    #[ignore = "demande kotlin-language-server"]
    fn real_kotlin_server_reports_errors_and_completes() {
        check_server(
            &[(
                "src/Main.kt",
                "data class Person(val firstName: String)\n\nfun main() {\n    val count: Int = \"trois\"\n    val person = Person(\"Ada\")\n    val name = person.firstName\n    println(name + count)\n}\n",
            )],
            "src/Main.kt",
            "Type mismatch",
            "person.",
            "firstName",
        );
    }

    const SCRIPT: &str = "const count: number = \"trois\";\nconst person = { firstName: \"Ada\" };\nperson.firstName;\n";

    #[test]
    #[ignore = "demande vue-language-server et TypeScript"]
    fn real_vue_server_reports_errors_and_completes() {
        let source = format!(
            "<script setup lang=\"ts\">\n{SCRIPT}</script>\n\n<template>\n  <p>{{{{ count }}}}</p>\n</template>\n"
        );
        check_component("Counter.vue", &source);
    }

    #[test]
    #[ignore = "demande svelteserver"]
    fn real_svelte_server_reports_errors_and_completes() {
        let source = format!("<script lang=\"ts\">\n{SCRIPT}</script>\n\n<p>{{count}}</p>\n");
        check_component("Counter.svelte", &source);
    }
}

//! L'assistant de code : envoie ce que l'utilisateur désigne à un modèle qu'il a choisi, et rend sa réponse.
//!
//! Rien ne part sans trois choses : un point d'accès qu'il a configuré, sa clé (une variable d'environnement, sinon le
//! fichier de clé qu'il a enregistré, lisible par lui seul) et son accord pour *ce* point d'accès. Un fichier qui a l'air de
//! contenir des secrets (`.env`, clés privées, identifiants) n'est jamais envoyé. Seuls Anthropic (`/v1/messages`) et le
//! format OpenAI (`/chat/completions`, que parlent aussi les modèles locaux comme Ollama) sont compris. Le HTTP en clair
//! n'est accepté que vers la machine locale.

use std::{
    path::{Path, PathBuf},
    time::Duration,
};

use serde_json::{Value, json};

use crate::state::AssistantSettings;

/// Ce qu'on envoie au plus : le reste est coupé (et la réponse le dit).
pub const MAX_CODE_BYTES: usize = 60_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Style {
    Anthropic,
    OpenAi,
}

pub fn style(endpoint: &str) -> Style {
    if endpoint
        .trim_end_matches('/')
        .ends_with("/chat/completions")
    {
        Style::OpenAi
    } else {
        Style::Anthropic
    }
}

/// La machine du point d'accès, pour l'afficher.
pub fn host(endpoint: &str) -> String {
    endpoint
        .split_once("://")
        .map_or(endpoint, |(_, rest)| rest)
        .split(['/', '?'])
        .next()
        .unwrap_or_default()
        .to_owned()
}

pub fn is_local(endpoint: &str) -> bool {
    let host = host(endpoint);
    let name = host.rsplit_once(':').map_or(host.as_str(), |(n, p)| {
        if p.chars().all(|c| c.is_ascii_digit()) {
            n
        } else {
            host.as_str()
        }
    });
    matches!(name, "localhost" | "127.0.0.1" | "[::1]")
}

pub fn validate_endpoint(endpoint: &str) -> Result<(), String> {
    let endpoint = endpoint.trim();
    let secure = endpoint.starts_with("https://") && host(endpoint).len() > 1;
    if secure || (endpoint.starts_with("http://") && is_local(endpoint)) {
        Ok(())
    } else if endpoint.starts_with("http://") {
        Err("le HTTP en clair n'est accepté que vers la machine locale".into())
    } else {
        Err("l'adresse doit commencer par https:// (ou http://localhost)".into())
    }
}

/// Un fichier qui ne doit jamais partir : secrets probables.
pub fn refuse_path(path: &Path) -> Option<&'static str> {
    let name = path.file_name()?.to_string_lossy().to_ascii_lowercase();
    let extension = path
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    let secret_name = name == ".env"
        || name.starts_with(".env.")
        || name.starts_with("id_rsa")
        || name.starts_with("id_ed25519")
        || name.starts_with("id_ecdsa")
        || name.starts_with("credentials")
        || name == ".netrc"
        || name == ".npmrc"
        || name == ".pypirc"
        || name.contains("secret");
    let secret_ext = matches!(
        extension.as_str(),
        "pem" | "key" | "p12" | "pfx" | "keystore" | "jks" | "ppk"
    );
    (secret_name || secret_ext)
        .then_some("ce fichier a l'air de contenir des secrets : il n'est jamais envoyé")
}

// — La clé —

pub fn key_file() -> Option<PathBuf> {
    crate::state::default_path().map(|p| p.with_file_name("assistant.key"))
}

/// La clé : la variable d'environnement nommée dans les réglages, sinon le fichier de clé.
pub fn load_key(settings: &AssistantSettings) -> Option<String> {
    let from_env = std::env::var(&settings.key_env)
        .ok()
        .map(|k| k.trim().to_owned())
        .filter(|k| !k.is_empty());
    from_env.or_else(|| {
        let text = std::fs::read_to_string(key_file()?).ok()?;
        Some(text.trim().to_owned()).filter(|k| !k.is_empty())
    })
}

pub fn save_key(key: &str) -> Result<(), String> {
    let file = key_file().ok_or("dossier de réglages introuvable")?;
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    // Créé lisible par son propriétaire seul avant d'y écrire la clé.
    let _ = std::fs::remove_file(&file);
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    use std::io::Write;
    options
        .open(&file)
        .and_then(|mut f| f.write_all(key.trim().as_bytes()))
        .map_err(|e| e.to_string())
}

pub fn forget_key() -> bool {
    key_file().is_some_and(|f| std::fs::remove_file(f).is_ok())
}

// — Les demandes —

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    pub system: String,
    pub user: String,
    pub max_tokens: u32,
}

/// Coupe `text` à `max` octets sur une frontière de caractère ; vrai si quelque chose a été retiré.
pub fn limit(text: &str, max: usize) -> (&str, bool) {
    if text.len() <= max {
        return (text, false);
    }
    let mut end = max;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    (&text[..end], true)
}

fn fenced(language: &str, code: &str) -> String {
    let (code, cut) = limit(code, MAX_CODE_BYTES);
    let note = if cut {
        "\n[… le reste du fichier n'est pas envoyé]"
    } else {
        ""
    };
    format!("```{language}\n{code}\n```{note}")
}

pub fn explain(language: &str, path: &str, code: &str) -> Request {
    Request {
        system: "Tu es un relecteur de code précis. Réponds en français, sans détour : ce que fait le code, ses pièges \
                 éventuels, et au besoin une amélioration concrète."
            .into(),
        user: format!("Explique ce code ({path}).\n\n{}", fenced(language, code)),
        max_tokens: 1500,
    }
}

pub fn ask(language: &str, path: &str, question: &str, code: &str) -> Request {
    Request {
        system: "Tu es un assistant de programmation intégré à un IDE. Réponds en français, de façon concise et exacte, \
                 en t'appuyant sur le code fourni."
            .into(),
        user: format!("Fichier {path}.\n\n{}\n\nQuestion : {question}", fenced(language, code)),
        max_tokens: 1500,
    }
}

pub fn edit(language: &str, path: &str, instruction: &str, code: &str) -> Request {
    Request {
        system: "Tu modifies du code. Réponds uniquement avec le code qui remplace celui qu'on te donne, complet, dans le \
                 même langage et le même style, sans explication ni commentaire sur ta réponse."
            .into(),
        user: format!("Fichier {path}.\nModification demandée : {instruction}\n\n{}", fenced(language, code)),
        max_tokens: 4000,
    }
}

pub fn commit_message(diff: &str) -> Request {
    let (diff, cut) = limit(diff, MAX_CODE_BYTES);
    Request {
        system: "Tu rédiges des messages de commit en français : une ligne de résumé d'au plus 72 caractères à l'impératif \
                 ou au passé composé selon l'usage du projet, une ligne vide, puis au besoin quelques lignes sur le \
                 pourquoi. Réponds uniquement avec le message."
            .into(),
        user: format!("Rédige le message de commit de ces changements.\n\n```diff\n{diff}\n```{}", if cut { "\n[… coupé]" } else { "" }),
        max_tokens: 400,
    }
}

/// Le code d'une réponse qui n'est pas restée sobre : sans la clôture ```langage … ``` qui l'entoure, s'il y en a une.
pub fn extract_code(answer: &str) -> String {
    let trimmed = answer.trim_matches(['\n', '\r']);
    let Some(rest) = trimmed.trim_start().strip_prefix("```") else {
        return answer.to_owned();
    };
    let Some(newline) = rest.find('\n') else {
        return answer.to_owned();
    };
    let body = &rest[newline + 1..];
    match body.trim_end().strip_suffix("```") {
        Some(code) => {
            code.trim_end_matches('\n').to_owned() + if answer.ends_with('\n') { "\n" } else { "" }
        }
        None => answer.to_owned(),
    }
}

fn body(settings: &AssistantSettings, request: &Request) -> Value {
    match style(&settings.endpoint) {
        Style::Anthropic => json!({
            "model": settings.model,
            "max_tokens": request.max_tokens,
            "system": request.system,
            "messages": [{"role": "user", "content": request.user}],
        }),
        Style::OpenAi => json!({
            "model": settings.model,
            "max_tokens": request.max_tokens,
            "messages": [
                {"role": "system", "content": request.system},
                {"role": "user", "content": request.user},
            ],
        }),
    }
}

/// Le texte de la réponse du fournisseur.
fn answer(style: Style, json: &Value) -> Option<String> {
    match style {
        Style::Anthropic => {
            let parts: Vec<&str> = json["content"]
                .as_array()?
                .iter()
                .filter(|p| p["type"] == "text")
                .filter_map(|p| p["text"].as_str())
                .collect();
            (!parts.is_empty()).then(|| parts.concat())
        }
        Style::OpenAi => json["choices"][0]["message"]["content"]
            .as_str()
            .map(str::to_owned),
    }
}

/// Un morceau de réponse reçu en flux (`data: {…}` d'un flux d'événements) : le texte qu'il ajoute, ou une erreur du
/// fournisseur survenue en cours de route.
fn delta(style: Style, json: &Value) -> Result<Option<String>, String> {
    if json["type"] == "error" {
        let detail = json["error"]["message"]
            .as_str()
            .unwrap_or("erreur du fournisseur");
        return Err(detail.to_owned());
    }
    Ok(match style {
        Style::Anthropic => (json["type"] == "content_block_delta"
            && json["delta"]["type"] == "text_delta")
            .then(|| json["delta"]["text"].as_str().map(str::to_owned))
            .flatten(),
        Style::OpenAi => json["choices"][0]["delta"]["content"]
            .as_str()
            .map(str::to_owned),
    }
    .filter(|t| !t.is_empty()))
}

/// Envoie la demande. Bloquant : à lancer hors du fil de l'interface. La clé ne va que dans l'en-tête d'authentification.
pub fn send(
    settings: &AssistantSettings,
    key: Option<&str>,
    request: &Request,
) -> Result<String, String> {
    send_with(settings, key, request, None)
}

/// Comme `send`, mais la réponse est demandée en flux : `on_delta` reçoit chaque morceau de texte dès qu'il arrive, et la
/// réponse entière est rendue à la fin. Un serveur qui répond d'un bloc (sans flux) est aussi accepté : `on_delta` reçoit
/// alors tout le texte d'un coup.
pub fn send_stream(
    settings: &AssistantSettings,
    key: Option<&str>,
    request: &Request,
    on_delta: &mut dyn FnMut(&str),
) -> Result<String, String> {
    send_with(settings, key, request, Some(on_delta))
}

fn send_with(
    settings: &AssistantSettings,
    key: Option<&str>,
    request: &Request,
    mut on_delta: Option<&mut dyn FnMut(&str)>,
) -> Result<String, String> {
    validate_endpoint(&settings.endpoint)?;
    let style = style(&settings.endpoint);
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(120)))
        .user_agent("Kiln-assistant")
        .http_status_as_error(false)
        .build()
        .into();
    let mut call = agent.post(settings.endpoint.trim());
    if let Some(key) = key {
        call = match style {
            Style::Anthropic => call
                .header("x-api-key", key)
                .header("anthropic-version", "2023-06-01"),
            Style::OpenAi => call.header("authorization", &format!("Bearer {key}")),
        };
    } else if style == Style::Anthropic {
        call = call.header("anthropic-version", "2023-06-01");
    }
    let mut payload = body(settings, request);
    if on_delta.is_some() {
        payload["stream"] = Value::Bool(true);
    }
    let mut response = call
        .header("content-type", "application/json")
        .send(payload.to_string())
        .map_err(|e| format!("{} injoignable : {e}", host(&settings.endpoint)))?;
    let status = response.status().as_u16();
    let streaming = (200..300).contains(&status)
        && response
            .headers()
            .get("content-type")
            .and_then(|v| v.to_str().ok())
            .is_some_and(|v| v.contains("text/event-stream"));
    if streaming && let Some(on_delta) = on_delta.as_deref_mut() {
        use std::io::BufRead;
        let reader = std::io::BufReader::new(response.body_mut().as_reader());
        let mut whole = String::new();
        for line in reader.lines() {
            let line = line.map_err(|e| format!("flux interrompu : {e}"))?;
            let Some(data) = line.strip_prefix("data:") else {
                continue;
            };
            let data = data.trim();
            if data == "[DONE]" {
                break;
            }
            let Ok(json) = serde_json::from_str::<Value>(data) else {
                continue;
            };
            if let Some(text) = delta(style, &json)? {
                on_delta(&text);
                whole.push_str(&text);
            }
        }
        return if whole.is_empty() {
            Err("réponse vide".to_owned())
        } else {
            Ok(whole)
        };
    }
    let text = response
        .body_mut()
        .read_to_string()
        .map_err(|e| e.to_string())?;
    let json: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
    if !(200..300).contains(&status) {
        let detail = json["error"]["message"]
            .as_str()
            .or_else(|| json["error"].as_str())
            .map(str::to_owned)
            .unwrap_or_else(|| text.chars().take(200).collect());
        return Err(match status {
            401 | 403 => format!(
                "clé refusée par {} ({status}) : {detail}",
                host(&settings.endpoint)
            ),
            429 => format!("trop de demandes ({status}) : {detail}"),
            _ => format!("{} a répondu {status} : {detail}", host(&settings.endpoint)),
        });
    }
    let whole =
        answer(style, &json).ok_or_else(|| "réponse vide ou de forme inconnue".to_owned())?;
    if let Some(on_delta) = on_delta {
        on_delta(&whole);
    }
    Ok(whole)
}

/// Les changements indexés du dépôt, pour proposer un message de commit.
pub fn staged_diff(root: &Path) -> Result<String, String> {
    let output = crate::platform::command("git")
        .args(["diff", "--cached", "--no-color", "--no-ext-diff"])
        .current_dir(root)
        .output()
        .map_err(|e| e.to_string())?;
    let diff = String::from_utf8_lossy(&output.stdout).into_owned();
    if diff.trim().is_empty() {
        Err("rien n'est indexé : ajoutez des fichiers au commit d'abord".into())
    } else {
        Ok(diff)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;

    fn settings(endpoint: &str) -> AssistantSettings {
        AssistantSettings {
            endpoint: endpoint.into(),
            model: "modele-essai".into(),
            key_env: "KILN_TEST_CLE_ABSENTE".into(),
            consented: Vec::new(),
        }
    }

    /// Un faux fournisseur : lit une requête, la rend, répond `status` avec `reply`.
    fn serve(status: u16, reply: &'static str) -> (String, std::thread::JoinHandle<String>) {
        serve_as(status, "application/json", reply)
    }

    fn serve_as(
        status: u16,
        content_type: &'static str,
        reply: &'static str,
    ) -> (String, std::thread::JoinHandle<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let handle = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut received = Vec::new();
            let mut buffer = [0u8; 4096];
            loop {
                let n = stream.read(&mut buffer).unwrap();
                received.extend_from_slice(&buffer[..n]);
                let text = String::from_utf8_lossy(&received).into_owned();
                if let Some(split) = text.find("\r\n\r\n") {
                    let length = text[..split]
                        .lines()
                        .find_map(|l| {
                            l.to_ascii_lowercase()
                                .strip_prefix("content-length:")
                                .map(|v| v.trim().parse::<usize>().unwrap())
                        })
                        .unwrap_or(0);
                    if received.len() >= split + 4 + length {
                        break;
                    }
                }
                if n == 0 {
                    break;
                }
            }
            write!(
                stream,
                "HTTP/1.1 {status} X\r\ncontent-type: {content_type}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{reply}",
                reply.len()
            )
            .unwrap();
            String::from_utf8_lossy(&received).into_owned()
        });
        (format!("http://{address}"), handle)
    }

    #[test]
    fn the_anthropic_request_carries_the_key_only_in_its_header() {
        let (base, server) = serve(
            200,
            r#"{"content": [{"type": "text", "text": "Bonjour "}, {"type": "text", "text": "monde"}]}"#,
        );
        let settings = settings(&format!("{base}/v1/messages"));
        let request = explain("rust", "src/main.rs", "fn main() {}");
        let reply = send(&settings, Some("cle-de-test-pas-un-secret"), &request).unwrap();
        assert_eq!(reply, "Bonjour monde");
        let received = server.join().unwrap();
        let lower = received.to_ascii_lowercase();
        assert!(received.starts_with("POST /v1/messages"));
        assert!(lower.contains("x-api-key: cle-de-test-pas-un-secret"));
        assert!(lower.contains("anthropic-version: 2023-06-01"));
        let json: Value = serde_json::from_str(received.split("\r\n\r\n").nth(1).unwrap()).unwrap();
        assert_eq!(json["model"], "modele-essai");
        assert_eq!(json["messages"][0]["role"], "user");
        assert!(
            json["messages"][0]["content"]
                .as_str()
                .unwrap()
                .contains("fn main() {}")
        );
        assert!(
            !received
                .split("\r\n\r\n")
                .nth(1)
                .unwrap()
                .contains("cle-de-test"),
            "la clé ne doit pas être dans le corps"
        );
    }

    #[test]
    fn the_openai_format_is_used_for_chat_completions_and_the_key_is_optional() {
        let (base, server) = serve(
            200,
            r#"{"choices": [{"message": {"content": "ok local"}}]}"#,
        );
        let settings = settings(&format!("{base}/v1/chat/completions"));
        assert_eq!(style(&settings.endpoint), Style::OpenAi);
        assert_eq!(
            send(&settings, None, &ask("go", "a.go", "?", "package a")).unwrap(),
            "ok local"
        );
        let received = server.join().unwrap();
        assert!(!received.to_ascii_lowercase().contains("authorization:"));
        let json: Value = serde_json::from_str(received.split("\r\n\r\n").nth(1).unwrap()).unwrap();
        assert_eq!(json["messages"][0]["role"], "system");
        assert!(
            json["messages"][1]["content"]
                .as_str()
                .unwrap()
                .contains("Question : ?")
        );
    }

    #[test]
    fn a_streamed_answer_is_delivered_piece_by_piece_for_both_formats() {
        let anthropic = concat!(
            "event: message_start\ndata: {\"type\": \"message_start\"}\n\n",
            "event: content_block_delta\ndata: {\"type\": \"content_block_delta\", \"delta\": {\"type\": \"text_delta\", \"text\": \"Bon\"}}\n\n",
            "event: ping\ndata: {\"type\": \"ping\"}\n\n",
            "event: content_block_delta\ndata: {\"type\": \"content_block_delta\", \"delta\": {\"type\": \"text_delta\", \"text\": \"jour\"}}\n\n",
            "event: message_stop\ndata: {\"type\": \"message_stop\"}\n\n",
        );
        let (base, server) = serve_as(200, "text/event-stream", anthropic);
        let mut pieces = Vec::new();
        let whole = send_stream(
            &settings(&format!("{base}/v1/messages")),
            Some("k"),
            &commit_message("d"),
            &mut |t| pieces.push(t.to_owned()),
        )
        .unwrap();
        let received = server.join().unwrap();
        assert_eq!(
            (whole.as_str(), pieces.as_slice()),
            ("Bonjour", ["Bon".to_owned(), "jour".to_owned()].as_slice())
        );
        assert!(
            received.contains("\"stream\":true"),
            "le flux doit être demandé : {received}"
        );

        let openai = concat!(
            "data: {\"choices\": [{\"delta\": {\"role\": \"assistant\"}}]}\n\n",
            "data: {\"choices\": [{\"delta\": {\"content\": \"Sal\"}}]}\n\n",
            "data: {\"choices\": [{\"delta\": {\"content\": \"ut\"}}]}\n\n",
            "data: [DONE]\n\n",
        );
        let (base, server) = serve_as(200, "text/event-stream; charset=utf-8", openai);
        let mut count = 0;
        let whole = send_stream(
            &settings(&format!("{base}/v1/chat/completions")),
            None,
            &commit_message("d"),
            &mut |_| count += 1,
        )
        .unwrap();
        server.join().unwrap();
        assert_eq!((whole.as_str(), count), ("Salut", 2));
    }

    #[test]
    fn a_server_that_ignores_streaming_still_answers_and_stream_errors_are_reported() {
        let (base, server) = serve(
            200,
            r#"{"content": [{"type": "text", "text": "d'un bloc"}]}"#,
        );
        let mut pieces = Vec::new();
        let whole = send_stream(
            &settings(&format!("{base}/v1/messages")),
            None,
            &commit_message("d"),
            &mut |t| pieces.push(t.to_owned()),
        )
        .unwrap();
        server.join().unwrap();
        assert_eq!((whole.as_str(), pieces.len()), ("d'un bloc", 1));

        let failing = "data: {\"type\": \"error\", \"error\": {\"message\": \"surcharge\"}}\n\n";
        let (base, server) = serve_as(200, "text/event-stream", failing);
        let error = send_stream(
            &settings(&format!("{base}/v1/messages")),
            None,
            &commit_message("d"),
            &mut |_| {},
        )
        .unwrap_err();
        server.join().unwrap();
        assert!(error.contains("surcharge"), "{error}");
    }

    #[test]
    fn provider_errors_are_explained_and_bad_endpoints_never_connect() {
        let (base, server) = serve(401, r#"{"error": {"message": "invalid x-api-key"}}"#);
        let error = send(
            &settings(&format!("{base}/v1/messages")),
            Some("mauvaise"),
            &commit_message("diff"),
        )
        .unwrap_err();
        server.join().unwrap();
        assert!(
            error.contains("clé refusée") && error.contains("invalid x-api-key"),
            "{error}"
        );
        assert!(
            send(
                &settings("http://exemple.org/v1/messages"),
                None,
                &commit_message("d")
            )
            .unwrap_err()
            .contains("HTTP en clair")
        );
        assert!(send(&settings("ftp://x"), None, &commit_message("d")).is_err());
        assert!(validate_endpoint("https://api.anthropic.com/v1/messages").is_ok());
        assert!(validate_endpoint("http://localhost:11434/v1/chat/completions").is_ok());
        assert!(validate_endpoint("http://127.0.0.1:8080/x").is_ok());
        assert_eq!(
            host("https://api.anthropic.com/v1/messages"),
            "api.anthropic.com"
        );
        assert!(is_local("http://localhost:11434/x") && !is_local("https://localhost.evil.com/x"));
    }

    #[test]
    fn secrets_files_are_refused_and_long_code_is_cut_on_a_character() {
        for secret in [
            ".env",
            ".env.local",
            "config/id_rsa",
            "a/server.pem",
            "x.key",
            "credentials.json",
            "app-secrets.yml",
            ".npmrc",
        ] {
            assert!(refuse_path(Path::new(secret)).is_some(), "{secret}");
        }
        for fine in ["src/main.rs", "README.md", "environment.rs", "keyboard.ts"] {
            assert!(refuse_path(Path::new(fine)).is_none(), "{fine}");
        }
        let text = "é".repeat(40_000);
        let (cut, was_cut) = limit(&text, MAX_CODE_BYTES);
        assert!(was_cut && cut.len() <= MAX_CODE_BYTES && cut.chars().all(|c| c == 'é'));
        assert!(
            explain("rust", "a.rs", &text)
                .user
                .contains("le reste du fichier n'est pas envoyé")
        );
        assert!(
            !explain("rust", "a.rs", "court")
                .user
                .contains("n'est pas envoyé")
        );
    }

    #[test]
    fn code_answers_lose_their_fence_and_plain_ones_are_kept() {
        assert_eq!(extract_code("```rust\nfn a() {}\n```"), "fn a() {}");
        assert_eq!(extract_code("```\nx = 1\ny = 2\n```\n"), "x = 1\ny = 2\n");
        assert_eq!(extract_code("fn b() {}\n"), "fn b() {}\n");
        assert_eq!(extract_code("```rust\nsans fin"), "```rust\nsans fin");
    }

    #[test]
    fn the_key_comes_from_the_environment_first() {
        let mut s = settings("https://x.example/v1/messages");
        s.key_env = "KILN_TEST_CLE_PRESENTE".into();
        // SAFETY: variable propre à ce test, lue seulement ici.
        unsafe { std::env::set_var("KILN_TEST_CLE_PRESENTE", "  depuis-l-env  ") };
        assert_eq!(load_key(&s).as_deref(), Some("depuis-l-env"));
        // SAFETY: même variable, propre à ce test.
        unsafe { std::env::remove_var("KILN_TEST_CLE_PRESENTE") };
    }
}

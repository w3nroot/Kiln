//! Les services du projet : les serveurs de développement de Switchboard.
//!
//! La liste (`apps.json`) est partagée avec `rsdev-cli`. Si une autre fenêtre Kiln supervise
//! déjà les process, celle-ci lui envoie ses ordres ; sinon elle supervise elle-même.

use std::{
    path::{Path, PathBuf},
    time::Duration,
};

pub use rsdev_services::{AppDraft as Draft, AppKind as Kind, ConfigFile, Engine};
use rsdev_services::{
    config_error::ConfigError,
    control::{ControlRequest, LogChunk, RuntimeState, SupervisorClient, SupervisorRole},
    validate_draft,
};
pub use uuid::Uuid;

use crate::task::strip_ansi;

const TIMEOUT: Duration = Duration::from_millis(800);
const SHUTDOWN: Duration = Duration::from_secs(3);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Stopped,
    Building,
    Running,
    Failed,
}

impl Status {
    fn parse(label: &str) -> Self {
        match label {
            "building" => Self::Building,
            "running" => Self::Running,
            "failed" => Self::Failed,
            _ => Self::Stopped,
        }
    }
}

#[derive(Debug, Clone)]
pub struct Service {
    pub id: Uuid,
    pub draft: Draft,
    pub status: Status,
    pub error: Option<String>,
    pub active: bool,
    pub healthy: Option<bool>,
    pub cpu: f32,
    pub memory: f64,
}

/// Les lignes nouvelles du journal d'un service.
#[derive(Debug, Clone, Default)]
pub struct Logs {
    pub lines: Vec<String>,
    /// Le numéro à demander la fois suivante.
    pub next: u64,
    /// Les lignes remplacent tout ce qui était affiché.
    pub replace: bool,
}

#[derive(Debug, Clone, Copy)]
pub enum Command {
    Start(Uuid),
    Stop(Uuid),
    Restart(Uuid),
    StartAll,
    StopAll,
    ClearLogs(Uuid),
}

enum Mode {
    Own(Box<Engine>),
    /// Une autre fenêtre supervise : celle-ci est sa cliente.
    Client(SupervisorClient),
}

pub struct Supervisor {
    mode: Mode,
    file: ConfigFile,
}

impl Supervisor {
    /// Peut prendre quelques secondes : un daemon de `rsdev-cli` doit d'abord rendre la main.
    pub fn connect() -> Result<Self, String> {
        let file = ConfigFile::default_location().map_err(|e| e.to_string())?;
        let mode = match SupervisorClient::discover(file.dir()) {
            Some(client) if client.endpoint().role == SupervisorRole::App => Mode::Client(client),
            _ => Mode::Own(Box::new(Engine::supervising(file.clone()))),
        };
        Ok(Self { mode, file })
    }

    /// Sans canal de contrôle, sur le fichier donné (tests).
    pub fn isolated(file: ConfigFile) -> Self {
        Self {
            mode: Mode::Own(Box::new(Engine::with_config_file(file.clone()))),
            file,
        }
    }

    /// Une autre application lance les process.
    pub fn is_client(&self) -> bool {
        matches!(self.mode, Mode::Client(_))
    }

    /// L'état des services, et les lignes de `logs` = (service, depuis).
    pub fn snapshot(&mut self, logs: Option<(Uuid, u64)>) -> Result<(Vec<Service>, Logs), String> {
        match &mut self.mode {
            Mode::Own(engine) => {
                let mut output = Logs::default();
                let services = engine
                    .list_apps(logs)
                    .into_iter()
                    .map(|view| {
                        if logs.is_some_and(|(id, _)| id == view.id) {
                            output = Logs {
                                next: view.logs_base_seq + view.logs.len() as u64,
                                lines: view.logs.iter().map(|l| strip_ansi(l)).collect(),
                                replace: view.logs_replace,
                            };
                        }
                        Service {
                            id: view.id,
                            status: Status::parse(view.status_label),
                            error: view.error,
                            active: view.active,
                            healthy: view.healthy,
                            cpu: view.cpu_percent,
                            memory: view.memory_mb,
                            draft: Draft {
                                name: view.name,
                                working_dir: view.working_dir.into(),
                                kind: view.kind,
                                command: view.command,
                                url: view.url,
                                env_vars: view.env_vars,
                                auto_restart: view.auto_restart,
                                start_order: view.start_order,
                            },
                        }
                    })
                    .collect();
                Ok((services, output))
            }
            Mode::Client(client) => {
                let states: Vec<RuntimeState> = client
                    .request_as(&ControlRequest::Status, TIMEOUT)
                    .map_err(|e| e.to_string())?;
                let list = self.file.load().map_err(|e| e.to_string())?;
                let services = list
                    .apps
                    .iter()
                    .map(|app| {
                        let state = states.iter().find(|s| s.id == app.id);
                        Service {
                            id: app.id,
                            draft: Draft::from_config(app),
                            status: state.map_or(Status::Stopped, |s| Status::parse(&s.status)),
                            error: state.and_then(|s| s.error.clone()),
                            active: state.is_some_and(|s| s.active),
                            healthy: state.and_then(|s| s.healthy),
                            cpu: state.map_or(0.0, |s| s.cpu_percent),
                            memory: state.map_or(0.0, |s| s.memory_mb),
                        }
                    })
                    .collect();
                let mut output = Logs::default();
                if let Some((id, since)) = logs {
                    let chunk: LogChunk = client
                        .request_as(&ControlRequest::Logs { id, since }, TIMEOUT)
                        .map_err(|e| e.to_string())?;
                    output = Logs {
                        next: chunk.next_seq,
                        lines: chunk.lines.iter().map(|l| strip_ansi(l)).collect(),
                        replace: chunk.replaced,
                    };
                }
                Ok((services, output))
            }
        }
    }

    pub fn send(&mut self, command: Command) -> Result<(), String> {
        match &mut self.mode {
            Mode::Own(engine) => {
                match command {
                    Command::Start(id) => {
                        engine.start_app(id);
                    }
                    Command::Stop(id) => {
                        engine.stop_app(id);
                    }
                    Command::Restart(id) => {
                        engine.restart_app(id);
                    }
                    Command::StartAll => {
                        engine.start_all();
                    }
                    Command::StopAll => {
                        engine.stop_all_running();
                    }
                    Command::ClearLogs(id) => engine.clear_logs(id),
                }
                Ok(())
            }
            Mode::Client(client) => {
                let request = match command {
                    Command::Start(id) => ControlRequest::Start { ids: vec![id] },
                    Command::Stop(id) => ControlRequest::Stop { ids: vec![id] },
                    Command::Restart(id) => ControlRequest::Restart { ids: vec![id] },
                    Command::StartAll => ControlRequest::StartAll,
                    Command::StopAll => ControlRequest::StopAll,
                    Command::ClearLogs(id) => ControlRequest::ClearLogs { id },
                };
                client
                    .request(&request, TIMEOUT)
                    .map(drop)
                    .map_err(|e| e.to_string())
            }
        }
    }

    /// Crée le service, ou modifie `editing`. Les erreurs sont en français, une par champ.
    pub fn save(&mut self, editing: Option<Uuid>, mut draft: Draft) -> Result<Uuid, Vec<String>> {
        draft.normalize();
        let list = self.file.load().map_err(|e| vec![e.to_string()])?;
        let report = validate_draft(&draft, &list, editing);
        if !report.is_valid() {
            return Err(report
                .errors
                .iter()
                .map(|issue| explain(issue.field, issue.code, &issue.message))
                .collect());
        }
        match &mut self.mode {
            Mode::Own(engine) => Ok(match editing {
                Some(id) => {
                    engine.update_app(id, draft);
                    id
                }
                None => engine.add_app(draft),
            }),
            Mode::Client(_) => {
                let id = editing.unwrap_or_else(Uuid::new_v4);
                self.file
                    .update(|list| {
                        let config = draft.into_config(id);
                        match editing {
                            Some(id) => list.update(id, |app| *app = config),
                            None => list.add(config),
                        }
                        Ok::<_, ConfigError>(id)
                    })
                    .map_err(|e| vec![e.to_string()])
            }
        }
    }

    pub fn remove(&mut self, id: Uuid) -> Result<(), String> {
        match &mut self.mode {
            Mode::Own(engine) => {
                engine.remove_app(id);
                Ok(())
            }
            Mode::Client(client) => {
                client
                    .request(&ControlRequest::Stop { ids: vec![id] }, TIMEOUT)
                    .map_err(|e| e.to_string())?;
                self.file
                    .update(|list| {
                        list.remove(id);
                        Ok::<_, ConfigError>(())
                    })
                    .map_err(|e| e.to_string())
            }
        }
    }

    /// Tous les services en JSON. `env` emporte les variables, souvent secrètes.
    pub fn export(&self, env: bool) -> Result<String, String> {
        let list = self.file.load().map_err(|e| e.to_string())?;
        let ids: Vec<Uuid> = list.apps.iter().map(|a| a.id).collect();
        list.export_subset(&ids, env)
            .to_json()
            .map_err(|e| e.to_string())
    }

    /// Fusionne par nom ; rend (ajoutés, remplacés).
    pub fn import(&mut self, json: &str) -> Result<(usize, usize), String> {
        let summary = match &mut self.mode {
            Mode::Own(engine) => engine.apply_import(json),
            Mode::Client(_) => {
                let incoming = rsdev_services::AppConfigList::from_json(json).ok();
                match incoming {
                    Some(incoming) => Some(
                        self.file
                            .update(|list| Ok::<_, ConfigError>(list.merge_import(incoming)))
                            .map_err(|e| e.to_string())?,
                    ),
                    None => None,
                }
            }
        };
        let summary = summary.ok_or("Ce fichier n'est pas un export de services")?;
        Ok((summary.to_add.len(), summary.to_replace.len()))
    }

    /// Arrête les process lancés par cette fenêtre ; ceux d'une autre continuent.
    pub fn shutdown(&mut self) {
        if let Mode::Own(engine) = &mut self.mode {
            engine.shutdown(SHUTDOWN);
        }
    }
}

fn explain(field: &str, code: &str, fallback: &str) -> String {
    let field = match field {
        "name" => "Le nom",
        "working_dir" => "Le dossier",
        "command" => "La commande",
        "url" => "L'URL",
        "env_vars" => "Les variables d'environnement",
        "start_order" => "L'ordre de démarrage",
        other => other,
    };
    match code {
        "required" => format!("{field} : valeur obligatoire"),
        "duplicate" => format!("{field} est déjà pris"),
        _ => format!("{field} : {fallback}"),
    }
}

/// Ce que Kiln propose pour ajouter le projet ouvert aux services.
pub fn suggest(root: &Path) -> Draft {
    let name = root
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let has = |file: &str| root.join(file).is_file();
    let (kind, command) = if has("Cargo.toml") {
        (Kind::Cargo, "")
    } else if has("package.json") {
        (Kind::Npm, "start")
    } else if has("pom.xml") {
        (Kind::Maven, "")
    } else if has("go.mod") {
        (Kind::Go, "")
    } else if has("main.py") {
        (Kind::Python, "")
    } else {
        (Kind::Raw, "")
    };
    Draft {
        name,
        working_dir: PathBuf::from(root),
        kind,
        command: command.into(),
        ..Draft::default()
    }
}

#[cfg(test)]
mod tests {
    use std::{thread, time::Instant};

    use super::*;

    #[test]
    fn creates_runs_and_removes_a_service() {
        let dir = tempfile::tempdir().unwrap();
        let mut supervisor = Supervisor::isolated(ConfigFile::in_dir(dir.path()));
        let mut draft = suggest(dir.path());
        draft.command = String::new();
        assert!(supervisor.save(None, draft.clone()).is_err());
        draft.name = "echo".into();
        draft.command = "echo bonjour".into();
        let id = supervisor.save(None, draft.clone()).unwrap();
        assert_eq!(
            supervisor.save(None, draft).unwrap_err(),
            ["Le nom est déjà pris"]
        );

        supervisor.send(Command::Start(id)).unwrap();
        let start = Instant::now();
        let mut lines = Vec::new();
        let mut since = 0;
        while !lines.iter().any(|l: &String| l.contains("bonjour")) {
            assert!(start.elapsed() < Duration::from_secs(30), "{lines:?}");
            thread::sleep(Duration::from_millis(50));
            let (_, logs) = supervisor.snapshot(Some((id, since))).unwrap();
            since = logs.next;
            lines.extend(logs.lines);
        }

        assert!(supervisor.export(false).unwrap().contains("echo bonjour"));
        supervisor.remove(id).unwrap();
        assert!(supervisor.snapshot(None).unwrap().0.is_empty());
    }
}

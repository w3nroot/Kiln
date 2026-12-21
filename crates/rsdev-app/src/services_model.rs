//! L'état des services, unique pour toute l'application : chaque fenêtre en montre le même.

use std::{
    collections::VecDeque,
    sync::{
        Once,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use gpui_kit::*;
use rsdev_core::services::{Command, Service, Status, Supervisor, Uuid};

use crate::tray::Tray;

const POLL: Duration = Duration::from_millis(500);
const MAX_LINES: usize = 5_000;

static INTERRUPTED: AtomicBool = AtomicBool::new(false);

/// Les services ont leur propre groupe de process : `kill` ou Ctrl-C sur Kiln ne les atteint pas.
/// Ces signaux sont donc transformés en une fermeture ordinaire, qui les arrête.
fn catch_signals() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        // Sans gestionnaire, le signal garde son effet par défaut : `running.json` rattrape.
        ctrlc::set_handler(|| INTERRUPTED.store(true, Ordering::SeqCst)).ok();
    });
}

pub enum ServicesEvent {
    /// Un message pour la barre d'état.
    Report(String),
}

pub struct Model {
    pub supervisor: Option<Supervisor>,
    pub connecting: Option<Task<()>>,
    polling: Option<Task<()>>,
    pub services: Vec<Service>,
    /// La sélection et son journal sont communs à toutes les fenêtres.
    pub selected: Option<Uuid>,
    pub lines: VecDeque<SharedString>,
    since: u64,
    /// Change à chaque arrivée de lignes.
    pub log_version: u64,
    pub error: Option<String>,
    /// Les exports de la liste emportent les variables, souvent secrètes.
    pub export_env: bool,
    tray: Tray,
    _quit: Subscription,
}

impl EventEmitter<ServicesEvent> for Model {}

struct Shared(Entity<Model>);

impl Global for Shared {}

/// L'unique état des services, créé à la première demande.
pub fn shared(cx: &mut App) -> Entity<Model> {
    if let Some(shared) = cx.try_global::<Shared>() {
        return shared.0.clone();
    }
    let model = cx.new(Model::new);
    cx.set_global(Shared(model.clone()));
    model
}

/// Prévient hors de la fenêtre qu'un service s'est arrêté sur une erreur.
fn notify_system(name: &str) {
    if cfg!(all(target_os = "macos", not(test))) {
        // Le nom est passé en argument : il n'est jamais interprété comme du script.
        rsdev_core::platform::command("osascript")
            .args(["-e", "on run argv", "-e"])
            .arg("display notification (item 1 of argv) with title \"Kiln\"")
            .args(["-e", "end run"])
            .arg(format!("{name} s'est arrêté sur une erreur"))
            .spawn()
            .ok();
    } else if cfg!(all(target_os = "linux", not(test))) {
        rsdev_core::platform::command("notify-send")
            .arg("Kiln")
            .arg(format!("{name} s'est arrêté sur une erreur"))
            .spawn()
            .ok();
    }
}

impl Model {
    fn new(cx: &mut Context<Self>) -> Self {
        Self {
            supervisor: None,
            connecting: None,
            polling: None,
            services: Vec::new(),
            selected: None,
            lines: VecDeque::new(),
            since: 0,
            log_version: 0,
            error: None,
            export_env: false,
            tray: Tray::default(),
            // Sans cela, les process lancés par Kiln survivraient à sa fermeture.
            _quit: cx.on_app_quit(|this, _| {
                if let Some(supervisor) = &mut this.supervisor {
                    supervisor.shutdown();
                }
                async {}
            }),
        }
    }

    #[cfg(test)]
    pub fn use_supervisor(&mut self, supervisor: Supervisor, cx: &mut Context<Self>) {
        self.supervisor = Some(supervisor);
        self.refresh(cx);
    }

    /// Prend contact avec les services à la première ouverture de la fenêtre seulement : lancer
    /// Kiln ne doit pas reprendre la main sur un daemon Switchboard sans qu'on le demande.
    pub fn open(&mut self, cx: &mut Context<Self>) {
        if self.supervisor.is_some() || self.connecting.is_some() {
            return;
        }
        let connect = cx.background_spawn(async { Supervisor::connect() });
        self.connecting = Some(cx.spawn(async move |this, cx| {
            let result = connect.await;
            this.update(cx, |this, cx| {
                this.connecting = None;
                match result {
                    Ok(supervisor) => {
                        if !supervisor.is_client() {
                            catch_signals();
                        }
                        this.supervisor = Some(supervisor);
                        this.refresh(cx);
                        this.start_polling(cx);
                    }
                    Err(error) => this.error = Some(error),
                }
                cx.notify();
            })
            .ok();
        }));
    }

    fn start_polling(&mut self, cx: &mut Context<Self>) {
        self.polling = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(POLL).await;
                let tick = this.update(cx, |this, cx| {
                    if INTERRUPTED.load(Ordering::SeqCst) {
                        cx.quit();
                    }
                    for command in this.tray.commands() {
                        this.send(command, cx);
                    }
                    this.refresh(cx);
                });
                if tick.is_err() {
                    break;
                }
            }
        }));
    }

    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        let Some(supervisor) = &mut self.supervisor else {
            return;
        };
        let logs = self.selected.map(|id| (id, self.since));
        match supervisor.snapshot(logs) {
            Ok((services, logs)) => {
                for service in &services {
                    let failed_now = service.status == Status::Failed
                        && self
                            .services
                            .iter()
                            .any(|s| s.id == service.id && s.status != Status::Failed);
                    if failed_now {
                        notify_system(&service.draft.name);
                        cx.emit(ServicesEvent::Report(format!(
                            "{} s'est arrêté sur une erreur",
                            service.draft.name
                        )));
                    }
                }
                self.tray.update(&services);
                self.services = services;
                self.error = None;
                if logs.replace {
                    self.lines.clear();
                }
                let grew = !logs.lines.is_empty();
                self.lines
                    .extend(logs.lines.into_iter().map(SharedString::from));
                while self.lines.len() > MAX_LINES {
                    self.lines.pop_front();
                }
                if self.selected.is_some() {
                    self.since = logs.next;
                }
                if grew {
                    self.log_version += 1;
                }
                if self
                    .selected
                    .is_none_or(|id| !self.services.iter().any(|s| s.id == id))
                    && let Some(first) = self.services.first()
                {
                    let id = first.id;
                    self.select(id, cx);
                }
            }
            Err(error) => {
                // La fenêtre Switchboard a pu être fermée : on reprendra contact.
                self.error = Some(error);
                if self.supervisor.as_ref().is_some_and(Supervisor::is_client) {
                    self.supervisor = None;
                    self.polling = None;
                    self.open(cx);
                }
            }
        }
        cx.notify();
    }

    pub fn select(&mut self, id: Uuid, cx: &mut Context<Self>) {
        self.selected = Some(id);
        self.lines.clear();
        self.since = 0;
        cx.notify();
    }

    pub fn send(&mut self, command: Command, cx: &mut Context<Self>) {
        if let Some(supervisor) = &mut self.supervisor
            && let Err(error) = supervisor.send(command)
        {
            cx.emit(ServicesEvent::Report(error));
        }
        if matches!(command, Command::ClearLogs(_)) {
            self.lines.clear();
        }
        self.refresh(cx);
    }
}

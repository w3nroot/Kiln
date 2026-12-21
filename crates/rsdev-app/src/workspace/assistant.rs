//! L'assistant de code : expliquer, interroger, modifier la sélection, proposer un message de commit (voir
//! `rsdev_core::assistant`). Rien ne part sans point d'accès configuré, sans clé et sans l'accord de l'utilisateur pour ce
//! point d'accès.

use rsdev_core::assistant as core;

use super::gitmore::{GitAsk, GitChoice};
use super::*;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Job {
    Explain,
    Ask(String),
    Edit(String),
    Commit,
}

const ENDPOINT: &str = "endpoint";
const MODEL: &str = "model";
const KEY_ENV: &str = "keyenv";
const SAVE_KEY: &str = "savekey";
const FORGET_KEY: &str = "forgetkey";
const REVOKE: &str = "revoke";

impl Workspace {
    pub(super) fn assistant_ask_text(
        &mut self,
        edit: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.tabs.is_empty() {
            return self.report("Ouvrez d'abord un fichier", cx);
        }
        let (ask, placeholder) = if edit {
            (
                GitAsk::AssistantEdit,
                "Que faut-il changer dans la sélection (ou le fichier) ?",
            )
        } else {
            (
                GitAsk::AssistantAsk,
                "Votre question sur la sélection (ou le fichier)",
            )
        };
        self.ask_text(ask, placeholder, String::new(), window, cx);
    }

    /// Vérifie le point d'accès, la clé et l'accord, puis lance (ou demande l'accord d'abord).
    pub(super) fn assistant_start(
        &mut self,
        job: Job,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let settings = self.state.assistant.clone();
        if let Err(error) = core::validate_endpoint(&settings.endpoint) {
            return self.report(format!("Assistant : {error} (« Assistant : régler… »)"), cx);
        }
        if core::load_key(&settings).is_none() && !core::is_local(&settings.endpoint) {
            return self.report(
                format!(
                    "Assistant : pas de clé. Définissez {} ou utilisez « Assistant : régler… » → Enregistrer la clé",
                    settings.key_env
                ),
                cx,
            );
        }
        if !settings.consented.contains(&settings.endpoint) {
            let host = core::host(&settings.endpoint);
            self.assistant_job = Some(job);
            return self.choose_from(
                GitChoice::AssistantConsent,
                "Envoyer du code à ce serveur ?",
                vec![
                    (
                        "oui".into(),
                        format!("Oui, envoyer à {host}"),
                        "sélection, fichier ou changements indexés, à chaque demande".into(),
                    ),
                    ("non".into(), "Non, annuler".into(), String::new()),
                ],
                "",
                window,
                cx,
            );
        }
        self.assistant_run(job, window, cx);
    }

    pub(super) fn assistant_consent(
        &mut self,
        answer: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(job) = self.assistant_job.take() else {
            return;
        };
        if answer != "oui" {
            return self.report("Assistant : rien n'a été envoyé", cx);
        }
        let endpoint = self.state.assistant.endpoint.clone();
        if !self.state.assistant.consented.contains(&endpoint) {
            self.state.assistant.consented.push(endpoint);
        }
        self.persist(cx);
        self.assistant_run(job, window, cx);
    }

    fn assistant_run(&mut self, job: Job, window: &mut Window, cx: &mut Context<Self>) {
        let settings = self.state.assistant.clone();
        let key = core::load_key(&settings);
        let host = core::host(&settings.endpoint);
        let (request, target) = match &job {
            Job::Commit => {
                let Some(root) = self.root.clone() else {
                    return self.report("Ouvrez un dossier d'abord", cx);
                };
                self.report(
                    format!("Assistant : message de commit demandé à {host}…"),
                    cx,
                );
                cx.spawn_in(window, async move |this, cx| {
                    let result = cx
                        .background_spawn(async move {
                            let diff = core::staged_diff(&root)?;
                            core::send(&settings, key.as_deref(), &core::commit_message(&diff))
                        })
                        .await;
                    this.update_in(cx, |this, window, cx| {
                        this.assistant_done(Job::Commit, None, result, window, cx)
                    })
                    .ok();
                })
                .detach();
                return;
            }
            _ => {
                let Some(tab) = self.tabs.get(self.active) else {
                    return self.report("Ouvrez d'abord un fichier", cx);
                };
                let path = tab.document.path().to_path_buf();
                if let Some(reason) = core::refuse_path(&path) {
                    return self.report(format!("Assistant : {reason}"), cx);
                }
                let (text, range) = {
                    let state = tab.editor.read(cx);
                    (state.text().to_string(), state.selected_range())
                };
                let code = text
                    .get(range.clone())
                    .filter(|s| !s.is_empty())
                    .unwrap_or(&text);
                let language = rsdev_core::language::language_for(&path);
                let name = self
                    .root
                    .as_deref()
                    .and_then(|r| path.strip_prefix(r).ok())
                    .unwrap_or(&path)
                    .display()
                    .to_string();
                let request = match &job {
                    Job::Explain => core::explain(language, &name, code),
                    Job::Ask(question) => core::ask(language, &name, question, code),
                    Job::Edit(instruction) => core::edit(language, &name, instruction, code),
                    Job::Commit => unreachable!(),
                };
                (request, Some((path, range, text.clone())))
            }
        };
        self.report(format!("Assistant : demande envoyée à {host}…"), cx);
        // Une explication ou une réponse s'affiche au fil de l'eau ; une modification n'a de sens qu'entière.
        let streamed = matches!(job, Job::Explain | Job::Ask(_));
        let partial = std::sync::Arc::new(std::sync::Mutex::new(String::new()));
        let finished = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        if streamed {
            let (partial, finished) = (partial.clone(), finished.clone());
            cx.spawn_in(window, async move |this, cx| {
                let mut shown = 0;
                while !finished.load(std::sync::atomic::Ordering::Relaxed) {
                    cx.background_executor()
                        .timer(std::time::Duration::from_millis(120))
                        .await;
                    let text = partial.lock().map(|t| t.clone()).unwrap_or_default();
                    if text.len() != shown && !finished.load(std::sync::atomic::Ordering::Relaxed) {
                        shown = text.len();
                        let alive = this
                            .update(cx, |this, cx| {
                                this.show_assistant("Assistant — réponse en cours…", &text, cx)
                            })
                            .is_ok();
                        if !alive {
                            break;
                        }
                    }
                }
            })
            .detach();
        }
        cx.spawn_in(window, async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    let result = if streamed {
                        let partial = partial.clone();
                        core::send_stream(&settings, key.as_deref(), &request, &mut |piece| {
                            if let Ok(mut text) = partial.lock() {
                                text.push_str(piece);
                            }
                        })
                    } else {
                        core::send(&settings, key.as_deref(), &request)
                    };
                    finished.store(true, std::sync::atomic::Ordering::Relaxed);
                    result
                })
                .await;
            this.update_in(cx, |this, window, cx| {
                this.assistant_done(job, target, result, window, cx)
            })
            .ok();
        })
        .detach();
    }

    fn assistant_done(
        &mut self,
        job: Job,
        target: Option<(PathBuf, std::ops::Range<usize>, String)>,
        result: Result<String, String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let reply = match result {
            Ok(reply) => reply,
            Err(error) => return self.report(format!("Assistant : {error}"), cx),
        };
        match (&job, target) {
            (Job::Edit(_), Some((path, range, before))) => {
                let code = core::extract_code(&reply);
                let same = self.tabs.get(self.active).is_some_and(|tab| {
                    tab.document.path() == path && *tab.editor.read(cx).text() == *before
                });
                if !same {
                    self.show_assistant("Assistant — le fichier a changé pendant la demande, proposition non appliquée", &code, cx);
                    return;
                }
                let editor = self.tabs[self.active].editor.clone();
                editor.update(cx, |editor, cx| {
                    if range.is_empty() {
                        editor.set_selected_range(0..editor.text().len(), cx);
                    }
                    editor.replace(code, window, cx);
                });
                self.report("Assistant : modification appliquée (⌘Z pour annuler)", cx);
            }
            (Job::Commit, _) => {
                cx.write_to_clipboard(ClipboardItem::new_string(reply.trim().to_owned()));
                self.show_assistant(
                    "Assistant — message de commit (copié dans le presse-papiers)",
                    &reply,
                    cx,
                );
            }
            _ => self.show_assistant("Assistant", &reply, cx),
        }
    }

    fn show_assistant(&mut self, title: &str, text: &str, cx: &mut Context<Self>) {
        self.panel = Some(Panel::Output);
        self.runner
            .update(cx, |runner, cx| runner.show(title, text, cx));
        cx.notify();
    }

    // — Réglages —

    pub(super) fn assistant_setup(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let settings = self.state.assistant.clone();
        let key_state = if std::env::var(&settings.key_env).is_ok_and(|k| !k.trim().is_empty()) {
            format!("clé : variable {}", settings.key_env)
        } else if core::key_file().is_some_and(|f| f.is_file()) {
            "clé : fichier enregistré".to_owned()
        } else {
            "aucune clé".to_owned()
        };
        let mut items = vec![
            (ENDPOINT.to_owned(), format!("Point d'accès : {}", settings.endpoint), "https://… (Anthropic /v1/messages, ou /chat/completions pour le format OpenAI et les modèles locaux)".to_owned()),
            (MODEL.to_owned(), format!("Modèle : {}", settings.model), String::new()),
            (KEY_ENV.to_owned(), format!("Variable de la clé : {}", settings.key_env), key_state),
            (SAVE_KEY.to_owned(), "Enregistrer la clé…".to_owned(), "dans un fichier lisible par vous seul ; la saisie est visible à l'écran".to_owned()),
        ];
        if core::key_file().is_some_and(|f| f.is_file()) {
            items.push((
                FORGET_KEY.to_owned(),
                "Oublier la clé enregistrée".to_owned(),
                String::new(),
            ));
        }
        if settings.consented.contains(&settings.endpoint) {
            items.push((
                REVOKE.to_owned(),
                format!(
                    "Retirer l'accord d'envoi pour {}",
                    core::host(&settings.endpoint)
                ),
                "il sera redemandé à la prochaine demande".to_owned(),
            ));
        }
        self.choose_from(
            GitChoice::AssistantSetup,
            "Assistant de code",
            items,
            "",
            window,
            cx,
        );
    }

    pub(super) fn assistant_setup_chosen(
        &mut self,
        key: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let settings = self.state.assistant.clone();
        match key {
            ENDPOINT => self.ask_text(
                GitAsk::AssistantEndpoint,
                "Point d'accès (https://…)",
                settings.endpoint,
                window,
                cx,
            ),
            MODEL => self.ask_text(
                GitAsk::AssistantModel,
                "Nom du modèle",
                settings.model,
                window,
                cx,
            ),
            KEY_ENV => self.ask_text(
                GitAsk::AssistantKeyEnv,
                "Variable d'environnement de la clé",
                settings.key_env,
                window,
                cx,
            ),
            SAVE_KEY => self.ask_text(
                GitAsk::AssistantKey,
                "Collez votre clé (visible pendant la saisie)",
                String::new(),
                window,
                cx,
            ),
            FORGET_KEY => {
                let done = core::forget_key();
                self.report(
                    if done {
                        "Assistant : clé oubliée"
                    } else {
                        "Assistant : aucune clé enregistrée"
                    },
                    cx,
                );
            }
            REVOKE => {
                self.state
                    .assistant
                    .consented
                    .retain(|e| *e != settings.endpoint);
                self.persist(cx);
                self.report("Assistant : accord retiré", cx);
            }
            _ => {}
        }
    }

    pub(super) fn assistant_setting_typed(
        &mut self,
        ask: &GitAsk,
        text: &str,
        cx: &mut Context<Self>,
    ) {
        let text = text.trim();
        match ask {
            GitAsk::AssistantEndpoint => match core::validate_endpoint(text) {
                Ok(()) => self.state.assistant.endpoint = text.to_owned(),
                Err(error) => return self.report(format!("Assistant : {error}"), cx),
            },
            GitAsk::AssistantModel if !text.is_empty() => {
                self.state.assistant.model = text.to_owned()
            }
            GitAsk::AssistantKeyEnv if !text.is_empty() => {
                self.state.assistant.key_env = text.to_owned()
            }
            GitAsk::AssistantKey if !text.is_empty() => {
                return match core::save_key(text) {
                    Ok(()) => self.report("Assistant : clé enregistrée", cx),
                    Err(error) => {
                        self.report(format!("Assistant : clé non enregistrée : {error}"), cx)
                    }
                };
            }
            _ => return,
        }
        self.persist(cx);
        self.report("Assistant : réglage enregistré", cx);
    }
}

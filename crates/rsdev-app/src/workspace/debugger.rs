//! Le débogueur : points d'arrêt, pas à pas, pile d'appels et variables.

use crate::appearance::icon;
use gpui_kit::component::Disableable as _;
use lsp_types::{Diagnostic, DiagnosticSeverity, Range};
use rsdev_core::debug::{self, Event, Session};
use serde_json::Value;

use super::*;

/// Au-delà, le début de la sortie du programme est oublié.
const MAX_OUTPUT: usize = 100_000;

struct Frame {
    id: i64,
    name: String,
    path: Option<PathBuf>,
    /// À partir de 0.
    line: u32,
}

struct Variable {
    depth: usize,
    name: String,
    value: String,
    /// Non nul s'il a des champs à montrer.
    reference: i64,
    expanded: bool,
}

#[derive(Default)]
pub(super) struct Debugger {
    session: Option<Arc<Session>>,
    /// Le fil arrêté ; `None` quand le programme tourne.
    thread: Option<i64>,
    frames: Vec<Frame>,
    frame: usize,
    variables: Vec<Variable>,
    /// Les valeurs des expressions suivies, dans la ligne de pile choisie.
    watched: Vec<String>,
    output: String,
    state: SharedString,
    /// Change à chaque reprise : les réponses d'un arrêt précédent sont ignorées.
    epoch: u64,
    task: Option<Task<()>>,
}

impl Debugger {
    fn resumed(&mut self) {
        self.epoch += 1;
        self.thread = None;
        self.frames.clear();
        self.variables.clear();
        self.watched.clear();
    }

    fn print(&mut self, text: &str) {
        self.output.push_str(text);
        if self.output.len() > MAX_OUTPUT {
            let mut cut = self.output.len() - MAX_OUTPUT;
            while !self.output.is_char_boundary(cut) {
                cut += 1;
            }
            self.output.drain(..cut);
        }
    }
}

/// Les lignes à pastille rouge dans la marge d'un onglet, relues à chaque image par l'éditeur.
#[derive(Default)]
pub(super) struct BreakpointGutter {
    rows: std::cell::RefCell<std::collections::BTreeSet<usize>>,
}

impl BreakpointGutter {
    pub(super) fn set(&self, lines: impl IntoIterator<Item = u32>) {
        *self.rows.borrow_mut() = lines.into_iter().map(|l| l as usize).collect();
    }
}

impl gpui_kit::component::input::LineDecorationProvider for BreakpointGutter {
    fn line_decorations(
        &self,
        rows: std::ops::Range<usize>,
        cx: &App,
    ) -> Vec<gpui_kit::component::input::LineDecoration> {
        let color = cx.theme().danger;
        self.rows
            .borrow()
            .range(rows)
            .map(|&row| {
                gpui_kit::component::input::LineDecoration::new(row)
                    .with_gutter_icon("icons/circle-dot.svg", color)
            })
            .collect()
    }

    fn has_gutter_icons(&self) -> bool {
        true
    }
}

impl Workspace {
    /// Les points d'arrêt à condition d'un fichier, à souligner : leur message dit la condition au survol.
    pub(super) fn breakpoint_marks(&self, path: &Path, text: &str) -> Vec<Diagnostic> {
        let Some(lines) = self.breakpoints.get(path) else {
            return Vec::new();
        };
        lines
            .iter()
            .filter(|&&line| self.condition(path, line).is_some())
            .map(|&line| {
                let condition = self.condition(path, line);
                let width = text
                    .lines()
                    .nth(line as usize)
                    .map_or(0, |l| l.chars().count() as u32);
                Diagnostic {
                    range: Range::new(Position::new(line, 0), Position::new(line, width)),
                    severity: Some(DiagnosticSeverity::INFORMATION),
                    message: match condition {
                        Some(condition) => format!("◆ Point d'arrêt si {condition}"),
                        None => "● Point d'arrêt".into(),
                    },
                    ..Diagnostic::default()
                }
            })
            .collect()
    }

    pub(crate) fn toggle_breakpoint(&mut self, cx: &mut Context<Self>) {
        let Some(tab) = self.tabs.get(self.active) else {
            return;
        };
        let line = tab.editor.read(cx).cursor_position().line;
        self.toggle_breakpoint_at(line, cx);
    }

    /// Pose ou retire le point d'arrêt d'une ligne du fichier actif : ⌘F8 sur le curseur, ou un clic dans la marge.
    pub(super) fn toggle_breakpoint_at(&mut self, line: u32, cx: &mut Context<Self>) {
        let Some(tab) = self.tabs.get(self.active) else {
            return;
        };
        let path = tab.document.path().to_path_buf();
        let lines = self.breakpoints.entry(path.clone()).or_default();
        let added = lines.insert(line);
        if !added {
            lines.remove(&line);
            if let Some(conditions) = self.conditions.get_mut(&path) {
                conditions.remove(&line);
            }
        }
        self.apply_diagnostics(self.active, cx);
        self.send_breakpoints(&path);
        let verb = if added { "ajouté" } else { "retiré" };
        self.report(format!("Point d'arrêt {verb} ligne {}", line + 1), cx);
        self.persist(cx);
    }

    fn condition(&self, path: &Path, line: u32) -> Option<&String> {
        self.conditions.get(path)?.get(&line)
    }

    /// Demande la condition du point d'arrêt de la ligne courante, qu'elle crée au besoin.
    pub(super) fn ask_condition(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.tabs.get(self.active) else {
            return;
        };
        let line = tab.editor.read(cx).cursor_position().line;
        let current = self
            .condition(tab.document.path(), line)
            .cloned()
            .unwrap_or_default();
        self.show_palette(Palette::path, (Mode::Condition, current), window, cx);
    }

    /// Une condition vide rend le point d'arrêt inconditionnel.
    pub(super) fn set_condition(&mut self, condition: String, cx: &mut Context<Self>) {
        let Some(tab) = self.tabs.get(self.active) else {
            return;
        };
        let path = tab.document.path().to_path_buf();
        let line = tab.editor.read(cx).cursor_position().line;
        self.breakpoints
            .entry(path.clone())
            .or_default()
            .insert(line);
        let conditions = self.conditions.entry(path.clone()).or_default();
        if condition.is_empty() {
            conditions.remove(&line);
        } else {
            conditions.insert(line, condition);
        }
        self.apply_diagnostics(self.active, cx);
        self.send_breakpoints(&path);
        self.persist(cx);
        cx.notify();
    }

    pub(super) fn add_watch(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let expression = self.watch.read(cx).value().trim().to_owned();
        if expression.is_empty() {
            return;
        }
        self.watch
            .update(cx, |input, cx| input.set_value("", window, cx));
        self.watches.push(expression);
        self.evaluate(self.watches.len() - 1, window, cx);
        cx.notify();
    }

    fn evaluate(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let frame = self.debugger.frames.get(self.debugger.frame);
        let (Some(frame), Some(session)) = (frame, &self.debugger.session) else {
            return;
        };
        let answer = session.request(
            "evaluate",
            json!({"expression": self.watches[ix], "frameId": frame.id, "context": "watch"}),
        );
        let epoch = self.debugger.epoch;
        cx.spawn_in(window, async move |this, cx| {
            // Une expression fausse se lit à sa place, pas en barre d'état.
            let value = match answer.await {
                Ok(Ok(body)) => body["result"].as_str().unwrap_or_default().to_owned(),
                Ok(Err(error)) => error,
                Err(_) => return,
            };
            this.update(cx, |this, cx| {
                if this.debugger.epoch == epoch && ix < this.watches.len() {
                    let watched = &mut this.debugger.watched;
                    watched.resize(watched.len().max(ix + 1), String::new());
                    watched[ix] = value;
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    pub(super) fn send_breakpoints(&self, path: &Path) {
        let Some(session) = &self.debugger.session else {
            return;
        };
        let lines: Vec<Value> = self
            .breakpoints
            .get(path)
            .into_iter()
            .flatten()
            .map(|&line| match self.condition(path, line) {
                Some(condition) => json!({"line": line + 1, "condition": condition}),
                None => json!({"line": line + 1}),
            })
            .collect();
        drop(session.request(
            "setBreakpoints",
            json!({"source": {"path": path}, "breakpoints": lines}),
        ));
    }

    /// Compile puis lance le programme sous le débogueur.
    pub(crate) fn start_debugging(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.debugger.session.is_some() {
            return self.report("Un débogage est déjà en cours", cx);
        }
        let Some(root) = self.root.clone() else {
            return self.report("Ouvrez d'abord un projet", cx);
        };
        // Rust par `lldb-dap` ; sinon Node, Python, Java ou Go, pour le fichier ouvert ou le point d'entrée du projet.
        let active = self.active_path();
        // Un fichier Rust ouvert vise son projet Cargo, où qu'il soit sous la racine.
        let cargo = rsdev_core::task::cargo_project(&root, active.as_deref());
        let rust_file = active
            .as_ref()
            .is_some_and(|p| p.extension().is_some_and(|e| e == "rs"));
        let script = if (rust_file && cargo.is_some()) || root.join("Cargo.toml").is_file() {
            None
        } else {
            match debug::detect(&root, active.as_deref()) {
                Some(found) => Some(found),
                None if cargo.is_some() => None,
                None => {
                    return self.report(
                        "Le débogueur demande un projet Cargo, ou un fichier Node, Python, Java ou Go",
                        cx,
                    );
                }
            }
        };
        // Chaque programme se compile et se débogue dans le dossier de son projet.
        let root = match (&script, cargo) {
            (Some((target, entry)), _) => debug::working_dir(&root, *target, entry),
            (None, Some(dir)) => dir,
            (None, None) => root,
        };
        if !self.save_all(cx) {
            return;
        }
        let epoch = self.debugger.epoch + 1;
        self.debugger = Debugger {
            state: "Compilation…".into(),
            epoch,
            ..Debugger::default()
        };
        self.panel = Some(Panel::Debug);
        cx.notify();
        let directory = root.clone();
        let prepare = cx.background_spawn(async move {
            if let Some((target, entry)) = script {
                let (program, args) = match target {
                    debug::Target::Python => {
                        let (python, adapter) = debug::python_adapter(&directory)?;
                        (python, vec![adapter])
                    }
                    debug::Target::Node => {
                        let (node, adapter) = debug::node_adapter()?;
                        (node, vec![adapter])
                    }
                    debug::Target::Java => {
                        let (python, adapter) = debug::java_adapter()?;
                        (python, vec![adapter])
                    }
                    debug::Target::Go => {
                        let dlv = rsdev_core::lsp::find_program("dlv").ok_or("dlv introuvable")?;
                        rsdev_core::lsp::find_program("go").ok_or("go introuvable")?;
                        (dlv, Vec::new())
                    }
                };
                return Ok::<_, String>((program, args, entry, Vec::new(), target.id()));
            }
            let adapter = debug::find_adapter().ok_or("lldb-dap introuvable")?;
            let program = debug::build(&directory)?;
            let mut commands = debug::rust_commands(&directory);
            // « Entrer » s'arrête dans le code du projet, pas dans la bibliothèque standard.
            commands.push(
                "settings set target.process.thread.step-avoid-regexp ^<?(std|core|alloc)::".into(),
            );
            Ok((adapter, Vec::new(), program, commands, "lldb-dap"))
        });
        self.debugger.task = Some(cx.spawn_in(window, async move |this, cx| {
            let prepared = prepare
                .await
                .and_then(|(adapter, args, program, commands, id)| {
                    let args: Vec<&Path> = args.iter().map(PathBuf::as_path).collect();
                    let (session, events) = if id == "go" {
                        Session::spawn_dlv(&adapter, &root)
                    } else {
                        Session::spawn_with(&adapter, &args, &root)
                    }
                    .map_err(|e| format!("{id} : {e}"))?;
                    Ok((session, events, program, commands, id))
                });
            let (session, mut events, program, commands, adapter_id) = match prepared {
                Ok(prepared) => prepared,
                Err(error) => {
                    this.update(cx, |this, cx| {
                        this.debugger.print(&error);
                        this.debugger.state = "Échec du lancement".into();
                        cx.notify();
                    })
                    .ok();
                    return;
                }
            };
            let initialize = session.request(
                "initialize",
                json!({"adapterID": adapter_id, "linesStartAt1": true,
                    "columnsStartAt1": true, "pathFormat": "path"}),
            );
            if this
                .update(cx, |this, cx| {
                    this.debugger.session = Some(session.clone());
                    this.debugger.state = "Lancement…".into();
                    cx.notify();
                })
                .is_err()
                || initialize.await.is_err()
            {
                return;
            }
            // La réponse n'arrive qu'une fois les points d'arrêt posés : ne pas l'attendre ici.
            let launch = session.request(
                "launch",
                match adapter_id {
                    "go" => json!({"mode": "debug", "program": program, "cwd": root,
                    "output": std::env::temp_dir().join("kiln-go-debug")}),
                    _ => json!({"program": program, "cwd": root, "initCommands": commands}),
                },
            );
            let report = this.clone();
            cx.spawn(async move |cx| {
                if let Ok(Err(error)) = launch.await {
                    report
                        .update(cx, |this, cx| {
                            this.debugger.print(&error);
                            this.end_debugging("Échec du lancement", cx);
                        })
                        .ok();
                }
            })
            .detach();
            while let Some(event) = events.next().await {
                let done = event == Event::Closed;
                if this
                    .update_in(cx, |this, window, cx| {
                        this.on_debug_event(event, window, cx)
                    })
                    .is_err()
                    || done
                {
                    break;
                }
            }
        }));
    }

    fn on_debug_event(&mut self, event: Event, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            Event::Initialized => {
                for path in self.breakpoints.keys() {
                    self.send_breakpoints(path);
                }
                if let Some(session) = &self.debugger.session {
                    drop(session.request("configurationDone", json!({})));
                }
                self.debugger.state = "En cours".into();
            }
            Event::Stopped { thread, reason } => {
                self.debugger.resumed();
                self.debugger.thread = Some(thread);
                self.debugger.state = format!("Arrêté ({reason})").into();
                self.ask_debugger(
                    "stackTrace",
                    json!({"threadId": thread, "levels": 50}),
                    window,
                    cx,
                    |this, body, window, cx| {
                        let frames = body["stackFrames"].as_array().into_iter().flatten();
                        this.debugger.frames = frames
                            .filter_map(|f| {
                                Some(Frame {
                                    id: f["id"].as_i64()?,
                                    name: f["name"].as_str()?.to_owned(),
                                    path: f["source"]["path"].as_str().map(PathBuf::from),
                                    line: f["line"].as_u64()?.saturating_sub(1) as u32,
                                })
                            })
                            .collect();
                        this.select_frame(0, window, cx);
                    },
                );
            }
            Event::Continued => {
                self.debugger.resumed();
                self.debugger.state = "En cours".into();
            }
            Event::Output(text) => self.debugger.print(&text),
            Event::Exited(code) => {
                self.debugger
                    .print(&format!("\nTerminé avec le code {code}\n"));
            }
            Event::Closed => self.end_debugging("Terminé", cx),
        }
        cx.notify();
    }

    /// Envoie une demande et traite la réponse si le programme n'a pas repris entre-temps.
    fn ask_debugger(
        &mut self,
        command: &str,
        arguments: Value,
        window: &mut Window,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, Value, &mut Window, &mut Context<Self>) + 'static,
    ) {
        let Some(session) = &self.debugger.session else {
            return;
        };
        let answer = session.request(command, arguments);
        let epoch = self.debugger.epoch;
        cx.spawn_in(window, async move |this, cx| {
            let answer = answer.await;
            this.update_in(cx, |this, window, cx| {
                if this.debugger.epoch != epoch {
                    return;
                }
                match answer {
                    Ok(Ok(body)) => then(this, body, window, cx),
                    Ok(Err(error)) => this.report(format!("lldb : {error}"), cx),
                    Err(_) => {}
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Montre une ligne de la pile : son code et ses variables locales.
    fn select_frame(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(frame) = self.debugger.frames.get(ix) else {
            return;
        };
        let (id, path, line) = (frame.id, frame.path.clone(), frame.line);
        self.debugger.frame = ix;
        self.debugger.variables.clear();
        self.debugger.watched.clear();
        for watch in 0..self.watches.len() {
            self.evaluate(watch, window, cx);
        }
        if let Some(path) = path.filter(|p| p.is_file()) {
            self.open_at(path, Some((line, 0)), window, cx);
        }
        self.ask_debugger(
            "scopes",
            json!({"frameId": id}),
            window,
            cx,
            |this, body, window, cx| {
                // La première portée est celle des variables locales.
                if let Some(reference) = body["scopes"][0]["variablesReference"].as_i64() {
                    this.load_variables(reference, 0, 0, window, cx);
                }
            },
        );
    }

    fn load_variables(
        &mut self,
        reference: i64,
        at: usize,
        depth: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.ask_debugger(
            "variables",
            json!({"variablesReference": reference}),
            window,
            cx,
            move |this, body, _, _| {
                let found = body["variables"].as_array().into_iter().flatten().take(200);
                let variables: Vec<_> = found
                    .map(|v| Variable {
                        depth,
                        name: v["name"].as_str().unwrap_or_default().to_owned(),
                        value: v["value"].as_str().unwrap_or_default().to_owned(),
                        reference: v["variablesReference"].as_i64().unwrap_or_default(),
                        expanded: false,
                    })
                    .collect();
                let at = at.min(this.debugger.variables.len());
                this.debugger.variables.splice(at..at, variables);
            },
        );
    }

    fn toggle_variable(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(variable) = self.debugger.variables.get_mut(ix) else {
            return;
        };
        let (reference, depth) = (variable.reference, variable.depth);
        if reference == 0 {
            return;
        }
        variable.expanded = !variable.expanded;
        if variable.expanded {
            return self.load_variables(reference, ix + 1, depth + 1, window, cx);
        }
        let children = self.debugger.variables[ix + 1..]
            .iter()
            .take_while(|v| v.depth > depth)
            .count();
        self.debugger.variables.drain(ix + 1..ix + 1 + children);
        cx.notify();
    }

    /// Reprend le programme : `continue`, `next`, `stepIn` ou `stepOut`.
    pub(crate) fn resume(&mut self, command: &str, cx: &mut Context<Self>) {
        let (Some(session), Some(thread)) = (&self.debugger.session, self.debugger.thread) else {
            return;
        };
        drop(session.request(command, json!({"threadId": thread})));
        self.debugger.resumed();
        self.debugger.state = "En cours".into();
        cx.notify();
    }

    pub(crate) fn stop_debugging(&mut self, cx: &mut Context<Self>) {
        let Some(session) = self.debugger.session.clone() else {
            // Encore en compilation : abandonner la tâche suffit.
            if self.debugger.task.take().is_some() {
                self.end_debugging("Arrêté", cx);
            }
            return;
        };
        let answer = session.request("disconnect", json!({"terminateDebuggee": true}));
        // Garder la session le temps que l'adaptateur termine le programme.
        cx.background_spawn(async move {
            answer.await.ok();
            drop(session);
        })
        .detach();
        self.end_debugging("Arrêté", cx);
    }

    fn end_debugging(&mut self, state: &'static str, cx: &mut Context<Self>) {
        self.debugger.session = None;
        self.debugger.resumed();
        self.debugger.state = state.into();
        cx.notify();
    }

    pub(super) fn render_debugger(&self, cx: &mut Context<Self>) -> AnyElement {
        let debugger = &self.debugger;
        let stopped = debugger.thread.is_some();
        let button = |id: &'static str, glyph: &'static str, label: &'static str, enabled: bool| {
            Button::new(id)
                .icon(icon(glyph))
                .label(label)
                .xsmall()
                .ghost()
                .disabled(!enabled)
        };
        let step = |id, glyph, label, command: &'static str, cx: &mut Context<Self>| {
            button(id, glyph, label, stopped)
                .on_click(cx.listener(move |this, _, _, cx| this.resume(command, cx)))
        };
        let border = cx.theme().border;
        let separator = move || div().w(px(1.)).h(px(16.)).mx_1().bg(border);
        let toolbar = h_flex()
            .flex_shrink_0()
            .px_2()
            .py_1()
            .gap_1()
            .items_center()
            .border_b_1()
            .border_color(cx.theme().border)
            .child(
                Button::new("debug-start")
                    .icon(icon("bug-play"))
                    .label("Déboguer")
                    .xsmall()
                    .when(debugger.session.is_none(), |b| b.primary())
                    .disabled(debugger.session.is_some())
                    .on_click(cx.listener(|this, _, window, cx| this.start_debugging(window, cx))),
            )
            .child(separator())
            .child(step(
                "debug-continue",
                "play",
                "Continuer (F9)",
                "continue",
                cx,
            ))
            .child(step("debug-next", "redo-2", "Pas (F8)", "next", cx))
            .child(step(
                "debug-in",
                "arrow-down-to-line",
                "Entrer (F7)",
                "stepIn",
                cx,
            ))
            .child(step(
                "debug-out",
                "arrow-up-from-line",
                "Sortir (⇧F8)",
                "stepOut",
                cx,
            ))
            .child(separator())
            .child(
                button(
                    "debug-stop",
                    "square",
                    "Arrêter",
                    debugger.session.is_some(),
                )
                .on_click(cx.listener(|this, _, _, cx| this.stop_debugging(cx))),
            )
            .child(div().flex_1())
            .when(!debugger.state.is_empty(), |d| {
                d.child(
                    div()
                        .px_2()
                        .py_0p5()
                        .rounded_full()
                        .bg(cx.theme().list_active)
                        .text_xs()
                        .text_color(if stopped {
                            cx.theme().warning
                        } else {
                            cx.theme().muted_foreground
                        })
                        .child(debugger.state.clone()),
                )
            });
        let frames = debugger.frames.iter().enumerate().map(|(ix, frame)| {
            let place = frame
                .path
                .as_ref()
                .and_then(|p| p.file_name())
                .map(|n| format!("{}:{}", n.to_string_lossy(), frame.line + 1))
                .unwrap_or_default();
            h_flex()
                .id(("frame", ix))
                .px_2()
                .gap_2()
                .when(ix == debugger.frame, |d| d.bg(cx.theme().accent))
                .child(div().min_w_0().truncate().child(frame.name.clone()))
                .child(div().text_color(cx.theme().muted_foreground).child(place))
                .on_click(cx.listener(move |this, _, window, cx| this.select_frame(ix, window, cx)))
        });
        let variables = debugger.variables.iter().enumerate().map(|(ix, v)| {
            let arrow = match (v.reference, v.expanded) {
                (0, _) => "  ",
                (_, false) => "▸ ",
                (_, true) => "▾ ",
            };
            h_flex()
                .id(("variable", ix))
                .pl(px(8. + 14. * v.depth as f32))
                .gap_2()
                .child(format!("{arrow}{}", v.name))
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_color(cx.theme().muted_foreground)
                        .child(v.value.clone()),
                )
                .on_click(
                    cx.listener(move |this, _, window, cx| this.toggle_variable(ix, window, cx)),
                )
        });
        let watches = self.watches.iter().enumerate().map(|(ix, expression)| {
            let value = debugger.watched.get(ix).cloned().unwrap_or_default();
            h_flex()
                .px_2()
                .gap_2()
                .child(expression.clone())
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_color(cx.theme().success)
                        .child(value),
                )
                .child(
                    Button::new(("unwatch", ix))
                        .icon(IconName::Close)
                        .ghost()
                        .xsmall()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.watches.remove(ix);
                            if ix < this.debugger.watched.len() {
                                this.debugger.watched.remove(ix);
                            }
                            cx.notify();
                        })),
                )
        });
        let column = |id: &'static str| {
            v_flex()
                .id(id)
                .flex_1()
                .min_w_0()
                .h_full()
                .overflow_y_scroll()
                .border_r_1()
                .border_color(cx.theme().border)
        };
        let output = debugger
            .output
            .lines()
            .map(|line| div().px_2().child(line.to_owned()));
        v_flex()
            .size_full()
            .text_sm()
            .child(toolbar)
            .child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .child(column("frames").children(frames))
                    .child(
                        column("variables")
                            .child(div().p_1().child(Input::new(&self.watch).small()))
                            .children(watches)
                            .children(variables),
                    )
                    .child(column("debug-output").children(output)),
            )
            .into_any_element()
    }
}

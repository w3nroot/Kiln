//! Le panneau d'exécution : lance les commandes du projet et affiche leur sortie.

use std::path::PathBuf;

use futures::StreamExt as _;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use rsdev_core::task::{self, Output, Running};

const MAX_LINES: usize = 5_000;

pub enum RunnerEvent {
    /// Un emplacement cliqué dans la sortie (ligne et colonne à partir de 0).
    Open(PathBuf, (u32, u32)),
    Run(task::Task),
    Finished,
    Close,
}

#[derive(Default)]
pub struct Runner {
    dir: PathBuf,
    /// Le dossier de la dernière commande : les emplacements de sa sortie en partent.
    run_dir: PathBuf,
    tasks: Vec<task::Task>,
    lines: Vec<SharedString>,
    running: Option<Running>,
    reading: Option<Task<()>>,
    scroll: UniformListScrollHandle,
}

impl EventEmitter<RunnerEvent> for Runner {}

impl Runner {
    pub fn set_project(&mut self, dir: PathBuf, cx: &mut Context<Self>) {
        self.stop(cx);
        self.tasks = task::detect(&dir);
        self.dir = dir;
        self.lines.clear();
    }

    /// Affiche un texte (la réponse de l'assistant) dans le panneau, à la place de la sortie d'une commande.
    pub fn show(&mut self, title: &str, text: &str, cx: &mut Context<Self>) {
        self.stop(cx);
        self.lines.clear();
        self.push(title.to_owned());
        for paragraph in text.lines() {
            // Le panneau ne retourne pas à la ligne : on coupe aux mots.
            let mut line = String::new();
            for word in paragraph.split(' ') {
                if !line.is_empty() && line.chars().count() + word.chars().count() >= 110 {
                    self.push(std::mem::take(&mut line));
                }
                if !line.is_empty() {
                    line.push(' ');
                }
                line.push_str(word);
            }
            self.push(line);
        }
        cx.notify();
    }

    pub fn tasks(&self) -> &[task::Task] {
        &self.tasks
    }

    fn push(&mut self, line: impl Into<SharedString>) {
        self.lines.push(line.into());
        let excess = self.lines.len().saturating_sub(MAX_LINES);
        self.lines.drain(..excess);
        self.scroll
            .scroll_to_item(self.lines.len() - 1, ScrollStrategy::Bottom);
    }

    pub fn run(&mut self, task: &task::Task, cx: &mut Context<Self>) {
        self.stop(cx);
        self.lines.clear();
        self.push(format!("$ {}", task.label));
        self.run_dir = task.dir.clone().unwrap_or_else(|| self.dir.clone());
        match task::run(task, &self.run_dir) {
            Err(error) => self.push(format!("Impossible de lancer {} : {error}", task.program)),
            Ok((running, mut output)) => {
                self.running = Some(running);
                // La réponse d'une requête HTTP est réindentée si elle est en JSON.
                let http = task.program == "curl";
                self.reading = Some(cx.spawn(async move |this, cx| {
                    while let Some(output) = output.next().await {
                        let updated = this.update(cx, |this, cx| {
                            match output {
                                Output::Line(line) => {
                                    match http.then(|| rsdev_core::http::pretty(&line)).flatten() {
                                        Some(lines) => lines.into_iter().for_each(|l| this.push(l)),
                                        None => this.push(line),
                                    }
                                }
                                Output::Exit(code) => {
                                    this.running = None;
                                    cx.emit(RunnerEvent::Finished);
                                    this.push(match code {
                                        Some(code) => format!("— terminé avec le code {code}"),
                                        None => "— interrompu".to_owned(),
                                    });
                                }
                            }
                            cx.notify();
                        });
                        if updated.is_err() {
                            break;
                        }
                    }
                }));
            }
        }
        cx.notify();
    }

    pub fn stop(&mut self, cx: &mut Context<Self>) {
        self.reading = None;
        if self.running.take().is_some() {
            self.push("— interrompu");
        }
        cx.notify();
    }
}

impl Render for Runner {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let buttons = self.tasks.iter().enumerate().map(|(ix, task)| {
            let task = task.clone();
            Button::new(("task", ix))
                .label(task.label.clone())
                .xsmall()
                .ghost()
                .on_click(cx.listener(move |_, _, _, cx| cx.emit(RunnerEvent::Run(task.clone()))))
        });
        let toolbar = h_flex()
            .px_2()
            .py_1()
            .gap_1()
            .flex_wrap()
            .border_b_1()
            .border_color(cx.theme().border)
            .children(buttons)
            .child(div().flex_1())
            .child(
                Button::new("stop")
                    .label("Arrêter")
                    .xsmall()
                    .disabled(self.running.is_none())
                    .on_click(cx.listener(|this, _, _, cx| this.stop(cx))),
            )
            .child(
                Button::new("close")
                    .label("Fermer")
                    .xsmall()
                    .ghost()
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(RunnerEvent::Close))),
            );
        let output = uniform_list(
            "output",
            self.lines.len(),
            cx.processor(|this, range: std::ops::Range<usize>, _, cx| {
                range
                    .filter_map(|ix| {
                        let line = this.lines.get(ix)?.clone();
                        let target = task::location(&line).and_then(|(path, row, column)| {
                            let path = this.run_dir.join(path);
                            path.is_file()
                                .then(|| (path, (row.saturating_sub(1), column.saturating_sub(1))))
                        });
                        Some(
                            div()
                                .id(ix)
                                .h(px(18.))
                                .px_3()
                                .whitespace_nowrap()
                                .child(line)
                                .when_some(target, |d, (path, at)| {
                                    d.text_color(cx.theme().link).cursor_pointer().on_click(
                                        cx.listener(move |_, _, _, cx| {
                                            cx.emit(RunnerEvent::Open(path.clone(), at))
                                        }),
                                    )
                                }),
                        )
                    })
                    .collect::<Vec<_>>()
            }),
        )
        .track_scroll(&self.scroll)
        .flex_1()
        .font_family("Menlo")
        .text_xs();

        v_flex().size_full().child(toolbar).child(output)
    }
}

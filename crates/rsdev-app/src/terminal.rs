//! La vue du terminal : dessine l'écran et transmet le clavier.

use std::path::Path;

use futures::{StreamExt as _, channel::mpsc::UnboundedReceiver};
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::*;
use rsdev_core::terminal::{Grain, Run, Signal, Terminal};

actions!(rsdev_terminal, [SendTab, SendShiftTab, Paste, Copy]);

const CONTEXT: &str = "Terminal";
const PASTE: &str = if cfg!(target_os = "macos") {
    "cmd-v"
} else {
    "ctrl-shift-v"
};
const COPY: &str = if cfg!(target_os = "macos") {
    "cmd-c"
} else {
    "ctrl-shift-c"
};
const FONT: &str = "Menlo";
const FONT_SIZE: f32 = 12.;
const LINE_HEIGHT: f32 = 16.;
const PADDING: f32 = 8.;

pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("tab", SendTab, Some(CONTEXT)),
        KeyBinding::new("shift-tab", SendShiftTab, Some(CONTEXT)),
        // Hors du Mac, Ctrl+C interrompt le programme : copier et coller prennent Maj.
        KeyBinding::new(PASTE, Paste, Some(CONTEXT)),
        KeyBinding::new(COPY, Copy, Some(CONTEXT)),
    ]);
}

type Spawned = (Terminal, UnboundedReceiver<Signal>);

pub struct TerminalView {
    terminal: Terminal,
    focus: FocusHandle,
    exited: bool,
    /// Le texte en cours de composition (touche morte : « ^ » en attendant le « e »).
    marked: Option<String>,
    scrolled: f32,
    /// Le coin du texte à l'écran et la largeur d'un caractère, relevés au dessin.
    origin: Point<Pixels>,
    cell: f32,
    _signals: Task<()>,
}

impl TerminalView {
    pub fn spawn(dir: &Path) -> std::io::Result<Spawned> {
        Terminal::spawn(dir)
    }

    pub fn spawn_program(dir: &Path, program: &str, args: Vec<String>) -> std::io::Result<Spawned> {
        Terminal::spawn_program(dir, program, args)
    }

    pub fn new((terminal, mut signals): Spawned, cx: &mut Context<Self>) -> Self {
        let task = cx.spawn(async move |this, cx| {
            while let Some(signal) = signals.next().await {
                let updated = this.update(cx, |this, cx| {
                    match signal {
                        Signal::Redraw => {}
                        Signal::Reply(text) => this.terminal.write(text.into_bytes()),
                        Signal::Exited => this.exited = true,
                    }
                    cx.notify();
                });
                if updated.is_err() {
                    break;
                }
            }
        });
        Self {
            terminal,
            focus: cx.focus_handle(),
            exited: false,
            marked: None,
            scrolled: 0.,
            origin: Point::default(),
            cell: FONT_SIZE * 0.6,
            _signals: task,
        }
    }

    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        self.focus.focus(window, cx);
    }

    pub fn exited(&self) -> bool {
        self.exited
    }

    pub fn send(&self, text: &str) {
        self.terminal.paste(text);
        self.terminal.input(b"\r".to_vec());
    }

    fn on_key(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let key = &event.keystroke;
        // Pendant une composition, les touches vont au système de saisie, qui rend le caractère composé.
        if key.modifiers.platform || self.marked.is_some() {
            return;
        }
        let bytes = self.terminal.key(
            &key.key,
            key.key_char.as_deref(),
            key.modifiers.control,
            key.modifiers.alt,
        );
        if let Some(bytes) = bytes {
            self.terminal.input(bytes);
            cx.stop_propagation();
        }
    }

    /// La case sous la souris, en colonnes et en lignes.
    fn cell_at(&self, position: Point<Pixels>) -> (usize, usize) {
        let x = f32::from(position.x - self.origin.x) - PADDING;
        let y = f32::from(position.y - self.origin.y);
        ((x / self.cell) as usize, (y / LINE_HEIGHT) as usize)
    }

    fn line(&self, runs: Vec<Run>, cursor: Hsla, background: Hsla, cx: &App) -> impl IntoElement {
        let mut text = String::new();
        let mut highlights = Vec::new();
        for run in runs {
            let start = text.len();
            text.push_str(&run.text);
            let style = HighlightStyle {
                color: if run.cursor {
                    Some(background)
                } else {
                    run.foreground.map(|c| rgb(c).into())
                },
                background_color: if run.cursor {
                    Some(cursor)
                } else if run.selected {
                    Some(cx.theme().selection)
                } else {
                    run.background.map(|c| rgb(c).into())
                },
                font_weight: run.bold.then_some(FontWeight::BOLD),
                ..Default::default()
            };
            highlights.push((start..text.len(), style));
        }
        div()
            .h(px(LINE_HEIGHT))
            .whitespace_nowrap()
            .child(StyledText::new(text).with_highlights(highlights))
    }
}

impl Render for TerminalView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let text_system = window.text_system();
        let font_id = text_system.resolve_font(&font(FONT));
        let cell = text_system
            .advance(font_id, px(FONT_SIZE), 'm')
            .map_or(FONT_SIZE * 0.6, |a| f32::from(a.width));
        let view = cx.entity();
        // La taille en colonnes et en lignes suit celle du panneau.
        let (input_view, focus) = (cx.entity(), self.focus.clone());
        let measure = canvas(
            move |bounds, _, cx| {
                let columns = ((f32::from(bounds.size.width) - 2. * PADDING) / cell) as usize;
                let lines = (f32::from(bounds.size.height) / LINE_HEIGHT) as usize;
                view.update(cx, |this, _| {
                    (this.origin, this.cell) = (bounds.origin, cell);
                    this.terminal.resize(columns, lines);
                });
            },
            // Branche la saisie du système : accents composés, méthodes de saisie.
            move |bounds, _, window, cx| {
                window.handle_input(
                    &focus,
                    ElementInputHandler::new(bounds, input_view.clone()),
                    cx,
                );
            },
        )
        .absolute()
        .size_full();

        let (cursor, background) = (cx.theme().foreground, cx.theme().background);
        let lines: Vec<_> = self
            .terminal
            .screen()
            .into_iter()
            .map(|runs| self.line(runs, cursor, background, cx))
            .collect();

        div()
            .relative()
            .size_full()
            .overflow_hidden()
            .px(px(PADDING))
            .font_family(FONT)
            .text_size(px(FONT_SIZE))
            .line_height(px(LINE_HEIGHT))
            .key_context(CONTEXT)
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_key))
            .on_action(cx.listener(|this, _: &SendTab, _, _| this.terminal.input(b"\t".to_vec())))
            .on_action(
                cx.listener(|this, _: &SendShiftTab, _, _| this.terminal.input(b"\x1b[Z".to_vec())),
            )
            .on_action(cx.listener(|this, _: &Paste, _, cx| {
                if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
                    this.terminal.paste(&text);
                }
            }))
            .on_action(cx.listener(|this, _: &Copy, _, cx| {
                if let Some(text) = this.terminal.selected_text() {
                    cx.write_to_clipboard(ClipboardItem::new_string(text));
                }
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, window, cx| {
                    this.focus.focus(window, cx);
                    let (column, line) = this.cell_at(event.position);
                    let grain = match event.click_count {
                        1 => Grain::Character,
                        2 => Grain::Word,
                        _ => Grain::Line,
                    };
                    this.terminal.select(column, line, grain);
                    cx.notify();
                }),
            )
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                if event.pressed_button == Some(MouseButton::Left) {
                    let (column, line) = this.cell_at(event.position);
                    this.terminal.select_to(column, line);
                    cx.notify();
                }
            }))
            .on_scroll(cx.listener(|this, event: &ScrollEvent, _, cx| {
                this.scrolled += f32::from(event.delta.pixel_delta(px(LINE_HEIGHT)).y);
                let lines = (this.scrolled / LINE_HEIGHT) as i32;
                if lines != 0 {
                    this.scrolled -= lines as f32 * LINE_HEIGHT;
                    this.terminal.scroll(lines);
                    cx.notify();
                }
            }))
            .child(measure)
            .children(lines)
    }
}

fn utf16_len(text: &str) -> usize {
    text.encode_utf16().count()
}

impl EntityInputHandler for TerminalView {
    fn text_for_range(
        &mut self,
        range: std::ops::Range<usize>,
        adjusted: &mut Option<std::ops::Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let marked = self.marked.as_deref().unwrap_or_default();
        let units: Vec<u16> = marked.encode_utf16().collect();
        let range = range.start.min(units.len())..range.end.min(units.len());
        *adjusted = Some(range.clone());
        String::from_utf16(&units[range]).ok()
    }

    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        let end = self.marked.as_deref().map_or(0, utf16_len);
        Some(UTF16Selection {
            range: end..end,
            reversed: false,
        })
    }

    fn marked_text_range(
        &self,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<std::ops::Range<usize>> {
        self.marked.as_deref().map(|m| 0..utf16_len(m))
    }

    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.marked = None;
        cx.notify();
    }

    fn replace_text_in_range(
        &mut self,
        _: Option<std::ops::Range<usize>>,
        text: &str,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.marked = None;
        if !text.is_empty() {
            self.terminal.input(text.as_bytes().to_vec());
        }
        cx.notify();
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        _: Option<std::ops::Range<usize>>,
        new_text: &str,
        _: Option<std::ops::Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.marked = (!new_text.is_empty()).then(|| new_text.to_owned());
        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        _: std::ops::Range<usize>,
        element_bounds: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        Some(Bounds::new(
            element_bounds.origin,
            size(px(self.cell), px(LINE_HEIGHT)),
        ))
    }

    fn character_index_for_point(
        &mut self,
        _: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        None
    }
}

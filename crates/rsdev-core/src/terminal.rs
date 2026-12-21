//! Un terminal : un shell dans un pseudo-terminal, et l'écran qu'il dessine (par `alacritty_terminal`).

use std::{collections::HashMap, io, path::Path, sync::Arc};

use alacritty_terminal::{
    event::{Event, EventListener, WindowSize},
    event_loop::{EventLoop, EventLoopSender, Msg},
    grid::{Dimensions as _, Scroll},
    index::{Column, Line, Point, Side},
    selection::{Selection, SelectionType},
    sync::FairMutex,
    term::{Config, Term, TermMode, cell::Flags, test::TermSize},
    tty,
    vte::ansi::{Color, NamedColor},
};
use futures::channel::mpsc::{UnboundedReceiver, UnboundedSender, unbounded};

/// Ce que l'interface doit savoir du shell.
#[derive(Debug, PartialEq, Eq)]
pub enum Signal {
    /// L'écran a changé.
    Redraw,
    /// Une réponse du terminal à renvoyer au shell (position du curseur…).
    Reply(String),
    Exited,
}

#[derive(Clone)]
pub struct Proxy(UnboundedSender<Signal>);

impl EventListener for Proxy {
    fn send_event(&self, event: Event) {
        let signal = match event {
            Event::Wakeup => Signal::Redraw,
            Event::PtyWrite(text) => Signal::Reply(text),
            Event::Exit | Event::ChildExit(_) => Signal::Exited,
            _ => return,
        };
        self.0.unbounded_send(signal).ok();
    }
}

/// Une couleur d'une cellule ; `None` désigne la couleur par défaut du thème.
pub type Rgb = Option<u32>;

/// Une suite de caractères de même style.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Run {
    pub text: String,
    pub foreground: Rgb,
    pub background: Rgb,
    pub bold: bool,
    pub cursor: bool,
    pub selected: bool,
}

/// Ce qu'un clic sélectionne : des caractères, un mot ou des lignes entières.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Grain {
    Character,
    Word,
    Line,
}

const PALETTE: [u32; 16] = [
    0x3b3f46, 0xe06c75, 0x98c379, 0xe5c07b, 0x61afef, 0xc678dd, 0x56b6c2, 0xc8ccd4, 0x6b7280,
    0xf28b94, 0xb5e890, 0xf5d99a, 0x8cc8ff, 0xdc9cf0, 0x7fd5e0, 0xffffff,
];

/// La palette des 256 couleurs : 16 de base, un cube 6×6×6, puis 24 gris.
fn indexed(index: u8) -> u32 {
    match index {
        0..=15 => PALETTE[index as usize],
        16..=231 => {
            let n = u32::from(index - 16);
            let level = |v: u32| if v == 0 { 0 } else { 55 + v * 40 };
            (level(n / 36) << 16) | (level(n / 6 % 6) << 8) | level(n % 6)
        }
        _ => (8 + u32::from(index - 232) * 10) * 0x01_01_01,
    }
}

fn rgb(color: Color) -> Rgb {
    match color {
        Color::Spec(c) => Some((u32::from(c.r) << 16) | (u32::from(c.g) << 8) | u32::from(c.b)),
        Color::Indexed(i) => Some(indexed(i)),
        Color::Named(NamedColor::Foreground | NamedColor::Background) => None,
        Color::Named(name) => PALETTE.get(name as usize).copied(),
    }
}

pub struct Terminal {
    term: Arc<FairMutex<Term<Proxy>>>,
    sender: EventLoopSender,
    size: (usize, usize),
}

impl Terminal {
    /// Lance le shell de l'utilisateur dans `dir`.
    pub fn spawn(dir: &Path) -> io::Result<(Self, UnboundedReceiver<Signal>)> {
        // Le profil est chargé : lancée depuis le Finder, l'application n'a pas le PATH de la personne.
        let (shell, args) = crate::platform::shell();
        Self::spawn_command(dir, shell, args)
    }

    /// Lance un programme précis (un `ssh`, par exemple) au lieu du shell.
    pub fn spawn_program(
        dir: &Path,
        program: &str,
        args: Vec<String>,
    ) -> io::Result<(Self, UnboundedReceiver<Signal>)> {
        Self::spawn_command(dir, program.to_owned(), args)
    }

    fn spawn_command(
        dir: &Path,
        program: String,
        args: Vec<String>,
    ) -> io::Result<(Self, UnboundedReceiver<Signal>)> {
        let size = (80, 24);
        let (events, signals) = unbounded();
        let proxy = Proxy(events);
        let options = tty::Options {
            shell: Some(tty::Shell::new(program, args)),
            working_directory: Some(dir.to_path_buf()),
            env: HashMap::from([
                ("TERM".into(), "xterm-256color".into()),
                ("COLORTERM".into(), "truecolor".into()),
            ]),
            drain_on_exit: true,
            #[cfg(windows)]
            escape_args: false,
        };
        let pty = tty::new(&options, window_size(size), 0)?;
        let term = Term::new(
            Config::default(),
            &TermSize::new(size.0, size.1),
            proxy.clone(),
        );
        let term = Arc::new(FairMutex::new(term));
        let event_loop = EventLoop::new(term.clone(), proxy, pty, true, false)?;
        let sender = event_loop.channel();
        event_loop.spawn();
        Ok((Self { term, sender, size }, signals))
    }

    pub fn write(&self, bytes: impl Into<Vec<u8>>) {
        let bytes: Vec<u8> = bytes.into();
        if !bytes.is_empty() {
            self.sender.send(Msg::Input(bytes.into())).ok();
        }
    }

    /// Ce que tape l'utilisateur : la vue revient en bas de l'historique.
    pub fn input(&self, bytes: impl Into<Vec<u8>>) {
        {
            let mut term = self.term.lock();
            term.scroll_display(Scroll::Bottom);
            term.selection = None;
        }
        self.write(bytes);
    }

    pub fn paste(&self, text: &str) {
        if self.term.lock().mode().contains(TermMode::BRACKETED_PASTE) {
            // Retirer ESC : un texte collé ne doit pas pouvoir sortir du collage.
            self.input(format!("\x1b[200~{}\x1b[201~", text.replace('\x1b', "")));
        } else {
            self.input(text.replace("\r\n", "\r").replace('\n', "\r"));
        }
    }

    pub fn resize(&mut self, columns: usize, lines: usize) {
        let size = (columns.max(2), lines.max(1));
        if size != self.size {
            self.size = size;
            self.term.lock().resize(TermSize::new(size.0, size.1));
            self.sender.send(Msg::Resize(window_size(size))).ok();
        }
    }

    pub fn scroll(&self, lines: i32) {
        self.term.lock().scroll_display(Scroll::Delta(lines));
    }

    /// La case de la grille sous un point de l'écran visible.
    fn point(term: &Term<Proxy>, column: usize, line: usize) -> Point {
        let line = line.min(term.screen_lines().saturating_sub(1)) as i32;
        let offset = term.grid().display_offset() as i32;
        let column = column.min(term.columns().saturating_sub(1));
        Point::new(Line(line - offset), Column(column))
    }

    /// Commence une sélection ; `column` et `line` comptent depuis le coin visible.
    pub fn select(&self, column: usize, line: usize, grain: Grain) {
        let mut term = self.term.lock();
        let kind = match grain {
            Grain::Character => SelectionType::Simple,
            Grain::Word => SelectionType::Semantic,
            Grain::Line => SelectionType::Lines,
        };
        let point = Self::point(&term, column, line);
        term.selection = Some(Selection::new(kind, point, Side::Left));
    }

    pub fn select_to(&self, column: usize, line: usize) {
        let mut term = self.term.lock();
        let point = Self::point(&term, column, line);
        if let Some(selection) = &mut term.selection {
            selection.update(point, Side::Right);
        }
    }

    pub fn selected_text(&self) -> Option<String> {
        self.term
            .lock()
            .selection_to_string()
            .filter(|text| !text.is_empty())
    }

    /// La séquence qu'attend le shell pour une touche.
    pub fn key(&self, key: &str, typed: Option<&str>, control: bool, alt: bool) -> Option<Vec<u8>> {
        let application = self.term.lock().mode().contains(TermMode::APP_CURSOR);
        key_bytes(key, typed, control, alt, application)
    }

    /// Les lignes visibles.
    pub fn screen(&self) -> Vec<Vec<Run>> {
        let term = self.term.lock();
        let content = term.renderable_content();
        let offset = content.display_offset as i32;
        let cursor = content.cursor.point;
        let show_cursor = content.mode.contains(TermMode::SHOW_CURSOR);
        let mut lines: Vec<Vec<Run>> = vec![Vec::new(); term.screen_lines()];
        for cell in content.display_iter {
            let Some(line) = lines.get_mut((cell.point.line.0 + offset) as usize) else {
                continue;
            };
            if cell
                .flags
                .intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER)
            {
                continue;
            }
            let (mut foreground, mut background) = (rgb(cell.fg), rgb(cell.bg));
            if cell.flags.contains(Flags::INVERSE) {
                (foreground, background) =
                    (background.or(Some(0x0a0a0a)), foreground.or(Some(0xd4d4d4)));
            }
            let bold = cell.flags.contains(Flags::BOLD);
            let cursor = show_cursor && cell.point == cursor;
            let selected = content.selection.is_some_and(|s| s.contains(cell.point));
            let c = if cell.c == '\t' { ' ' } else { cell.c };
            match line.last_mut() {
                Some(run)
                    if (
                        run.foreground,
                        run.background,
                        run.bold,
                        run.cursor,
                        run.selected,
                    ) == (foreground, background, bold, cursor, selected) =>
                {
                    run.text.push(c)
                }
                _ => line.push(Run {
                    text: c.into(),
                    foreground,
                    background,
                    bold,
                    cursor,
                    selected,
                }),
            }
        }
        lines
    }
}

impl Drop for Terminal {
    fn drop(&mut self) {
        self.sender.send(Msg::Shutdown).ok();
    }
}

fn window_size((columns, lines): (usize, usize)) -> WindowSize {
    WindowSize {
        num_lines: lines as u16,
        num_cols: columns as u16,
        cell_width: 8,
        cell_height: 16,
    }
}

/// `key` est le nom de la touche, `typed` le texte qu'elle produit.
fn key_bytes(
    key: &str,
    typed: Option<&str>,
    control: bool,
    alt: bool,
    application_cursor: bool,
) -> Option<Vec<u8>> {
    let arrow = |letter: u8| vec![0x1b, if application_cursor { b'O' } else { b'[' }, letter];
    let fixed: Option<Vec<u8>> = match key {
        "enter" => Some(b"\r".to_vec()),
        "backspace" => Some(if alt {
            b"\x1b\x7f".to_vec()
        } else {
            vec![0x7f]
        }),
        "tab" => Some(b"\t".to_vec()),
        "escape" => Some(vec![0x1b]),
        "up" => Some(arrow(b'A')),
        "down" => Some(arrow(b'B')),
        "right" if alt => Some(b"\x1bf".to_vec()),
        "left" if alt => Some(b"\x1bb".to_vec()),
        "right" => Some(arrow(b'C')),
        "left" => Some(arrow(b'D')),
        "home" => Some(arrow(b'H')),
        "end" => Some(arrow(b'F')),
        "delete" => Some(b"\x1b[3~".to_vec()),
        "pageup" => Some(b"\x1b[5~".to_vec()),
        "pagedown" => Some(b"\x1b[6~".to_vec()),
        _ => None,
    };
    if fixed.is_some() {
        return fixed;
    }
    if control {
        let c = if key == "space" {
            ' '
        } else {
            key.chars().next()?
        };
        return match c {
            'a'..='z' if key.len() == 1 => Some(vec![c as u8 - b'a' + 1]),
            ' ' => Some(vec![0]),
            '[' => Some(vec![0x1b]),
            '\\' => Some(vec![0x1c]),
            ']' => Some(vec![0x1d]),
            _ => None,
        };
    }
    // Sur un clavier français, ⌥ produit des caractères (`{`, `|`, `~`) : le texte tapé prime.
    typed
        .filter(|t| !t.is_empty())
        .map(|t| t.as_bytes().to_vec())
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures::{StreamExt, executor::block_on};

    #[test]
    fn keys_become_terminal_sequences() {
        assert_eq!(key_bytes("c", None, true, false, false), Some(vec![3]));
        assert_eq!(
            key_bytes("up", None, false, false, true),
            Some(b"\x1bOA".to_vec())
        );
        assert_eq!(
            key_bytes("n", Some("~"), false, true, false),
            Some(b"~".to_vec())
        );
        assert_eq!(key_bytes("f5", None, false, false, false), None);
    }

    #[cfg(windows)]
    #[test]
    fn a_windows_program_prints_in_the_terminal() {
        let (terminal, mut signals) = Terminal::spawn_command(
            Path::new("C:\\"),
            "cmd.exe".into(),
            vec!["/c".into(), "echo bonjour de Kiln".into()],
        )
        .unwrap();
        block_on(async { while signals.next().await.is_some_and(|s| s != Signal::Exited) {} });
        let start = std::time::Instant::now();
        let shown = || {
            terminal
                .screen()
                .iter()
                .flatten()
                .any(|r| r.text.contains("bonjour de Kiln"))
        };
        while !shown() && start.elapsed() < std::time::Duration::from_secs(10) {
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert!(shown());
    }

    #[cfg(unix)]
    #[test]
    fn the_screen_holds_the_output_with_its_colors() {
        let script = "printf '\\033[31mrouge\\033[0m fin'".to_owned();
        let (terminal, mut signals) =
            Terminal::spawn_command(Path::new("/"), "/bin/sh".into(), vec!["-c".into(), script])
                .unwrap();
        block_on(async { while signals.next().await.is_some_and(|s| s != Signal::Exited) {} });
        let first = &terminal.screen()[0];
        assert_eq!(
            (first[0].text.as_str(), first[0].foreground),
            ("rouge", Some(PALETTE[1]))
        );
        assert!(first[1].text.starts_with(" fin"));
    }

    #[cfg(unix)]
    #[test]
    fn a_word_or_a_line_can_be_selected() {
        let (terminal, mut signals) = Terminal::spawn_command(
            Path::new("/"),
            "/bin/sh".into(),
            vec!["-c".into(), "printf 'un deux'".into()],
        )
        .unwrap();
        block_on(async { while signals.next().await.is_some_and(|s| s != Signal::Exited) {} });
        // Sous Linux, la fin du programme peut être annoncée avant que ses derniers octets soient affichés.
        let start = std::time::Instant::now();
        while !terminal.screen()[0].iter().any(|r| r.text.contains("deux"))
            && start.elapsed() < std::time::Duration::from_secs(5)
        {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        terminal.select(4, 0, Grain::Word);
        assert_eq!(terminal.selected_text().as_deref(), Some("deux"));
        terminal.select(0, 0, Grain::Character);
        terminal.select_to(1, 0);
        assert_eq!(terminal.selected_text().as_deref(), Some("un"));
        assert!(terminal.screen()[0][0].selected);
    }
}

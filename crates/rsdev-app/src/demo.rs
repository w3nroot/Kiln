//! `RSDEV_DEMO` rejoue des gestes au démarrage, pour les captures d'écran et les essais.
//!
//! Commandes séparées par `;` : `open:chemin[:ligne[:colonne]]`, `find:texte`, `grep:texte`,
//! `run:commande`, `term:commande`, `type:texte`, `keys:texte`, `drag:x1,y1,x2,y2`, `definition`,
//! `key:raccourci`, `click:x,y`, `rclick:x,y`, `move:x,y` (points de la fenêtre), `wait:secondes`,
//! `front` (ramène la fenêtre devant), `tab:dossier` (nouvel onglet de projet),
//! `shot:fichier.png` (compilé avec `--features capture`).

use std::time::Duration;

use gpui_kit::component::input::GoToDefinition;
use gpui_kit::*;

use crate::{frame::Frame, palette::Mode};

pub fn start(script: String, frame: Entity<Frame>, window: &mut Window, cx: &mut App) {
    window
        .spawn(cx, async move |cx| {
            for command in script.split(';') {
                let (name, value) = command.split_once(':').unwrap_or((command, ""));
                let value = value.to_owned();
                if name == "wait" {
                    let seconds = value.parse().unwrap_or(1);
                    cx.background_executor()
                        .timer(Duration::from_secs(seconds))
                        .await;
                    continue;
                }
                let done = cx.update(|window, cx| step(name, &value, &frame, window, cx));
                if done.is_err() {
                    break;
                }
                cx.background_executor()
                    .timer(Duration::from_millis(300))
                    .await;
            }
        })
        .detach();
}

fn step(name: &str, value: &str, frame: &Entity<Frame>, window: &mut Window, cx: &mut App) {
    // Ces gestes passent par le même chemin que ceux de l'utilisateur, hors de toute mise à jour d'entité.
    // Écran verrouillé, GPUI ne dessine plus : sans image à jour, clics et survols visent l'ancienne.
    #[cfg(feature = "capture")]
    {
        window.refresh();
        window.draw(cx).clear(cx);
    }
    match name {
        #[cfg(feature = "capture")]
        "shot" => {
            // Certains composants mesurent leur place à un dessin et l'occupent au suivant.
            window.refresh();
            window.draw(cx).clear(cx);
            let saved = window
                .render_to_image()
                .and_then(|image| Ok(image.save(value)?));
            if let Err(error) = saved {
                eprintln!("capture impossible : {error}");
            }
            return;
        }
        "front" => {
            cx.activate(true);
            window.activate_window();
            return;
        }
        "key" => {
            if let Ok(keystroke) = Keystroke::parse(value.to_owned().leak()) {
                window.dispatch_keystroke(keystroke, cx);
            }
            return;
        }
        // Frappe dans ce qui a le focus (un champ de recherche, un formulaire).
        "keys" => {
            for c in value.chars() {
                let typed = c.to_string();
                let key = match c {
                    ' ' => "space".to_owned(),
                    _ => c.to_lowercase().to_string(),
                };
                let keystroke = Keystroke {
                    key,
                    key_char: Some(typed),
                    ..Default::default()
                };
                window.dispatch_keystroke(keystroke, cx);
            }
            return;
        }
        "click" | "rclick" | "dclick" | "move" => {
            let Some((x, y)) = value.split_once(',') else {
                return;
            };
            let (Ok(x), Ok(y)) = (x.parse::<f32>(), y.parse::<f32>()) else {
                return;
            };
            let position = point(px(x), px(y));
            let modifiers = Modifiers::default();
            window.dispatch_event(
                PlatformInput::MouseMove(MouseMoveEvent {
                    position,
                    modifiers,
                    pressed_button: None,
                }),
                cx,
            );
            if name != "move" {
                let button = match name {
                    "rclick" => MouseButton::Right,
                    _ => MouseButton::Left,
                };
                // « dclick » envoie deux clics de suite, le second compté pour 2.
                for click_count in 1..=if name == "dclick" { 2 } else { 1 } {
                    let down = MouseDownEvent {
                        button,
                        position,
                        modifiers,
                        click_count,
                        first_mouse: false,
                    };
                    window.dispatch_event(PlatformInput::MouseDown(down), cx);
                    let up = MouseUpEvent {
                        button,
                        position,
                        modifiers,
                        click_count,
                    };
                    window.dispatch_event(PlatformInput::MouseUp(up), cx);
                }
            }
            return;
        }
        // Glisser de « x1,y1 » à « x2,y2 », bouton enfoncé.
        "drag" => {
            let n: Vec<f32> = value.split(',').filter_map(|v| v.parse().ok()).collect();
            let [x1, y1, x2, y2] = n[..] else { return };
            let modifiers = Modifiers::default();
            let button = MouseButton::Left;
            let (from, to) = (point(px(x1), px(y1)), point(px(x2), px(y2)));
            let down = MouseDownEvent {
                button,
                position: from,
                modifiers,
                click_count: 1,
                first_mouse: false,
            };
            window.dispatch_event(PlatformInput::MouseDown(down), cx);
            let moved = MouseMoveEvent {
                position: to,
                modifiers,
                pressed_button: Some(button),
            };
            window.dispatch_event(PlatformInput::MouseMove(moved), cx);
            let up = MouseUpEvent {
                button,
                position: to,
                modifiers,
                click_count: 1,
            };
            window.dispatch_event(PlatformInput::MouseUp(up), cx);
            return;
        }
        "tab" => {
            frame.update(cx, |frame, cx| frame.add(Some(value.into()), window, cx));
            return;
        }
        _ => {}
    }
    let workspace = frame.read(cx).active();
    workspace.update(cx, |this, cx| match name {
        "open" => {
            let mut parts = value.split(':');
            let file = parts.next().unwrap_or_default();
            let mut number = || {
                parts
                    .next()
                    .and_then(|n| n.parse::<u32>().ok())
                    .map(|n| n.saturating_sub(1))
            };
            let at = number().map(|line| (line, number().unwrap_or(0)));
            if let Some(root) = this.root() {
                let path = root.join(file);
                this.open_at(path, at, window, cx);
            }
        }
        "find" | "grep" => {
            let mode = if name == "find" {
                Mode::Files
            } else {
                Mode::Text
            };
            this.open_palette(mode, window, cx);
            if let Some(palette) = this.palette() {
                palette.update(cx, |palette, cx| palette.set_query(value, window, cx));
            }
        }
        "run" => this.run_named(Some(value), cx),
        "term" => {
            this.toggle_terminal(window, cx);
            if let Some(terminal) = this.open_terminal(cx) {
                terminal.read(cx).send(value);
            }
        }
        "type" => {
            if let Some(editor) = this.active_editor() {
                let text = value.to_owned();
                editor.update(cx, |editor, cx| {
                    editor.replace_text_in_range(None, &text, window, cx)
                });
            }
        }
        "definition" => window.dispatch_action(Box::new(GoToDefinition), cx),
        _ => {}
    });
}

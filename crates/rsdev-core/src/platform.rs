//! Ce qui change d'un système à l'autre : dossiers, programmes, interpréteur et raccourcis.

use std::{env, ffi::OsStr, path::PathBuf, process::Command};

/// L'interpréteur Python : sous Windows, `python3` n'est qu'un relais vers la boutique Microsoft.
pub const PYTHON: &str = if cfg!(windows) { "python" } else { "python3" };

/// Une commande lancée par Kiln. Sous Windows, sans quoi chaque appel à Git ferait clignoter une console.
pub fn command(program: impl AsRef<OsStr>) -> Command {
    #[cfg_attr(not(windows), allow(unused_mut))]
    let mut command = Command::new(program);
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(&mut command, 0x0800_0000);
    command
}

/// La place qu'un programme de fond prend sur la machine, face à ce que la personne fait.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Priority {
    #[default]
    Normal,
    /// Un peu en retrait : l'interface passe d'abord, sans que le travail traîne.
    Reduced,
    /// Seulement ce que les autres laissent : les cœurs économes et le moins d'énergie.
    Background,
}

/// Comme [`command`], à la priorité demandée ; les programmes qu'il lance la gardent. Sous macOS et Linux, un petit
/// programme du système lance `program` (`taskpolicy`, `nice`), qui doit donc exister : sinon, voir [`command`].
pub fn command_with_priority(program: impl AsRef<OsStr>, priority: Priority) -> Command {
    #[cfg(windows)]
    {
        let mut command = command(program);
        let class = match priority {
            Priority::Normal => 0,
            Priority::Reduced => 0x0000_4000, // BELOW_NORMAL_PRIORITY_CLASS
            Priority::Background => 0x0000_0040, // IDLE_PRIORITY_CLASS
        };
        if class != 0 {
            std::os::windows::process::CommandExt::creation_flags(
                &mut command,
                0x0800_0000 | class,
            );
        }
        command
    }
    #[cfg(not(windows))]
    {
        let wrapper: &[&str] = match (priority, cfg!(target_os = "macos")) {
            (Priority::Normal, _) => &[],
            (Priority::Reduced, true) => &["taskpolicy", "-c", "utility"],
            (Priority::Background, true) => &["taskpolicy", "-b"],
            (Priority::Reduced, false) => &["nice", "-n", "10"],
            (Priority::Background, false) => &["nice", "-n", "19"],
        };
        match wrapper.split_first() {
            None => command(program),
            Some((first, rest)) => {
                let mut command = Command::new(first);
                command.args(rest).arg(program);
                command
            }
        }
    }
}

/// Le dossier personnel : `HOME`, sinon celui de Windows.
pub fn home() -> Option<PathBuf> {
    env::var_os("HOME")
        .or_else(|| env::var_os("USERPROFILE"))
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

/// Le dossier des données de Kiln, selon l'usage de chaque système.
pub fn data_dir() -> Option<PathBuf> {
    if cfg!(target_os = "macos") {
        return Some(home()?.join("Library/Application Support/RSDev"));
    }
    if cfg!(windows) {
        let roaming = env::var_os("APPDATA")
            .map(PathBuf::from)
            .or_else(|| Some(home()?.join("AppData/Roaming")))?;
        return Some(roaming.join("RSDev"));
    }
    Some(home()?.join(".config/rsdev"))
}

/// Les noms de fichier sous lesquels chercher un programme : Windows les livre en `.exe`, et npm en `.cmd`.
pub fn file_names(name: &str) -> Vec<String> {
    if !cfg!(windows) || std::path::Path::new(name).extension().is_some() {
        return vec![name.to_owned()];
    }
    ["exe", "cmd", "bat"]
        .iter()
        .map(|extension| format!("{name}.{extension}"))
        .collect()
}

/// Le chemin à exécuter pour `name`. Windows ne complète que `.exe` : sans cela, `npm` ou `mvn` sont introuvables.
pub fn program(name: &str) -> PathBuf {
    if cfg!(windows)
        && let Some(found) = crate::lsp::find_program(name)
    {
        return found;
    }
    PathBuf::from(name)
}

/// Le shell du terminal, et les arguments qui lui font charger le profil de la personne.
pub fn shell() -> (String, Vec<String>) {
    if cfg!(windows) {
        return ("powershell.exe".into(), vec!["-NoLogo".into()]);
    }
    let fallback = if cfg!(target_os = "macos") {
        "/bin/zsh"
    } else {
        "/bin/bash"
    };
    let shell = env::var("SHELL").unwrap_or_else(|_| fallback.into());
    (shell, vec!["-l".into()])
}

/// Les raccourcis du Mac, écrits pour un autre système : la combinaison à lier. Là où ⌘ devenu Ctrl heurterait un
/// autre raccourci, on reprend celui des IDE JetBrains pour Windows et Linux.
pub fn key_binding(mac_keys: &str, mac: bool) -> String {
    if mac {
        return mac_keys.to_owned();
    }
    let other = match mac_keys {
        "cmd-r" => "shift-f10",
        "cmd-j" => "ctrl-alt-j",
        "ctrl-shift-k" => "ctrl-y",
        "ctrl-cmd-g" => "ctrl-alt-shift-j",
        "ctrl-cmd-up" => "ctrl-alt-home",
        "cmd-shift-b" => "ctrl-shift-`",
        "cmd-alt-shift-up" => "alt-shift-up",
        "cmd-alt-shift-down" => "alt-shift-down",
        keys => return keys.replace("cmd", "ctrl"),
    };
    other.to_owned()
}

/// Un texte qui cite des raccourcis (menu, bulle, message), écrit avec les touches du système.
pub fn shortcut_label(text: &str, mac: bool) -> String {
    if mac {
        return text.to_owned();
    }
    // Les combinaisons qui changent de touches, avant la traduction signe à signe.
    let mut text = text.to_owned();
    for (from, to) in [
        ("⌥⇧⌘↑", "Alt+Maj+↑"),
        ("⌥⇧⌘↓", "Alt+Maj+↓"),
        ("⌃⌘G", "Ctrl+Alt+Maj+J"),
        ("⌃⌘↑", "Ctrl+Alt+Début"),
        ("⌃⇧K", "Ctrl+Y"),
        ("⇧⌘B", "Ctrl+Maj+`"),
        ("⌘R", "Maj+F10"),
        ("⌘J", "Ctrl+Alt+J"),
    ] {
        text = text.replace(from, to);
    }
    // Les signes qui se suivent forment une combinaison : « ⇧⌘A » s'écrit « Ctrl+Maj+A ».
    let mut out = String::new();
    let mut held: Vec<&str> = Vec::new();
    for c in text.chars() {
        let modifier = match c {
            '⌘' | '⌃' => Some("Ctrl"),
            '⌥' => Some("Alt"),
            '⇧' => Some("Maj"),
            _ => None,
        };
        if let Some(name) = modifier {
            if !held.contains(&name) {
                held.push(name);
            }
            continue;
        }
        if !held.is_empty() {
            held.sort_by_key(|k| ["Ctrl", "Alt", "Maj"].iter().position(|x| x == k));
            for name in held.drain(..) {
                out.push_str(name);
                out.push('+');
            }
        }
        match c {
            '⏎' | '↩' => out.push_str("Entrée"),
            other => out.push(other),
        }
    }
    out
}

/// Un chemin écrit avec des « / » partout, comme l'analyse des projets le lit. Windows les accepte aussi.
pub fn slashed(path: &std::path::Path) -> String {
    let text = path.to_string_lossy();
    if cfg!(windows) {
        text.replace('\\', "/")
    } else {
        text.into_owned()
    }
}

/// `canonicalize`, sans le préfixe `\\?\` que Windows ajoute et que la plupart des programmes refusent.
pub fn canonical(path: &std::path::Path) -> std::io::Result<std::path::PathBuf> {
    let full = path.canonicalize()?;
    if !cfg!(windows) {
        return Ok(full);
    }
    Ok(full
        .to_str()
        .map_or_else(|| full.clone(), |s| plain(s).into()))
}

fn plain(path: &str) -> String {
    match path.strip_prefix(r"\\?\UNC\") {
        Some(share) => format!(r"\\{share}"),
        None => path.strip_prefix(r"\\?\").unwrap_or(path).to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shortcuts_are_rewritten_outside_the_mac() {
        assert_eq!(key_binding("cmd-s", true), "cmd-s");
        assert_eq!(key_binding("cmd-s", false), "ctrl-s");
        assert_eq!(key_binding("alt-cmd-l", false), "alt-ctrl-l");
        // Ctrl+R lance déjà les tests : « Lancer » prend une autre touche.
        assert_eq!(key_binding("cmd-r", false), "shift-f10");
        assert_eq!(shortcut_label("⇧⌘A", true), "⇧⌘A");
        assert_eq!(shortcut_label("⇧⌘A", false), "Ctrl+Maj+A");
        assert_eq!(
            shortcut_label("Enregistrez (⌥⌘S) d'abord", false),
            "Enregistrez (Ctrl+Alt+S) d'abord"
        );
        assert_eq!(shortcut_label("Lancer (⌘R)", false), "Lancer (Maj+F10)");
        assert_eq!(shortcut_label("⌥⌘↩", false), "Ctrl+Alt+Entrée");
    }

    #[test]
    fn programs_are_found_under_their_windows_names() {
        let expected: &[&str] = if cfg!(windows) {
            &["npm.exe", "npm.cmd", "npm.bat"]
        } else {
            &["npm"]
        };
        assert_eq!(file_names("npm"), expected);
        assert_eq!(file_names("tool.sh"), ["tool.sh"]);
    }

    #[test]
    fn verbatim_windows_prefixes_are_removed() {
        assert_eq!(super::plain(r"\\?\C:\a"), r"C:\a");
        assert_eq!(
            super::plain(r"\\?\UNC\serveur\partage"),
            r"\\serveur\partage"
        );
        assert_eq!(super::plain("/a/b"), "/a/b");
    }
}

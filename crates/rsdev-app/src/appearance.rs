//! Le thème de Kiln et les icônes de fichiers.

use std::rc::Rc;

use gpui_kit::component::{ActiveTheme as _, Icon, Theme, ThemeMode, ThemeSet};
use gpui_kit::*;

/// Charge les thèmes clair et sombre, puis applique celui demandé.
pub fn init(dark: bool, cx: &mut App) {
    crate::grammars::register();
    // Le fichier est compilé dans l'application : un échec de lecture se voit aux tests.
    if let Ok(set) = serde_json::from_str::<ThemeSet>(include_str!("../themes/rsdev.json")) {
        for config in set.themes {
            let config = Rc::new(config);
            let theme = Theme::global_mut(cx);
            if config.mode.is_dark() {
                theme.dark_theme = config;
            } else {
                theme.light_theme = config;
            }
        }
    }
    set_dark(dark, cx);
}

pub fn set_dark(dark: bool, cx: &mut App) {
    let mode = if dark {
        ThemeMode::Dark
    } else {
        ThemeMode::Light
    };
    Theme::change(mode, None, cx);
}

/// La taille du code dans l'éditeur ; `None` garde celle du thème.
pub fn set_code_size(size: Option<f32>, cx: &mut App) {
    if let Some(size) = size {
        Theme::global_mut(cx).mono_font_size = px(size);
        cx.refresh_windows();
    }
}

/// La police du code ; `None` revient à celle du thème.
pub fn set_code_font(family: Option<&str>, cx: &mut App) {
    Theme::global_mut(cx).mono_font_family = family.unwrap_or(DEFAULT_MONO).to_owned().into();
    cx.refresh_windows();
}

/// La taille du texte de l'interface ; `None` revient à celle du thème.
pub fn set_ui_size(size: Option<f32>, cx: &mut App) {
    Theme::global_mut(cx).font_size = px(size.unwrap_or(DEFAULT_UI_SIZE));
    cx.refresh_windows();
}

const DEFAULT_MONO: &str = "Menlo";
const DEFAULT_UI_SIZE: f32 = 13.;

/// Une icône Lucide par son nom.
pub fn icon(name: &str) -> Icon {
    Icon::empty().path(format!("icons/{name}.svg"))
}

/// L'icône d'un fichier et sa couleur, d'après son nom.
pub fn file_icon(name: &str, cx: &App) -> Icon {
    let theme = cx.theme();
    let extension = name.rsplit_once('.').map_or("", |(_, e)| e);
    let (glyph, color) = match extension.to_ascii_lowercase().as_str() {
        "rs" => ("file-code", rgb(0xCF8E6D).into()),
        "ts" | "tsx" => ("file-code", theme.blue),
        "js" | "jsx" | "mjs" => ("file-code", theme.yellow),
        "java" | "kt" => ("file-code", theme.red),
        "c" | "h" | "cpp" | "hpp" | "go" | "py" | "swift" => ("file-code", theme.cyan),
        "html" | "css" | "scss" => ("code-xml", theme.magenta),
        "json" | "yml" | "yaml" => ("file-braces", theme.yellow),
        "toml" | "lock" => ("file-cog", theme.muted_foreground),
        "md" | "txt" => ("file-text", theme.blue),
        "sh" | "zsh" => ("file-terminal", theme.green),
        "png" | "jpg" | "jpeg" | "gif" | "svg" => ("file-image", theme.magenta),
        _ => ("file", theme.muted_foreground),
    };
    icon(glyph).text_color(color)
}

/// Un texte qui cite des raccourcis, écrit avec les touches du système.
pub fn keys(text: &str) -> SharedString {
    rsdev_core::platform::shortcut_label(text, cfg!(target_os = "macos")).into()
}

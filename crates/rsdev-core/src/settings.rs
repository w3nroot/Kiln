//! Les réglages de Kiln : la liste de ce qu'on peut régler, où chaque réglage se lit et s'écrit dans [`State`].
//!
//! La page Réglages est dessinée à partir de [`all`] : ajouter un réglage ici suffit à le rendre visible, cherchable et
//! enregistré. Les effets (thème, polices, éditeurs ouverts) sont appliqués par l'application.

use crate::state::State;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Category {
    Appearance,
    Editor,
    Performance,
    Quality,
    Security,
}

impl Category {
    pub const ALL: [Category; 5] = [
        Category::Appearance,
        Category::Editor,
        Category::Performance,
        Category::Quality,
        Category::Security,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Category::Appearance => "Apparence",
            Category::Editor => "Éditeur",
            Category::Performance => "Performances",
            Category::Quality => "Qualité du code",
            Category::Security => "Sécurité",
        }
    }
}

/// La forme du contrôle qui règle une valeur.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Toggle,
    /// Des valeurs prédéfinies : (valeur enregistrée, libellé).
    Choice(&'static [(&'static str, &'static str)]),
    /// Un entier borné, réglé par − et +.
    Number {
        min: i64,
        max: i64,
        step: i64,
        unit: &'static str,
    },
}

#[derive(Debug, Clone, Copy)]
pub struct Setting {
    pub id: &'static str,
    pub category: Category,
    pub label: &'static str,
    pub help: &'static str,
    pub kind: Kind,
    /// Des mots de plus pour la recherche (« wrap » pour le retour à la ligne).
    pub keywords: &'static str,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Value {
    Bool(bool),
    Number(i64),
    Text(String),
}

const THEMES: &[(&str, &str)] = &[
    ("dark", "Sombre"),
    ("light", "Clair"),
    ("system", "Système"),
];
const FONTS: &[(&str, &str)] = &[
    ("", "Par défaut"),
    ("Menlo", "Menlo"),
    ("Monaco", "Monaco"),
    ("SF Mono", "SF Mono"),
    ("Courier New", "Courier New"),
];
const EFFORTS: &[(&str, &str)] = &[
    ("normal", "Plein régime"),
    ("balanced", "Équilibré"),
    ("eco", "Économe"),
];
const TABS: &[(&str, &str)] = &[("2", "2"), ("4", "4"), ("8", "8")];

macro_rules! setting {
    ($id:literal, $cat:ident, $label:literal, $help:literal, $kind:expr, $kw:literal) => {
        Setting {
            id: $id,
            category: Category::$cat,
            label: $label,
            help: $help,
            kind: $kind,
            keywords: $kw,
        }
    };
}

const SETTINGS: &[Setting] = &[
    setting!(
        "theme",
        Appearance,
        "Thème",
        "Sombre « Braise », clair « Papier », ou celui du système",
        Kind::Choice(THEMES),
        "couleurs mode dark light"
    ),
    setting!(
        "code_font",
        Appearance,
        "Police du code",
        "Doit être installée sur la machine",
        Kind::Choice(FONTS),
        "font monospace"
    ),
    setting!(
        "code_size",
        Appearance,
        "Taille du code",
        "⌘+ et ⌘- dans l'éditeur",
        Kind::Number {
            min: 9,
            max: 28,
            step: 1,
            unit: "pt"
        },
        "zoom font"
    ),
    setting!(
        "ui_size",
        Appearance,
        "Taille de l'interface",
        "Menus, panneaux et barres",
        Kind::Number {
            min: 11,
            max: 18,
            step: 1,
            unit: "pt"
        },
        "zoom font texte"
    ),
    setting!(
        "hints",
        Appearance,
        "Types inférés dans le code",
        "Et noms de paramètres, donnés par le serveur de langage",
        Kind::Toggle,
        "inlay hints"
    ),
    setting!(
        "server_effort",
        Performance,
        "Effort des serveurs de langage",
        "Ce qu'ils prennent en cœurs et en mémoire pour analyser le projet : « Équilibré » laisse la moitié des cœurs à \
         l'éditeur, « Économe » ménage la batterie. Les limites par langage, plus bas, le remplacent ; « Auto » \
         laisse l'effort décider. Au prochain démarrage de chaque serveur",
        Kind::Choice(EFFORTS),
        "rust-analyzer indexation mémoire ram processeur cpu batterie énergie lent chauffe"
    ),
    setting!(
        "limit_rust-analyzer_threads",
        Performance,
        "Cœurs",
        "Ses fils d'analyse et de préchargement",
        Kind::Number {
            min: 0,
            max: 64,
            step: 1,
            unit: ""
        },
        "rust fils threads processeur cpu rust-analyzer rust"
    ),
    setting!(
        "limit_typescript_memory",
        Performance,
        "Mémoire",
        "Au-delà, le serveur s'arrête",
        Kind::Number {
            min: 0,
            max: 16384,
            step: 256,
            unit: "Mo"
        },
        "ram node typescript javascript tsserver typescript javascript"
    ),
    setting!(
        "limit_angular_memory",
        Performance,
        "Mémoire",
        "Au-delà, le serveur s'arrête",
        Kind::Number {
            min: 0,
            max: 16384,
            step: 256,
            unit: "Mo"
        },
        "ram node ngserver ngserver angular"
    ),
    setting!(
        "limit_vue_memory",
        Performance,
        "Mémoire",
        "Au-delà, le serveur s'arrête",
        Kind::Number {
            min: 0,
            max: 16384,
            step: 256,
            unit: "Mo"
        },
        "ram node vue"
    ),
    setting!(
        "limit_svelte_memory",
        Performance,
        "Mémoire",
        "Au-delà, le serveur s'arrête",
        Kind::Number {
            min: 0,
            max: 16384,
            step: 256,
            unit: "Mo"
        },
        "ram node svelte"
    ),
    setting!(
        "limit_pyright_memory",
        Performance,
        "Mémoire",
        "Au-delà, le serveur s'arrête",
        Kind::Number {
            min: 0,
            max: 16384,
            step: 256,
            unit: "Mo"
        },
        "ram node python pyright python"
    ),
    setting!(
        "limit_jdtls_memory",
        Performance,
        "Mémoire",
        "Tas maximal de la machine virtuelle",
        Kind::Number {
            min: 0,
            max: 16384,
            step: 256,
            unit: "Mo"
        },
        "ram heap xmx jvm java jdtls java"
    ),
    setting!(
        "limit_jdtls_threads",
        Performance,
        "Cœurs",
        "Ceux de la machine virtuelle",
        Kind::Number {
            min: 0,
            max: 64,
            step: 1,
            unit: ""
        },
        "fils threads processeur cpu java jdtls java"
    ),
    setting!(
        "limit_kotlin_memory",
        Performance,
        "Mémoire",
        "Tas maximal de la machine virtuelle",
        Kind::Number {
            min: 0,
            max: 16384,
            step: 256,
            unit: "Mo"
        },
        "ram heap xmx jvm kotlin"
    ),
    setting!(
        "limit_gopls_memory",
        Performance,
        "Mémoire",
        "Limite souple : Go libère plus souvent la mémoire au lieu de s'arrêter",
        Kind::Number {
            min: 0,
            max: 16384,
            step: 256,
            unit: "Mo"
        },
        "ram gomemlimit go gopls go"
    ),
    setting!(
        "limit_gopls_threads",
        Performance,
        "Cœurs",
        "GOMAXPROCS",
        Kind::Number {
            min: 0,
            max: 64,
            step: 1,
            unit: ""
        },
        "fils threads processeur cpu go gopls go"
    ),
    setting!(
        "limit_clangd_threads",
        Performance,
        "Cœurs",
        "Ses travailleurs, aussi pour l'index de fond",
        Kind::Number {
            min: 0,
            max: 64,
            step: 1,
            unit: ""
        },
        "fils threads processeur cpu c++ clangd c c++"
    ),
    setting!(
        "tab_size",
        Editor,
        "Largeur d'indentation",
        "Pour Tab, les retours à la ligne et le formatage par le serveur de langage",
        Kind::Choice(TABS),
        "tabulation espaces indent"
    ),
    setting!(
        "hard_tabs",
        Editor,
        "Indenter avec des tabulations",
        "Au lieu d'espaces",
        Kind::Toggle,
        "tab espaces"
    ),
    setting!(
        "soft_wrap",
        Editor,
        "Retour à la ligne automatique",
        "Les longues lignes passent à la ligne au lieu de défiler",
        Kind::Toggle,
        "wrap"
    ),
    setting!(
        "line_numbers",
        Editor,
        "Numéros de ligne",
        "Dans la marge de l'éditeur",
        Kind::Toggle,
        "gutter marge"
    ),
    setting!(
        "indent_guides",
        Editor,
        "Guides d'indentation",
        "Les traits verticaux qui suivent l'indentation",
        Kind::Toggle,
        "lignes verticales"
    ),
    setting!(
        "folding",
        Editor,
        "Repli du code",
        "Les flèches de la marge qui replient les blocs",
        Kind::Toggle,
        "fold plier"
    ),
    setting!(
        "whitespace",
        Editor,
        "Afficher les espaces",
        "Espaces et tabulations rendus visibles",
        Kind::Toggle,
        "invisible caracteres"
    ),
    setting!(
        "autosave",
        Editor,
        "Enregistrement automatique",
        "Quand la fenêtre perd la main",
        Kind::Toggle,
        "save sauvegarde"
    ),
    setting!(
        "format_on_save",
        Quality,
        "Formater à l'enregistrement",
        "Prettier, Biome, Ruff ou Black s'ils sont configurés, sinon le serveur de langage",
        Kind::Toggle,
        "prettier format"
    ),
    setting!(
        "fix_on_save",
        Quality,
        "Corriger à l'enregistrement",
        "Les corrections automatiques d'ESLint ou de Ruff, avant le formatage",
        Kind::Toggle,
        "eslint ruff fix"
    ),
    setting!(
        "lint",
        Quality,
        "Analyser avec le linter du projet",
        "ESLint ou Ruff : les problèmes sont soulignés dans l'éditeur",
        Kind::Toggle,
        "eslint ruff lint"
    ),
    setting!(
        "lint_on_type",
        Quality,
        "Analyser pendant la frappe",
        "Après une pause de frappe ; sinon seulement à l'ouverture et à l'enregistrement",
        Kind::Toggle,
        "eslint ruff lint"
    ),
    setting!(
        "lint_pause",
        Quality,
        "Pause avant d'analyser",
        "Le temps sans frappe qui déclenche l'analyse",
        Kind::Number {
            min: 200,
            max: 3000,
            step: 100,
            unit: "ms"
        },
        "delai debounce"
    ),
    setting!(
        "suggest_tools",
        Quality,
        "Proposer les outils manquants",
        "Signale à l'ouverture les outils de qualité et de sécurité que le projet n'a pas",
        Kind::Toggle,
        "propositions"
    ),
    setting!(
        "scan_on_open",
        Security,
        "Auditer à l'ouverture d'un projet",
        "Dépendances, licences, code, secrets et Docker, sur le disque, sans réseau",
        Kind::Toggle,
        "analyse"
    ),
    setting!(
        "security_marks",
        Security,
        "Souligner les constats dans l'éditeur",
        "Secrets, injections, mauvaises pratiques : rouge pour les graves, jaune pour les moyens",
        Kind::Toggle,
        "marques"
    ),
];

pub fn all() -> &'static [Setting] {
    SETTINGS
}

pub fn find(id: &str) -> Option<&'static Setting> {
    SETTINGS.iter().find(|s| s.id == id)
}

/// Sans accents ni majuscules, pour que « theme » trouve « Thème ».
fn fold(text: &str) -> String {
    text.chars()
        .flat_map(char::to_lowercase)
        .map(|c| match c {
            'à' | 'â' | 'ä' => 'a',
            'é' | 'è' | 'ê' | 'ë' => 'e',
            'î' | 'ï' => 'i',
            'ô' | 'ö' => 'o',
            'ù' | 'û' | 'ü' => 'u',
            'ç' => 'c',
            c => c,
        })
        .collect()
}

/// Le réglage répond-il à la recherche ? Tous les mots doivent se retrouver dans son nom, son aide ou ses mots-clés.
pub fn matches(setting: &Setting, query: &str) -> bool {
    let haystack = fold(&format!(
        "{} {} {} {}",
        setting.label,
        setting.help,
        setting.keywords,
        setting.category.label()
    ));
    fold(query)
        .split_whitespace()
        .all(|word| haystack.contains(word))
}

fn clamp(setting: &Setting, n: i64) -> i64 {
    match setting.kind {
        Kind::Number { min, max, .. } => n.clamp(min, max),
        _ => n,
    }
}

/// La clé d'un réglage de limite dans l'état (`jdtls.memory`), si c'en est un : `limit_<serveur>_<threads|memory>`.
fn limit_key(id: &str) -> Option<String> {
    let (server, kind) = id.strip_prefix("limit_")?.rsplit_once('_')?;
    matches!(kind, "threads" | "memory").then(|| format!("{server}.{kind}"))
}

/// Le langage d'un réglage de limite (« Java »), pour les regrouper dans l'écran des réglages.
pub fn group(setting: &Setting) -> Option<&'static str> {
    let key = limit_key(setting.id)?;
    let (server, _) = key.split_once('.')?;
    LANGUAGES
        .iter()
        .find(|(name, _)| *name == server)
        .map(|(_, label)| *label)
}

const LANGUAGES: &[(&str, &str)] = &[
    ("rust-analyzer", "Rust"),
    ("typescript", "TypeScript et JavaScript"),
    ("angular", "Angular"),
    ("vue", "Vue"),
    ("svelte", "Svelte"),
    ("pyright", "Python"),
    ("jdtls", "Java"),
    ("kotlin", "Kotlin"),
    ("gopls", "Go"),
    ("clangd", "C et C++"),
];

/// Les limites fixées à la main pour `server` ; 0 laisse l'effort décider.
pub fn limits_for(state: &State, server: &str) -> crate::lsp::effort::Limits {
    let get = |kind: &str| {
        state
            .server_limits
            .get(&format!("{server}.{kind}"))
            .copied()
            .unwrap_or(0)
    };
    crate::lsp::effort::Limits {
        threads: get("threads"),
        megabytes: get("memory"),
    }
}

/// La valeur actuelle d'un réglage.
pub fn get(state: &State, id: &str) -> Option<Value> {
    Some(match id {
        "theme" => Value::Text(
            if state.follow_system {
                "system"
            } else if state.light {
                "light"
            } else {
                "dark"
            }
            .to_owned(),
        ),
        "code_font" => Value::Text(state.font_family.clone().unwrap_or_default()),
        "code_size" => Value::Number(state.font_size.map_or(13, |s| s.round() as i64)),
        "ui_size" => Value::Number(state.ui_font_size.map_or(13, |s| s.round() as i64)),
        "hints" => Value::Bool(!state.hide_hints),
        "server_effort" => Value::Text(state.server_effort.clone()),
        id if limit_key(id).is_some() => {
            let key = limit_key(id)?;
            Value::Number(i64::from(
                state.server_limits.get(&key).copied().unwrap_or(0),
            ))
        }
        "tab_size" => Value::Text(state.tab_size.to_string()),
        "hard_tabs" => Value::Bool(state.hard_tabs),
        "soft_wrap" => Value::Bool(state.soft_wrap),
        "line_numbers" => Value::Bool(state.line_numbers),
        "indent_guides" => Value::Bool(state.indent_guides),
        "folding" => Value::Bool(state.folding),
        "whitespace" => Value::Bool(state.show_whitespace),
        "autosave" => Value::Bool(state.autosave),
        "format_on_save" => Value::Bool(state.format_on_save),
        "fix_on_save" => Value::Bool(state.fix_on_save),
        "lint" => Value::Bool(state.lint),
        "lint_on_type" => Value::Bool(state.lint_on_type),
        "lint_pause" => Value::Number(i64::from(state.lint_pause_ms)),
        "suggest_tools" => Value::Bool(state.suggest_tools),
        "scan_on_open" => Value::Bool(state.security_scan_on_open),
        "security_marks" => Value::Bool(state.security_marks),
        _ => return None,
    })
}

/// Écrit un réglage. Une valeur qui n'a pas la forme attendue, ou hors des bornes, est ramenée dans le permis ou refusée.
pub fn set(state: &mut State, id: &str, value: Value) -> Result<(), String> {
    let setting = find(id).ok_or_else(|| format!("réglage inconnu : {id}"))?;
    match (setting.kind, &value) {
        (Kind::Toggle, Value::Bool(_)) => {}
        (Kind::Number { .. }, Value::Number(_)) => {}
        (Kind::Choice(options), Value::Text(text)) if options.iter().any(|(v, _)| v == text) => {}
        _ => return Err(format!("valeur invalide pour {id}")),
    }
    match (id, value) {
        ("theme", Value::Text(t)) => {
            state.follow_system = t == "system";
            if t != "system" {
                state.light = t == "light";
            }
        }
        ("code_font", Value::Text(t)) => state.font_family = (!t.is_empty()).then_some(t),
        ("code_size", Value::Number(n)) => state.font_size = Some(clamp(setting, n) as f32),
        ("ui_size", Value::Number(n)) => state.ui_font_size = Some(clamp(setting, n) as f32),
        ("hints", Value::Bool(b)) => state.hide_hints = !b,
        ("server_effort", Value::Text(t)) => state.server_effort = t,
        (id, Value::Number(n)) if limit_key(id).is_some() => {
            let key = limit_key(id).ok_or_else(|| format!("réglage inconnu : {id}"))?;
            match clamp(setting, n) as u32 {
                0 => state.server_limits.remove(&key),
                limit => state.server_limits.insert(key, limit),
            };
        }
        ("tab_size", Value::Text(t)) => state.tab_size = t.parse().unwrap_or(4),
        ("hard_tabs", Value::Bool(b)) => state.hard_tabs = b,
        ("soft_wrap", Value::Bool(b)) => state.soft_wrap = b,
        ("line_numbers", Value::Bool(b)) => state.line_numbers = b,
        ("indent_guides", Value::Bool(b)) => state.indent_guides = b,
        ("folding", Value::Bool(b)) => state.folding = b,
        ("whitespace", Value::Bool(b)) => state.show_whitespace = b,
        ("autosave", Value::Bool(b)) => state.autosave = b,
        ("format_on_save", Value::Bool(b)) => state.format_on_save = b,
        ("fix_on_save", Value::Bool(b)) => state.fix_on_save = b,
        ("lint", Value::Bool(b)) => state.lint = b,
        ("lint_on_type", Value::Bool(b)) => state.lint_on_type = b,
        ("lint_pause", Value::Number(n)) => state.lint_pause_ms = clamp(setting, n) as u32,
        ("suggest_tools", Value::Bool(b)) => state.suggest_tools = b,
        ("scan_on_open", Value::Bool(b)) => state.security_scan_on_open = b,
        ("security_marks", Value::Bool(b)) => state.security_marks = b,
        _ => return Err(format!("valeur invalide pour {id}")),
    }
    Ok(())
}

/// Copie les réglages (et seulement eux) d'un état dans un autre : la mémoire est partagée entre fenêtres, qui
/// ne doivent s'échanger ni les projets ouverts ni les onglets.
pub fn copy(from: &State, to: &mut State) {
    to.light = from.light;
    to.follow_system = from.follow_system;
    to.font_family.clone_from(&from.font_family);
    to.font_size = from.font_size;
    to.ui_font_size = from.ui_font_size;
    to.hide_hints = from.hide_hints;
    to.server_effort.clone_from(&from.server_effort);
    to.server_limits.clone_from(&from.server_limits);
    to.tab_size = from.tab_size;
    to.hard_tabs = from.hard_tabs;
    to.soft_wrap = from.soft_wrap;
    to.line_numbers = from.line_numbers;
    to.indent_guides = from.indent_guides;
    to.folding = from.folding;
    to.show_whitespace = from.show_whitespace;
    to.autosave = from.autosave;
    to.format_on_save = from.format_on_save;
    to.fix_on_save = from.fix_on_save;
    to.lint = from.lint;
    to.lint_on_type = from.lint_on_type;
    to.lint_pause_ms = from.lint_pause_ms;
    to.suggest_tools = from.suggest_tools;
    to.security_scan_on_open = from.security_scan_on_open;
    to.security_marks = from.security_marks;
}

/// Remet tous les réglages à leur valeur d'origine, sans toucher aux projets, onglets ni sessions.
pub fn reset(state: &mut State) {
    let defaults = State::default();
    for setting in SETTINGS {
        if let Some(value) = get(&defaults, setting.id) {
            let _ = set(state, setting.id, value);
        }
    }
    state.font_size = None;
    state.ui_font_size = None;
    state.font_family = None;
    state.follow_system = false;
    state.light = false;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_limit_setting_belongs_to_a_known_server_and_reaches_its_limits() {
        let servers: Vec<_> = crate::lsp::SERVERS.iter().map(|s| s.name).collect();
        let mut state = State::default();
        let mut count = 0;
        for setting in all().iter().filter(|s| s.id.starts_with("limit_")) {
            let key =
                limit_key(setting.id).unwrap_or_else(|| panic!("{} : clé illisible", setting.id));
            let (server, kind) = key.split_once('.').unwrap();
            assert!(
                servers.contains(&server),
                "{server} n'est pas un serveur de Kiln"
            );
            set(&mut state, setting.id, Value::Number(8)).unwrap();
            let limits = limits_for(&state, server);
            let value = if kind == "threads" {
                limits.threads
            } else {
                limits.megabytes
            };
            assert_eq!(value, 8, "{}", setting.id);
            count += 1;
        }
        assert!(count >= 10, "des limites manquent : {count}");
        // Remettre à 0 efface la limite au lieu de la garder à 0.
        for setting in all().iter().filter(|s| s.id.starts_with("limit_")) {
            set(&mut state, setting.id, Value::Number(0)).unwrap();
        }
        assert!(state.server_limits.is_empty());
        assert_eq!(limits_for(&state, "jdtls"), Default::default());
    }

    #[test]
    fn every_setting_reads_back_what_was_written_and_stays_in_bounds() {
        let mut state = State::default();
        for setting in all() {
            let current = get(&state, setting.id)
                .unwrap_or_else(|| panic!("{} n'a pas de lecture", setting.id));
            let other = match (setting.kind, &current) {
                (Kind::Toggle, Value::Bool(b)) => Value::Bool(!b),
                (Kind::Choice(options), _) => Value::Text(options.last().unwrap().0.to_owned()),
                (Kind::Number { max, .. }, _) => Value::Number(max),
                _ => panic!("{} : valeur d'un autre genre que son contrôle", setting.id),
            };
            set(&mut state, setting.id, other.clone()).unwrap();
            assert_eq!(get(&state, setting.id), Some(other), "{}", setting.id);
        }
        set(&mut state, "lint_pause", Value::Number(1)).unwrap();
        assert_eq!(
            state.lint_pause_ms, 200,
            "une valeur trop basse est ramenée au minimum"
        );
        set(&mut state, "code_size", Value::Number(500)).unwrap();
        assert_eq!(state.font_size, Some(28.0));
        assert!(set(&mut state, "theme", Value::Text("neon".into())).is_err());
        assert!(set(&mut state, "soft_wrap", Value::Number(1)).is_err());
        assert!(set(&mut state, "inconnu", Value::Bool(true)).is_err());
    }

    #[test]
    fn the_theme_choice_keeps_the_last_fixed_theme_when_following_the_system() {
        let mut state = State::default();
        set(&mut state, "theme", Value::Text("light".into())).unwrap();
        set(&mut state, "theme", Value::Text("system".into())).unwrap();
        assert!(state.follow_system && state.light);
        assert_eq!(get(&state, "theme"), Some(Value::Text("system".into())));
        set(&mut state, "theme", Value::Text("dark".into())).unwrap();
        assert!(!state.follow_system && !state.light);
    }

    #[test]
    fn search_ignores_accents_and_case_and_needs_every_word() {
        let by = |q: &str| -> Vec<&str> {
            all()
                .iter()
                .filter(|s| matches(s, q))
                .map(|s| s.id)
                .collect()
        };
        assert!(by("theme").contains(&"theme"), "« theme » trouve « Thème »");
        assert!(by("WRAP").contains(&"soft_wrap"), "un mot-clé suffit");
        assert_eq!(
            by("eslint pause"),
            ["lint_on_type"],
            "tous les mots doivent se retrouver"
        );
        assert!(by("secu").contains(&"scan_on_open"), "la catégorie compte");
        assert!(by("zzz").is_empty());
        assert_eq!(by("").len(), all().len(), "une recherche vide garde tout");
    }

    #[test]
    fn resetting_restores_the_defaults_but_keeps_projects_and_sessions() {
        let mut state = State::default();
        state.recent.push("/p".into());
        for (id, value) in [
            ("soft_wrap", Value::Bool(true)),
            ("tab_size", Value::Text("8".into())),
            ("theme", Value::Text("light".into())),
        ] {
            set(&mut state, id, value).unwrap();
        }
        state.font_size = Some(20.0);
        reset(&mut state);
        let mut expected = State::default();
        expected.recent.push("/p".into());
        assert_eq!(state, expected);
    }

    #[test]
    fn copying_settings_leaves_projects_and_sessions_alone() {
        let mut from = State::default();
        set(&mut from, "soft_wrap", Value::Bool(true)).unwrap();
        set(&mut from, "lint_pause", Value::Number(1500)).unwrap();
        set(&mut from, "code_font", Value::Text("Monaco".into())).unwrap();
        from.recent.push("/autre".into());
        let mut to = State::default();
        to.recent.push("/mien".into());
        copy(&from, &mut to);
        assert!(to.soft_wrap && to.lint_pause_ms == 1500);
        assert_eq!(to.font_family.as_deref(), Some("Monaco"));
        assert_eq!(
            to.recent,
            [std::path::PathBuf::from("/mien")],
            "les projets ne se copient pas"
        );
    }

    #[test]
    fn ids_are_unique() {
        let mut ids: Vec<_> = all().iter().map(|s| s.id).collect();
        ids.sort_unstable();
        let before = ids.len();
        ids.dedup();
        assert_eq!(before, ids.len());
    }
}

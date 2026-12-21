//! Créer en un geste un composant, un service, une classe… en suivant les habitudes du projet : les réglages des
//! outils (`angular.json`) et, à défaut, la manière dont les fichiers déjà là sont écrits.

mod angular;
mod custom;
mod existing;
mod jvm;
mod native;
mod specs;
mod web;

pub use custom::{custom_plan, custom_templates};
pub use existing::{test_for, testable};

#[cfg(test)]
mod tests;

use std::{
    fs,
    path::{Path, PathBuf},
};

use crate::stack::{Stack, Tech};

/// Ce que l'on peut créer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    AngularComponent,
    AngularPage,
    AngularService,
    AngularDirective,
    AngularPipe,
    AngularGuard,
    AngularInterceptor,
    AngularModel,
    ReactComponent,
    ReactHook,
    VueComponent,
    VueComposable,
    SvelteComponent,
    NestModule,
    NestController,
    NestService,
    TypeScriptClass,
    TypeScriptInterface,
    JavaClass,
    JavaInterface,
    JavaRecord,
    JavaEnum,
    JavaTest,
    SpringController,
    SpringService,
    SpringRepository,
    SpringEntity,
    KotlinClass,
    KotlinDataClass,
    KotlinInterface,
    RustModule,
    GoFile,
    PythonModule,
    PythonClass,
}

impl Kind {
    const ALL: [Kind; 34] = [
        Kind::AngularComponent,
        Kind::AngularPage,
        Kind::AngularService,
        Kind::AngularDirective,
        Kind::AngularPipe,
        Kind::AngularGuard,
        Kind::AngularInterceptor,
        Kind::AngularModel,
        Kind::ReactComponent,
        Kind::ReactHook,
        Kind::VueComponent,
        Kind::VueComposable,
        Kind::SvelteComponent,
        Kind::NestModule,
        Kind::NestController,
        Kind::NestService,
        Kind::TypeScriptClass,
        Kind::TypeScriptInterface,
        Kind::JavaClass,
        Kind::JavaInterface,
        Kind::JavaRecord,
        Kind::JavaEnum,
        Kind::JavaTest,
        Kind::SpringController,
        Kind::SpringService,
        Kind::SpringRepository,
        Kind::SpringEntity,
        Kind::KotlinClass,
        Kind::KotlinDataClass,
        Kind::KotlinInterface,
        Kind::RustModule,
        Kind::GoFile,
        Kind::PythonModule,
        Kind::PythonClass,
    ];

    /// Un identifiant stable, pour les menus et la palette.
    pub fn id(self) -> String {
        format!("{self:?}")
    }

    pub fn from_id(id: &str) -> Option<Kind> {
        Kind::ALL.into_iter().find(|kind| kind.id() == id)
    }

    /// Le nom de la famille (sous-menu) et celui de l'élément.
    pub fn names(self) -> (&'static str, &'static str) {
        match self {
            Kind::AngularComponent => ("Angular", "Composant"),
            Kind::AngularPage => ("Angular", "Page avec sa route"),
            Kind::AngularService => ("Angular", "Service"),
            Kind::AngularDirective => ("Angular", "Directive"),
            Kind::AngularPipe => ("Angular", "Pipe"),
            Kind::AngularGuard => ("Angular", "Garde de route"),
            Kind::AngularInterceptor => ("Angular", "Intercepteur HTTP"),
            Kind::AngularModel => ("Angular", "Modèle (interface)"),
            Kind::ReactComponent => ("React", "Composant"),
            Kind::ReactHook => ("React", "Hook"),
            Kind::VueComponent => ("Vue", "Composant"),
            Kind::VueComposable => ("Vue", "Composable"),
            Kind::SvelteComponent => ("Svelte", "Composant"),
            Kind::NestModule => ("NestJS", "Module"),
            Kind::NestController => ("NestJS", "Contrôleur"),
            Kind::NestService => ("NestJS", "Service"),
            Kind::TypeScriptClass => ("TypeScript", "Classe"),
            Kind::TypeScriptInterface => ("TypeScript", "Interface"),
            Kind::JavaClass => ("Java", "Classe"),
            Kind::JavaInterface => ("Java", "Interface"),
            Kind::JavaRecord => ("Java", "Record"),
            Kind::JavaEnum => ("Java", "Énumération"),
            Kind::JavaTest => ("Java", "Test JUnit"),
            Kind::SpringController => ("Spring", "Contrôleur REST"),
            Kind::SpringService => ("Spring", "Service"),
            Kind::SpringRepository => ("Spring", "Repository JPA"),
            Kind::SpringEntity => ("Spring", "Entité JPA"),
            Kind::KotlinClass => ("Kotlin", "Classe"),
            Kind::KotlinDataClass => ("Kotlin", "Data class"),
            Kind::KotlinInterface => ("Kotlin", "Interface"),
            Kind::RustModule => ("Rust", "Module"),
            Kind::GoFile => ("Go", "Fichier et son test"),
            Kind::PythonModule => ("Python", "Module"),
            Kind::PythonClass => ("Python", "Classe"),
        }
    }

    /// « composant Angular », pour les invites.
    pub fn described(self) -> String {
        let (family, item) = self.names();
        format!("{item} {family}")
    }
}

/// Ce que l'on peut créer dans `dir`, d'après les technologies qui s'y appliquent.
pub fn kinds(stack: &Stack, dir: &Path) -> Vec<Kind> {
    let techs = stack.techs_for(dir);
    let has = |tech| techs.contains(&tech);
    let mut kinds = Vec::new();
    if has(Tech::Angular) {
        kinds.extend([
            Kind::AngularComponent,
            Kind::AngularPage,
            Kind::AngularService,
            Kind::AngularDirective,
            Kind::AngularPipe,
            Kind::AngularGuard,
            Kind::AngularInterceptor,
            Kind::AngularModel,
        ]);
    }
    if has(Tech::React) {
        kinds.extend([Kind::ReactComponent, Kind::ReactHook]);
    }
    if has(Tech::Vue) {
        kinds.extend([Kind::VueComponent, Kind::VueComposable]);
    }
    if has(Tech::Svelte) {
        kinds.push(Kind::SvelteComponent);
    }
    if has(Tech::Nest) {
        kinds.extend([Kind::NestModule, Kind::NestController, Kind::NestService]);
    }
    if has(Tech::TypeScript) {
        kinds.extend([Kind::TypeScriptClass, Kind::TypeScriptInterface]);
    }
    if has(Tech::Java) {
        if has(Tech::SpringBoot) {
            kinds.extend([
                Kind::SpringController,
                Kind::SpringService,
                Kind::SpringRepository,
                Kind::SpringEntity,
            ]);
        }
        kinds.extend([
            Kind::JavaClass,
            Kind::JavaInterface,
            Kind::JavaRecord,
            Kind::JavaEnum,
            Kind::JavaTest,
        ]);
    }
    if has(Tech::Kotlin) {
        kinds.extend([
            Kind::KotlinClass,
            Kind::KotlinDataClass,
            Kind::KotlinInterface,
        ]);
    }
    if has(Tech::Rust) {
        kinds.push(Kind::RustModule);
    }
    if has(Tech::Go) {
        kinds.push(Kind::GoFile);
    }
    if has(Tech::Python) {
        kinds.extend([Kind::PythonModule, Kind::PythonClass]);
    }
    kinds
}

/// Ce qui va être écrit : des fichiers nouveaux, des fichiers existants à compléter, et celui à ouvrir.
#[derive(Clone, Debug, Default)]
pub struct Plan {
    pub create: Vec<(PathBuf, String)>,
    pub edit: Vec<(PathBuf, String)>,
    pub open: PathBuf,
    /// L'outil pour lequel les tests sont écrits, quand il y en a.
    pub tested: Option<String>,
}

impl Plan {
    fn file(&mut self, path: PathBuf, content: String) {
        if self.create.is_empty() {
            self.open = path.clone();
        }
        self.create.push((path, content));
    }

    /// Un test déjà écrit est gardé tel quel : il ne fait pas échouer la création.
    fn test(&mut self, path: PathBuf, content: String, framework: &str) {
        if path.exists() {
            return;
        }
        self.create.push((path, content));
        self.tested = Some(framework.to_owned());
    }
}

/// Un nom découpé en mots, quelle que soit la façon dont il a été saisi.
#[derive(Clone, Debug)]
pub(crate) struct Name {
    words: Vec<String>,
}

impl Name {
    pub(crate) fn new(text: &str) -> Name {
        let mut words: Vec<String> = Vec::new();
        let chars: Vec<char> = text.chars().collect();
        let mut word = String::new();
        for (i, &c) in chars.iter().enumerate() {
            if !c.is_alphanumeric() {
                if !word.is_empty() {
                    words.push(std::mem::take(&mut word));
                }
                continue;
            }
            // « userProfile » et « HTTPClient » : un mot commence à la majuscule.
            let starts = c.is_uppercase()
                && i > 0
                && (chars[i - 1].is_lowercase()
                    || chars[i - 1].is_numeric()
                    || (chars[i - 1].is_uppercase()
                        && chars.get(i + 1).is_some_and(|n| n.is_lowercase())));
            if starts && !word.is_empty() {
                words.push(std::mem::take(&mut word));
            }
            word.extend(c.to_lowercase());
        }
        if !word.is_empty() {
            words.push(word);
        }
        Name { words }
    }

    /// Sans le suffixe que le modèle ajoutera : « UserService » comme « user » donnent `UserService`.
    pub(crate) fn without(mut self, suffix: &str) -> Name {
        let suffix = Name::new(suffix).words;
        if self.words.len() > suffix.len() && self.words.ends_with(&suffix) {
            self.words.truncate(self.words.len() - suffix.len());
        }
        self
    }

    pub(crate) fn pascal(&self) -> String {
        self.words.iter().map(|w| capitalized(w)).collect()
    }

    pub(crate) fn camel(&self) -> String {
        let mut words = self.words.iter();
        let first = words.next().cloned().unwrap_or_default();
        first + &words.map(|w| capitalized(w)).collect::<String>()
    }

    pub(crate) fn kebab(&self) -> String {
        self.words.join("-")
    }

    pub(crate) fn snake(&self) -> String {
        self.words.join("_")
    }
}

fn capitalized(word: &str) -> String {
    let mut chars = word.chars();
    chars
        .next()
        .map_or_else(String::new, |c| c.to_uppercase().chain(chars).collect())
}

/// Ajoute `class` au tableau `key` (`declarations`, `providers`, `imports`…) d'un module, avec son import.
/// `None` si le tableau n'y est pas et qu'on ne peut pas l'ajouter à `@Module({`.
pub(crate) fn register(text: &str, key: &str, class: &str, from: &str) -> Option<String> {
    let list = regex::Regex::new(&format!(r"\b{key}\s*:\s*\[")).ok()?;
    let mut updated = if let Some(found) = list.find(text) {
        let rest = text[found.end()..].trim_start();
        let separator = if rest.starts_with(']') { "" } else { ", " };
        format!(
            "{}{class}{separator}{}",
            &text[..found.end()],
            &text[found.end()..]
        )
    } else {
        let start = text.find("@Module({")? + "@Module({".len();
        let rest = &text[start..];
        let closing = if rest.trim_start().starts_with('}') {
            "\n"
        } else {
            ""
        };
        format!(
            "{}\n  {key}: [{class}],{closing}{}",
            &text[..start],
            rest.trim_start_matches([' ', '\t'])
        )
    };
    add_import(&mut updated, class, from);
    Some(updated)
}

/// Écrit l'import après le dernier déjà là.
pub(crate) fn add_import(text: &mut String, symbol: &str, from: &str) {
    let import = format!("import {{ {symbol} }} from '{from}';\n");
    let at = text
        .match_indices("\nimport ")
        .last()
        .map(|(i, _)| i + 1)
        .or_else(|| text.starts_with("import ").then_some(0))
        .and_then(|start| text[start..].find(";\n").map(|end| start + end + 2))
        .unwrap_or(0);
    text.insert_str(at, &import);
}

/// Le chemin d'import de `target` (sans extension) depuis le fichier `from`.
pub(crate) fn relative_import(from: &Path, target: &Path) -> String {
    let base: Vec<_> = from
        .parent()
        .map(|p| p.components().collect())
        .unwrap_or_default();
    let wanted: Vec<_> = target.components().collect();
    let common = base.iter().zip(&wanted).take_while(|(a, b)| a == b).count();
    let up = "../".repeat(base.len() - common);
    let down = wanted[common..]
        .iter()
        .map(|c| c.as_os_str().to_string_lossy())
        .collect::<Vec<_>>()
        .join("/");
    if up.is_empty() {
        format!("./{down}")
    } else {
        format!("{up}{down}")
    }
}

/// Ce dont chaque modèle a besoin.
pub(crate) struct Context<'a> {
    pub(crate) stack: &'a Stack,
    /// Le dossier du menu, augmenté des sous-dossiers écrits dans le nom.
    pub(crate) dir: PathBuf,
    /// La racine du module qui contient ce dossier.
    pub(crate) module: PathBuf,
    /// Le dernier segment de ce qui a été saisi.
    pub(crate) raw: String,
}

impl Context<'_> {
    /// Les fichiers du module dont le chemin vérifie `keep`, avec leur texte (les 60 premiers).
    pub(crate) fn samples(&self, keep: impl Fn(&str) -> bool) -> Vec<(PathBuf, String)> {
        self.paths()
            .filter(|p| keep(&crate::platform::slashed(p)))
            .filter_map(|p| Some((p.clone(), fs::read_to_string(&p).ok()?)))
            .take(60)
            .collect()
    }

    /// Les fichiers du module, chemins absolus.
    pub(crate) fn paths(&self) -> impl Iterator<Item = PathBuf> + '_ {
        self.stack
            .files
            .iter()
            .map(|f| self.stack.root.join(f))
            .filter(|p| p.starts_with(&self.module))
    }

    pub(crate) fn name(&self) -> Name {
        Name::new(&self.raw)
    }
}

/// Prépare la création de `kind` nommé `input` dans `dir`. `input` peut contenir des sous-dossiers
/// (`shared/user-card`) ; pour Java et Kotlin, des sous-paquets (`dto.UserDto`).
pub fn plan(stack: &Stack, kind: Kind, dir: &Path, input: &str) -> Result<Plan, String> {
    let dotted = matches!(kind.names().0, "Java" | "Spring" | "Kotlin");
    let (dir, raw) = named(dir, input, dotted)?;
    let module = stack
        .module_for(&dir)
        .map_or_else(|| stack.root.clone(), |m| m.dir.clone());
    let context = Context {
        stack,
        dir,
        module,
        raw,
    };
    let plan = match kind.names().0 {
        "Angular" => angular::plan(&context, kind),
        "Java" | "Spring" | "Kotlin" => jvm::plan(&context, kind),
        "Rust" | "Go" | "Python" => native::plan(&context, kind),
        _ => web::plan(&context, kind),
    }?;
    unused(plan, &stack.root)
}

/// Refuse un plan qui créerait un fichier déjà là.
fn unused(plan: Plan, root: &Path) -> Result<Plan, String> {
    if let Some((path, _)) = plan.create.iter().find(|(p, _)| p.exists()) {
        let shown = path.strip_prefix(root).unwrap_or(path);
        return Err(format!("{} existe déjà", shown.display()));
    }
    Ok(plan)
}

/// Vérifie ce qui a été saisi, et le découpe en dossier et nom.
fn named(dir: &Path, input: &str, dotted: bool) -> Result<(PathBuf, String), String> {
    let input = input.trim();
    let normalized = if dotted {
        input.replace('.', "/")
    } else {
        input.to_owned()
    };
    let mut parts: Vec<&str> = normalized.split('/').filter(|p| !p.is_empty()).collect();
    let raw = parts.pop().ok_or("Donnez un nom")?;
    let allowed = |part: &&str| {
        *part != ".."
            && *part != "."
            && part
                .chars()
                .all(|c| c.is_alphanumeric() || "-_. ".contains(c))
    };
    if !parts.iter().all(allowed) || !allowed(&raw) || normalized.starts_with('/') {
        return Err(format!("« {input} » n'est pas un nom utilisable"));
    }
    if Name::new(raw).words.is_empty() || Name::new(raw).pascal().starts_with(char::is_numeric) {
        return Err(format!("« {raw} » doit commencer par une lettre"));
    }
    let dir = parts.iter().fold(dir.to_path_buf(), |d, p| d.join(p));
    Ok((dir, raw.to_owned()))
}

/// Écrit ce que le plan prévoit, sans rien écraser.
pub fn apply(plan: &Plan) -> Result<(), String> {
    let failed = |path: &Path, error: std::io::Error| format!("{} : {error}", path.display());
    for (path, content) in &plan.create {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|e| failed(path, e))?;
        }
        let mut file = fs::File::create_new(path).map_err(|e| failed(path, e))?;
        std::io::Write::write_all(&mut file, content.as_bytes()).map_err(|e| failed(path, e))?;
    }
    for (path, content) in &plan.edit {
        fs::write(path, content).map_err(|e| failed(path, e))?;
    }
    Ok(())
}

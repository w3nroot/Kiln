//! Les langages et les cadres d'un projet, module par module : ce qu'annoncent les manifestes (`Cargo.toml`,
//! `package.json`, `pom.xml`…), les fichiers de configuration (`angular.json`, `tsconfig.json`…) et les extensions.
//! Un module est un dossier qui porte un manifeste ; il y en a plusieurs dans un monorepo, ou dans un dossier qui
//! réunit plusieurs dépôts.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
};

use serde_json::Value;

use crate::search;

/// Une technologie reconnue. L'ordre des variantes est celui de l'affichage : les cadres avant leurs langages.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Tech {
    Angular,
    Next,
    React,
    Nuxt,
    Vue,
    Svelte,
    Nest,
    SpringBoot,
    Quarkus,
    Django,
    FastApi,
    Flask,
    Laravel,
    Symfony,
    Java,
    Kotlin,
    Rust,
    Go,
    Python,
    Php,
    CSharp,
    Swift,
    TypeScript,
    JavaScript,
    Node,
}

impl Tech {
    pub fn label(self) -> &'static str {
        match self {
            Tech::Angular => "Angular",
            Tech::Next => "Next.js",
            Tech::React => "React",
            Tech::Nuxt => "Nuxt",
            Tech::Vue => "Vue",
            Tech::Svelte => "Svelte",
            Tech::Nest => "NestJS",
            Tech::SpringBoot => "Spring Boot",
            Tech::Quarkus => "Quarkus",
            Tech::Django => "Django",
            Tech::FastApi => "FastAPI",
            Tech::Flask => "Flask",
            Tech::Laravel => "Laravel",
            Tech::Symfony => "Symfony",
            Tech::Java => "Java",
            Tech::Kotlin => "Kotlin",
            Tech::Rust => "Rust",
            Tech::Go => "Go",
            Tech::Python => "Python",
            Tech::Php => "PHP",
            Tech::CSharp => "C#",
            Tech::Swift => "Swift",
            Tech::TypeScript => "TypeScript",
            Tech::JavaScript => "JavaScript",
            Tech::Node => "Node.js",
        }
    }

    /// Un cadre d'interface ou de serveur en JavaScript, qu'un sous-dossier sans le sien hérite.
    fn is_js_framework(self) -> bool {
        matches!(
            self,
            Tech::Angular
                | Tech::Next
                | Tech::React
                | Tech::Nuxt
                | Tech::Vue
                | Tech::Svelte
                | Tech::Nest
        )
    }
}

#[derive(Clone, Debug)]
pub struct Module {
    /// Chemin absolu du dossier qui porte le manifeste.
    pub dir: PathBuf,
    pub name: String,
    pub techs: BTreeSet<Tech>,
}

impl Module {
    /// « Angular · TypeScript ».
    pub fn label(&self) -> String {
        let labels: Vec<&str> = self.techs.iter().map(|t| t.label()).collect();
        labels.join(" · ")
    }
}

#[derive(Clone, Debug, Default)]
pub struct Stack {
    pub root: PathBuf,
    /// Triés par chemin : la racine d'abord.
    pub modules: Vec<Module>,
    /// Les langages et leur nombre de fichiers, du plus présent au moins présent.
    pub languages: Vec<(Tech, usize)>,
    /// Les fichiers du projet, chemins relatifs à la racine.
    pub files: Vec<String>,
}

impl Stack {
    /// Le module le plus proche qui contient `dir` (ou est `dir`).
    pub fn module_for(&self, dir: &Path) -> Option<&Module> {
        self.modules
            .iter()
            .filter(|m| dir.starts_with(&m.dir))
            .max_by_key(|m| m.dir.components().count())
    }

    pub fn module_at(&self, dir: &Path) -> Option<&Module> {
        self.modules.iter().find(|m| m.dir == dir)
    }

    /// Les technologies qui s'appliquent à un dossier : celles de son module ; une bibliothèque JavaScript sans cadre
    /// déclaré hérite de celui d'un module parent. Sans aucun manifeste dans le projet, les langages présents.
    pub fn techs_for(&self, dir: &Path) -> BTreeSet<Tech> {
        let Some(module) = self.module_for(dir) else {
            return if self.modules.is_empty() {
                self.languages.iter().map(|(tech, _)| *tech).collect()
            } else {
                BTreeSet::new()
            };
        };
        let mut techs = module.techs.clone();
        let javascript = [Tech::Node, Tech::TypeScript, Tech::JavaScript]
            .iter()
            .any(|t| techs.contains(t));
        if javascript && !techs.iter().any(|t| t.is_js_framework()) {
            let inherited: Vec<Tech> = self
                .modules
                .iter()
                .filter(|m| module.dir.starts_with(&m.dir) && m.dir != module.dir)
                .flat_map(|m| m.techs.iter().copied())
                .filter(|t| t.is_js_framework() || *t == Tech::TypeScript)
                .collect();
            techs.extend(inherited);
        }
        techs
    }

    /// Tout ce que le projet contient.
    pub fn all(&self) -> BTreeSet<Tech> {
        self.modules
            .iter()
            .flat_map(|m| m.techs.iter().copied())
            .chain(self.languages.iter().map(|(tech, _)| *tech))
            .collect()
    }
}

/// Les dépendances d'un `package.json`, de tous ordres.
pub(crate) fn package_dependencies(json: &Value) -> BTreeMap<String, String> {
    ["dependencies", "devDependencies", "peerDependencies"]
        .iter()
        .filter_map(|key| json.get(*key)?.as_object())
        .flat_map(|map| map.iter())
        .map(|(name, version)| (name.clone(), version.as_str().unwrap_or("").to_owned()))
        .collect()
}

fn javascript_techs(json: &Value, techs: &mut BTreeSet<Tech>) {
    let dependencies = package_dependencies(json);
    let has = |name: &str| dependencies.contains_key(name);
    let found = [
        (has("@angular/core"), Tech::Angular),
        (has("next"), Tech::Next),
        (has("react") || has("react-native"), Tech::React),
        (has("nuxt"), Tech::Nuxt),
        (has("vue") || has("nuxt"), Tech::Vue),
        (has("svelte"), Tech::Svelte),
        (has("@nestjs/core"), Tech::Nest),
    ];
    techs.extend(found.iter().filter(|f| f.0).map(|f| f.1));
    if has("typescript") || has("@angular/core") {
        techs.insert(Tech::TypeScript);
    } else {
        techs.insert(Tech::JavaScript);
    }
    if !techs.iter().any(|t| t.is_js_framework()) {
        techs.insert(Tech::Node);
    }
}

/// Le texte entre les balises `<tag>` et `</tag>`, la première fois.
fn xml_value<'a>(text: &'a str, tag: &str) -> Option<&'a str> {
    let start = text.find(&format!("<{tag}>"))? + tag.len() + 2;
    let end = text[start..].find(&format!("</{tag}>"))?;
    Some(text[start..start + end].trim())
}

/// Les fichiers dont le changement peut changer ce que la détection trouve.
pub fn is_manifest(file: &str) -> bool {
    matches!(
        file,
        "Cargo.toml"
            | "package.json"
            | "angular.json"
            | "project.json"
            | "tsconfig.json"
            | "pom.xml"
            | "build.gradle"
            | "build.gradle.kts"
            | "go.mod"
            | "pyproject.toml"
            | "requirements.txt"
            | "setup.py"
            | "Pipfile"
            | "composer.json"
            | "Package.swift"
    ) || file.ends_with(".csproj")
}

/// Ce qu'un fichier dit de son dossier : des technologies et, parfois, le nom du module.
fn manifest(path: &Path, file: &str) -> Option<(BTreeSet<Tech>, Option<String>)> {
    let read = || fs::read_to_string(path).unwrap_or_default();
    let json = || serde_json::from_str::<Value>(&read()).unwrap_or(Value::Null);
    let mut techs = BTreeSet::new();
    let mut name = None;
    match file {
        "Cargo.toml" => {
            techs.insert(Tech::Rust);
            name = read()
                .parse::<toml::Table>()
                .ok()
                .and_then(|t| Some(t.get("package")?.get("name")?.as_str()?.to_owned()));
        }
        "package.json" => {
            let json = json();
            javascript_techs(&json, &mut techs);
            name = json["name"].as_str().map(str::to_owned);
        }
        "angular.json" => {
            techs.extend([Tech::Angular, Tech::TypeScript]);
        }
        // Un projet Nx : ses cibles disent avec quoi il se construit.
        "project.json" => {
            let text = read();
            let json = json();
            if text.contains("@angular") || text.contains("@nx/angular") {
                techs.extend([Tech::Angular, Tech::TypeScript]);
            } else if text.contains("@nx/react") {
                techs.extend([Tech::React, Tech::TypeScript]);
            } else if text.contains("@nx/nest") {
                techs.extend([Tech::Nest, Tech::TypeScript]);
            } else if json.get("targets").is_some() || json.get("projectType").is_some() {
                techs.insert(Tech::TypeScript);
            }
            name = json["name"].as_str().map(str::to_owned);
        }
        "tsconfig.json" => {
            techs.insert(Tech::TypeScript);
        }
        "pom.xml" => {
            let text = read();
            techs.insert(Tech::Java);
            if text.contains("kotlin") {
                techs.insert(Tech::Kotlin);
            }
            if text.contains("spring-boot") {
                techs.insert(Tech::SpringBoot);
            }
            if text.contains("quarkus") {
                techs.insert(Tech::Quarkus);
            }
            // Le nom du module, pas celui de son parent.
            let own = match (text.find("<parent>"), text.find("</parent>")) {
                (Some(start), Some(end)) if start < end => {
                    format!("{}{}", &text[..start], &text[end..])
                }
                _ => text.clone(),
            };
            name = xml_value(&own, "artifactId").map(str::to_owned);
        }
        "build.gradle" | "build.gradle.kts" => {
            let text = read();
            techs.insert(Tech::Java);
            if text.contains("kotlin(") || text.contains("org.jetbrains.kotlin") {
                techs.insert(Tech::Kotlin);
            }
            if text.contains("org.springframework.boot") {
                techs.insert(Tech::SpringBoot);
            }
            if text.contains("quarkus") {
                techs.insert(Tech::Quarkus);
            }
        }
        "go.mod" => {
            techs.insert(Tech::Go);
            name = read()
                .lines()
                .find_map(|l| l.strip_prefix("module "))
                .and_then(|m| m.trim().rsplit('/').next())
                .map(str::to_owned);
        }
        "pyproject.toml" | "requirements.txt" | "setup.py" | "Pipfile" => {
            let text = read().to_lowercase();
            techs.insert(Tech::Python);
            for (needle, tech) in [
                ("django", Tech::Django),
                ("fastapi", Tech::FastApi),
                ("flask", Tech::Flask),
            ] {
                if text.contains(needle) {
                    techs.insert(tech);
                }
            }
        }
        "composer.json" => {
            let text = read();
            techs.insert(Tech::Php);
            if text.contains("laravel/framework") {
                techs.insert(Tech::Laravel);
            }
            if text.contains("symfony/") {
                techs.insert(Tech::Symfony);
            }
        }
        "Package.swift" => {
            techs.insert(Tech::Swift);
        }
        _ if file.ends_with(".csproj") => {
            techs.insert(Tech::CSharp);
            name = file.strip_suffix(".csproj").map(str::to_owned);
        }
        _ => return None,
    }
    (!techs.is_empty()).then_some((techs, name))
}

fn language_of(file: &str) -> Option<Tech> {
    Some(match file.rsplit_once('.')?.1 {
        "rs" => Tech::Rust,
        "java" => Tech::Java,
        "kt" => Tech::Kotlin,
        "ts" | "tsx" | "mts" | "cts" => Tech::TypeScript,
        "js" | "jsx" | "mjs" | "cjs" => Tech::JavaScript,
        "vue" => Tech::Vue,
        "svelte" => Tech::Svelte,
        "py" => Tech::Python,
        "go" => Tech::Go,
        "php" => Tech::Php,
        "cs" => Tech::CSharp,
        "swift" => Tech::Swift,
        _ => return None,
    })
}

/// Une sortie de compilation ou des dépendances copiées, même sans `.gitignore` : `target` à côté d'un `pom.xml`,
/// `dist` à côté d'un `package.json`… Le nom seul ne suffit pas : ce peut être un paquet du code.
fn is_generated(root: &Path, relative: &str) -> bool {
    let mut parent = root.to_path_buf();
    for segment in relative.split('/') {
        let beside = |names: &[&str]| names.iter().any(|n| parent.join(n).is_file());
        let generated = match segment {
            ".angular" | ".next" | ".nuxt" | ".svelte-kit" => true,
            "target" => beside(&["pom.xml", "Cargo.toml"]),
            "dist" => beside(&["package.json"]),
            "build" => beside(&["build.gradle", "build.gradle.kts", "package.json"]),
            "vendor" => beside(&["composer.json", "go.mod"]),
            _ => false,
        };
        if generated {
            return true;
        }
        parent.push(segment);
    }
    false
}

/// Reconnaît les modules et les langages de `root`, en respectant les `.gitignore`.
pub fn detect(root: &Path) -> Stack {
    let mut files = search::files(root);
    files.retain(|f| !is_generated(root, f));
    let mut modules: BTreeMap<PathBuf, (BTreeSet<Tech>, Option<String>)> = BTreeMap::new();
    let mut languages: BTreeMap<Tech, usize> = BTreeMap::new();
    for relative in &files {
        let (dir, file) = relative.rsplit_once('/').unwrap_or(("", relative));
        if let Some(language) = language_of(file) {
            *languages.entry(language).or_default() += 1;
        }
        let Some((techs, name)) = manifest(&root.join(relative), file) else {
            continue;
        };
        let dir = if dir.is_empty() {
            root.to_path_buf()
        } else {
            root.join(dir)
        };
        let module = modules.entry(dir).or_default();
        module.0.extend(techs);
        module.1 = module.1.take().or(name);
    }
    let modules = modules
        .into_iter()
        .map(|(dir, (mut techs, name))| {
            // Un `tsconfig.json` à côté d'un `package.json` sans TypeScript déclaré.
            if techs.contains(&Tech::TypeScript) {
                techs.remove(&Tech::JavaScript);
            }
            let name = name.unwrap_or_else(|| {
                dir.file_name()
                    .map_or_else(String::new, |n| n.to_string_lossy().into_owned())
            });
            Module { dir, name, techs }
        })
        .collect();
    let mut languages: Vec<(Tech, usize)> = languages.into_iter().collect();
    languages.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    Stack {
        root: root.to_path_buf(),
        modules,
        languages,
        files,
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn project(files: &[(&str, &str)]) -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let root = crate::platform::canonical(dir.path()).unwrap();
        for (path, content) in files {
            let path = root.join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, content).unwrap();
        }
        (dir, root)
    }

    #[test]
    fn a_monorepo_is_read_module_by_module() {
        let (_dir, root) = project(&[
            (
                "front/package.json",
                r#"{"name":"front","dependencies":{"@angular/core":"^19.0.0"}}"#,
            ),
            ("front/src/a.ts", "export const a = 1;"),
            (
                "front/libs/ui/package.json",
                r#"{"name":"ui","devDependencies":{"typescript":"5"}}"#,
            ),
            (
                "api/pom.xml",
                "<project><parent><artifactId>spring-boot-starter-parent</artifactId></parent><artifactId>api</artifactId></project>",
            ),
            ("api/src/main/java/x/A.java", "package x; class A {}"),
            ("tools/Cargo.toml", "[package]\nname = \"outil\"\n"),
            (
                "web/package.json",
                r#"{"dependencies":{"vue":"3","react":"18"}}"#,
            ),
            (
                "node_modules/x/package.json",
                r#"{"dependencies":{"svelte":"1"}}"#,
            ),
        ]);
        let stack = detect(&root);
        let names: Vec<&str> = stack.modules.iter().map(|m| m.name.as_str()).collect();
        assert_eq!(names, ["api", "front", "ui", "outil", "web"]);
        assert_eq!(
            stack.module_at(&root.join("api")).unwrap().label(),
            "Spring Boot · Java"
        );
        assert_eq!(
            stack.module_at(&root.join("front")).unwrap().label(),
            "Angular · TypeScript"
        );
        // La bibliothèque sans cadre hérite d'Angular ; le service Java, lui, n'a rien d'Angular.
        assert!(
            stack
                .techs_for(&root.join("front/libs/ui/src"))
                .contains(&Tech::Angular)
        );
        assert!(
            !stack
                .techs_for(&root.join("api/src/main/java/x"))
                .contains(&Tech::Angular)
        );
        assert!(stack.techs_for(&root).is_empty());
        assert!(!stack.all().contains(&Tech::Svelte));
        assert_eq!(stack.languages.len(), 2);
    }

    #[test]
    fn build_outputs_are_not_modules_but_a_package_named_out_is_code() {
        let (_dir, root) = project(&[
            ("lib/package.json", r#"{"dependencies":{"vue":"3"}}"#),
            (
                "lib/dist/package.json",
                r#"{"dependencies":{"react":"18"}}"#,
            ),
            ("api/pom.xml", "<project/>"),
            ("api/target/classes/A.java", ""),
            ("api/src/main/java/x/adapters/out/B.java", ""),
        ]);
        let stack = detect(&root);
        assert_eq!(stack.modules.len(), 2);
        assert!(!stack.all().contains(&Tech::React));
        assert_eq!(stack.languages, [(Tech::Java, 1)]);
    }

    #[test]
    fn without_any_manifest_the_extensions_speak() {
        let (_dir, root) = project(&[("a.py", ""), ("b.py", ""), ("c.go", "")]);
        let stack = detect(&root);
        assert!(stack.modules.is_empty());
        assert_eq!(stack.languages, [(Tech::Python, 2), (Tech::Go, 1)]);
        assert!(stack.techs_for(&root).contains(&Tech::Go));
    }
}

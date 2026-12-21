//! Le test d'un fichier déjà écrit : on lit ce qu'il déclare et ce qu'il demande pour préparer le banc d'essai, et un
//! cas en attente par méthode publique.

use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
};

use regex::Regex;

use super::{
    Context, Name, Plan, angular,
    jvm::{self, Junit},
    native,
    specs::{self, Js, Runner},
};
use crate::stack::{Stack, Tech, package_dependencies};

const SCRIPTS: [&str; 4] = ["ts", "tsx", "js", "jsx"];

/// Peut-on écrire un test pour ce fichier ?
pub fn testable(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    let Some(extension) = path.extension().and_then(|e| e.to_str()) else {
        return false;
    };
    let is_test = name.contains(".spec.")
        || name.contains(".test.")
        || name.ends_with(".d.ts")
        || name.ends_with("_test.go")
        || name.starts_with("test_")
        || name.ends_with("Test.java")
        || name.ends_with("Test.kt");
    !is_test
        && (SCRIPTS.contains(&extension)
            || ["vue", "svelte", "java", "kt", "py", "go", "rs"].contains(&extension))
}

/// Les noms importés entre accolades, avec leur module.
pub(super) fn imported(source: &str) -> HashMap<String, String> {
    let mut found = HashMap::new();
    let Ok(pattern) = Regex::new(r#"import\s+(?:type\s+)?\{([^}]*)\}\s*from\s*['"]([^'"]+)['"]"#)
    else {
        return found;
    };
    for capture in pattern.captures_iter(source) {
        for name in capture[1].split(',') {
            let name = name.trim().trim_start_matches("type ").trim();
            if !name.is_empty() {
                found.insert(name.to_owned(), capture[2].to_owned());
            }
        }
    }
    found
}

/// Les types demandés par `inject()` et par le constructeur.
pub(super) fn injected(source: &str) -> Vec<String> {
    let mut found: Vec<String> = Vec::new();
    let mut add = |name: &str| {
        if !found.iter().any(|f| f == name) {
            found.push(name.to_owned());
        }
    };
    if let Ok(pattern) = Regex::new(r"\binject(?:<[^()]*>)?\(\s*([A-Z]\w*)") {
        for capture in pattern.captures_iter(source) {
            add(&capture[1]);
        }
    }
    if let Some(parameters) = constructor(source)
        && let Ok(pattern) = Regex::new(r":\s*([A-Z]\w*)")
    {
        for capture in pattern.captures_iter(parameters) {
            add(&capture[1]);
        }
    }
    found
}

/// Le texte entre les parenthèses de `constructor(…)`.
fn constructor(source: &str) -> Option<&str> {
    let start = source.find("constructor(")? + "constructor(".len();
    let mut depth = 1;
    for (i, c) in source[start..].char_indices() {
        match c {
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth == 0 {
                    return Some(&source[start..start + i]);
                }
            }
            _ => {}
        }
    }
    None
}

/// Les entrées qu'Angular exige avant le premier rendu, avec une valeur du bon genre.
pub(super) fn required_inputs(source: &str) -> Vec<(String, &'static str)> {
    let Ok(pattern) =
        Regex::new(r"(?m)^\s*(?:public\s+|readonly\s+)*(\w+)\s*=\s*input\.required(?:<(.*?)>)?\(")
    else {
        return Vec::new();
    };
    pattern
        .captures_iter(source)
        .map(|capture| {
            let kind = capture.get(2).map_or("", |m| m.as_str());
            let value = if kind.ends_with("[]") || kind.starts_with("Array<") {
                "[]"
            } else {
                match kind {
                    "string" => "''",
                    "number" => "0",
                    "boolean" => "false",
                    _ => "{}",
                }
            };
            (capture[1].to_owned(), value)
        })
        .collect()
}

/// Les méthodes publiques d'une classe TypeScript (indentées d'un cran), sans les crochets d'Angular.
pub(super) fn methods(source: &str) -> Vec<String> {
    let Ok(pattern) = Regex::new(
        r"(?m)^  (?:public\s+)?(?:static\s+)?(?:async\s+)?([a-z]\w*)\s*(?:<[^>]*>)?\([^;]*?\)\s*(?::[^{;=]+)?\{",
    ) else {
        return Vec::new();
    };
    let ignored = ["constructor", "if", "for", "while", "switch"];
    pattern
        .captures_iter(source)
        .map(|c| c[1].to_owned())
        .filter(|name| !ignored.contains(&name.as_str()) && !name.starts_with("ng"))
        .take(20)
        .collect()
}

/// Ajoute au test un cas en attente par nom, à la fin du `describe`.
pub(super) fn pending(spec: String, test: &Js, names: &[String]) -> String {
    let Some(body) = spec.strip_suffix("});\n") else {
        return spec;
    };
    if names.is_empty() {
        return spec;
    }
    let cases: String = names
        .iter()
        .map(|name| match test.runner {
            Runner::Jasmine => format!("\n  xit('{name}', () => {{}});\n"),
            Runner::Mocha => format!("\n  it('{name}');\n"),
            _ => format!("\n  it.todo('{name}');\n"),
        })
        .collect();
    format!("{body}{cases}}});\n")
}

/// Écrit le test de `file`. Un test déjà là est simplement ouvert : le plan ne crée alors rien.
pub fn test_for(stack: &Stack, file: &Path) -> Result<Plan, String> {
    let shown = file.file_name().map_or_else(
        || file.display().to_string(),
        |n| n.to_string_lossy().into_owned(),
    );
    if !testable(file) {
        return Err(format!("{shown} n'est pas un fichier à tester"));
    }
    let source = fs::read_to_string(file).map_err(|e| format!("{shown} : {e}"))?;
    let dir = file.parent().ok_or("Fichier sans dossier")?.to_path_buf();
    let module = stack
        .module_for(&dir)
        .map_or_else(|| stack.root.clone(), |m| m.dir.clone());
    let stem = file
        .file_stem()
        .and_then(|s| s.to_str())
        .ok_or("Nom de fichier illisible")?
        .to_owned();
    let context = Context {
        stack,
        dir,
        module,
        raw: stem.clone(),
    };
    let extension = file.extension().and_then(|e| e.to_str()).unwrap_or("");
    let mut plan = Plan::default();
    if let Some(found) = existing_test(file, &stem, extension) {
        plan.open = found;
        return Ok(plan);
    }
    let written = match extension {
        "java" => java(&context, &source, &stem),
        "kt" => kotlin(&context, &source, &stem),
        "py" => native::python_existing(&context, &source, &stem),
        "go" => go(&context, &source, &stem),
        "rs" => return rust(file, &source),
        _ => {
            let angular =
                extension == "ts" && stack.techs_for(&context.dir).contains(&Tech::Angular);
            angular
                .then(|| angular::existing_spec(&context, file, &source))
                .flatten()
                .or_else(|| script(&context, &source, &stem, extension))
        }
    };
    let (path, content, framework) = written.ok_or_else(|| {
        format!("Aucun test à proposer pour {shown} : rien à vérifier ou pas d'outil de test")
    })?;
    if path.exists() {
        plan.open = path;
        return Ok(plan);
    }
    plan.open = path.clone();
    plan.create.push((path, content));
    plan.tested = Some(framework.to_owned());
    Ok(plan)
}

/// Le test déjà écrit à l'un des emplacements habituels.
fn existing_test(file: &Path, stem: &str, extension: &str) -> Option<PathBuf> {
    let dir = file.parent()?;
    let mut candidates = Vec::new();
    match extension {
        "java" | "kt" => {
            let text = crate::platform::slashed(file);
            let twin = text.replace("/src/main/", "/src/test/");
            if twin != text {
                candidates.push(PathBuf::from(twin.replace(
                    &format!("{stem}.{extension}"),
                    &format!("{stem}Test.{extension}"),
                )));
            }
        }
        "py" => candidates.push(dir.join(format!("test_{stem}.py"))),
        "go" => candidates.push(dir.join(format!("{stem}_test.go"))),
        "rs" => {}
        _ => {
            let extensions: &[&str] = match extension {
                "vue" | "svelte" => &["ts", "js"],
                "tsx" => &["tsx", "ts"],
                "jsx" => &["jsx", "js"],
                other => return existing_script(dir, stem, &[other]),
            };
            return existing_script(dir, stem, extensions);
        }
    }
    candidates.into_iter().find(|p| p.is_file())
}

fn existing_script(dir: &Path, stem: &str, extensions: &[&str]) -> Option<PathBuf> {
    [dir.to_path_buf(), dir.join("__tests__")]
        .iter()
        .flat_map(|d| {
            extensions
                .iter()
                .flat_map(move |e| ["spec", "test"].map(|s| d.join(format!("{stem}.{s}.{e}"))))
        })
        .find(|p| p.is_file())
}

type Written = Option<(PathBuf, String, &'static str)>;

/// JavaScript et TypeScript hors Angular : composants rendus, services NestJS construits, et un cas par export.
fn script(context: &Context, source: &str, stem: &str, extension: &str) -> Written {
    let test = specs::javascript(context).or_else(|| {
        source
            .contains("@nestjs/")
            .then(|| Js::new(Runner::Jest, false))
    })?;
    let component = ["vue", "svelte"].contains(&extension);
    let react = ["tsx", "jsx"].contains(&extension);
    let out = match extension {
        "vue" | "svelte" => {
            if context.module.join("tsconfig.json").exists() || source.contains("lang=\"ts\"") {
                "ts"
            } else {
                "js"
            }
        }
        other => other,
    };
    let default = if source.contains("@nestjs/") || extension == "vue" {
        "spec"
    } else {
        "test"
    };
    let (path, from) = specs::place(context, &context.dir, stem, out, default);
    let dependencies: HashMap<String, ()> = fs::read_to_string(context.module.join("package.json"))
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .map(|json: serde_json::Value| {
            package_dependencies(&json)
                .keys()
                .map(|k| (k.clone(), ()))
                .collect()
        })
        .unwrap_or_default();
    let has = |name: &str| dependencies.contains_key(name);
    let lines = |names: &[&str]| test.header(names);
    let case = |title: &str, body: &[String]| {
        let body: String = body.iter().map(|l| format!("    {l};\n")).collect();
        format!("  it('{title}', () => {{\n{body}  }});\n")
    };
    let wrap = |imports: String, subject: &str, cases: Vec<String>| {
        let header = lines(&["describe", "expect", "it"]);
        format!(
            "{header}{imports}\ndescribe('{subject}', () => {{\n{}}});\n",
            cases.join("\n")
        )
    };

    if component {
        let class = Name::new(stem).pascal();
        let (library, call, checked) = match extension {
            "vue" if has("@testing-library/vue") => {
                ("@testing-library/vue", "render", "screen.baseElement")
            }
            "vue" if has("@vue/test-utils") => ("@vue/test-utils", "mount", "wrapper.exists()"),
            "svelte" if has("@testing-library/svelte") => {
                ("@testing-library/svelte", "render", "screen.baseElement")
            }
            _ => return None,
        };
        let names = if call == "render" {
            "{ render, screen }"
        } else {
            "{ mount }"
        };
        let imports = format!(
            "import {names} from '{library}';\n\nimport {class} from '{from}.{extension}';\n"
        );
        let first = if call == "mount" {
            format!("const wrapper = mount({class})")
        } else {
            format!("render({class})")
        };
        let content = wrap(
            imports,
            &class,
            vec![case("renders", &[first, test.truthy(checked)])],
        );
        return Some((path, content, test.label()));
    }

    let Ok(exports) = Regex::new(
        r"(?m)^export\s+(default\s+)?(?:async\s+)?(?:abstract\s+)?(function\*?|class|const|let)\s+(\w+)",
    ) else {
        return None;
    };
    let mut found: Vec<(bool, bool, String)> = exports
        .captures_iter(source)
        .map(|c| (c.get(1).is_some(), &c[2] == "class", c[3].to_owned()))
        .collect();
    // « export default Name; » à part : le nom est alors importé sans accolades.
    if let Ok(later) = Regex::new(r"(?m)^export default (\w+);?\s*$")
        && let Some(name) = later.captures(source).map(|c| c[1].to_owned())
    {
        match found.iter_mut().find(|f| f.2 == name) {
            Some(export) => export.0 = true,
            None => found.push((true, false, name)),
        }
    }
    if found.is_empty() {
        return None;
    }
    let plain: Vec<&str> = found
        .iter()
        .filter(|f| !f.0)
        .map(|f| f.2.as_str())
        .collect();
    let mut what = Vec::new();
    if let Some(default) = found.iter().find(|f| f.0) {
        what.push(default.2.clone());
    }
    if !plain.is_empty() {
        what.push(format!("{{ {} }}", plain.join(", ")));
    }
    let own = format!("import {} from '{from}';\n", what.join(", "));

    // Un service ou un contrôleur NestJS : le module de test fournit la classe et remplace ce qu'elle reçoit.
    if source.contains("@nestjs/")
        && let Some((_, _, class)) = found.iter().find(|f| f.1)
    {
        let known = imported(source);
        let mut imports = String::from("import { Test, TestingModule } from '@nestjs/testing';\n");
        let mut providers = Vec::new();
        for dependency in injected(source) {
            let Some(module) = known.get(&dependency) else {
                continue;
            };
            let module = if from.starts_with("../") && module.starts_with('.') {
                format!("../{}", module.strip_prefix("./").unwrap_or(module))
            } else {
                module.clone()
            };
            imports.push_str(&format!("import {{ {dependency} }} from '{module}';\n"));
            providers.push(format!("{{ provide: {dependency}, useValue: {{}} }}"));
        }
        let header = lines(&["beforeEach", "describe", "expect", "it"]);
        let registration = if source.contains("@Controller(") {
            let mocks = if providers.is_empty() {
                String::new()
            } else {
                format!("\n      providers: [{}],", providers.join(", "))
            };
            format!("controllers: [{class}],{mocks}")
        } else {
            providers.insert(0, class.clone());
            format!("providers: [{}],", providers.join(", "))
        };
        let created = test.truthy("instance");
        let content = format!(
            "{header}{imports}\n{own}\ndescribe('{class}', () => {{\n  let instance: {class};\n\n  beforeEach(async () => {{\n    const module: TestingModule = await Test.createTestingModule({{\n      {registration}\n    }}).compile();\n\n    instance = module.get<{class}>({class});\n  }});\n\n  it('should be defined', () => {{\n    {created};\n  }});\n}});\n"
        );
        return Some((
            path,
            pending(content, &test, &methods(source)),
            test.label(),
        ));
    }

    let subject = Name::new(stem).pascal();
    let rendering = react && found.iter().any(|f| f.2.starts_with(char::is_uppercase));
    let mut imports = String::new();
    if rendering {
        if has("@testing-library/react") {
            imports.push_str("import { render } from '@testing-library/react';\n\n");
        } else {
            imports.push_str("import { renderToStaticMarkup } from 'react-dom/server';\n\n");
        }
    }
    imports.push_str(&own);
    let cases = found
        .iter()
        .take(12)
        .map(|(_, class, name)| {
            if rendering && name.starts_with(char::is_uppercase) {
                let element = if has("@testing-library/react") {
                    format!("render(<{name} />).container")
                } else {
                    // Un rendu en texte peut être vide : ne pas échouer pour autant.
                    format!("typeof renderToStaticMarkup(<{name} />) === 'string'")
                };
                case(&format!("renders {name}"), &[test.truthy(&element)])
            } else if *class {
                case(&format!("defines {name}"), &[test.truthy(name)])
            } else {
                case(&format!("exports {name}"), &[test.truthy(name)])
            }
        })
        .collect();
    Some((path, wrap(imports, &subject, cases), test.label()))
}

/// Une classe Java : ses dépendances simulées par Mockito, un cas désactivé par méthode publique.
fn java(context: &Context, source: &str, class: &str) -> Written {
    let pattern = Regex::new(&format!(r"\bclass\s+{class}\b")).ok()?;
    if !pattern.is_match(source) || Regex::new(r"\babstract\s+class\b").ok()?.is_match(source) {
        return None;
    }
    let (junit, mocks) = jvm::testing(context).unwrap_or((Junit::Five, false));
    let dependencies = java_dependencies(source, class);
    let package = source
        .lines()
        .find(|l| l.starts_with("package "))
        .map(|l| format!("{l}\n\n"))
        .unwrap_or_default();
    let (test_import, assert_import, disabled_import, disabled) = match junit {
        Junit::Five => (
            "org.junit.jupiter.api.Test",
            "org.junit.jupiter.api.Assertions.assertNotNull",
            "org.junit.jupiter.api.Disabled",
            "@Disabled(\"À écrire\")",
        ),
        Junit::Four => (
            "org.junit.Test",
            "org.junit.Assert.assertNotNull",
            "org.junit.Ignore",
            "@Ignore(\"À écrire\")",
        ),
        Junit::TestNg => (
            "org.testng.annotations.Test",
            "org.testng.Assert.assertNotNull",
            "org.testng.annotations.Ignore",
            "@Ignore",
        ),
    };
    let public = if junit == Junit::Five { "" } else { "public " };
    let methods = java_methods(source);
    let mut imports = vec![test_import.to_owned()];
    if !methods.is_empty() {
        imports.push(disabled_import.to_owned());
    }
    // Les types simulés viennent des mêmes paquets que dans la classe.
    for (kind, _) in &dependencies {
        if let Some(line) = source.lines().find(|l| {
            l.starts_with("import ") && l.trim_end_matches(';').ends_with(&format!(".{kind}"))
        }) {
            imports.push(line[7..].trim_end_matches(';').to_owned());
        }
    }
    let mut annotations = String::new();
    let mut fields = String::new();
    let mut statics = String::new();
    let mut value = format!("new {class}()");
    if !dependencies.is_empty() {
        if mocks && junit == Junit::Five {
            imports.extend(
                [
                    "org.junit.jupiter.api.extension.ExtendWith",
                    "org.mockito.InjectMocks",
                    "org.mockito.Mock",
                    "org.mockito.junit.jupiter.MockitoExtension",
                ]
                .map(str::to_owned),
            );
            annotations.push_str("@ExtendWith(MockitoExtension.class)\n");
            value = Name::new(class).camel();
            for (kind, name) in &dependencies {
                fields.push_str(&format!("    @Mock\n    private {kind} {name};\n\n"));
            }
            fields.push_str(&format!(
                "    @InjectMocks\n    private {class} {value};\n\n"
            ));
        } else {
            let arguments: Vec<String> = dependencies
                .iter()
                .map(|(kind, _)| {
                    if mocks {
                        format!("mock({kind}.class)")
                    } else {
                        "null".to_owned()
                    }
                })
                .collect();
            if mocks {
                statics.push_str("import static org.mockito.Mockito.mock;\n");
            }
            value = format!("new {class}({})", arguments.join(", "));
        }
    }
    let cases: String = methods
        .iter()
        .map(|m| format!("\n    @Test\n    {disabled}\n    {public}void {m}() {{\n    }}\n"))
        .collect();
    let imports: String = imports.iter().map(|i| format!("import {i};\n")).collect();
    let content = format!(
        "{package}{imports}\n{statics}import static {assert_import};\n\n{annotations}{public}class {class}Test {{\n\n{fields}    @Test\n    {public}void isCreated() {{\n        assertNotNull({value});\n    }}\n{cases}}}\n"
    );
    let file = context.dir.join(format!("{class}.java"));
    let twin = crate::platform::slashed(&file)
        .replace("/src/main/", "/src/test/")
        .replace(&format!("{class}.java"), &format!("{class}Test.java"));
    let label = match junit {
        Junit::Five if mocks && !dependencies.is_empty() => "JUnit 5 + Mockito",
        Junit::Five => "JUnit 5",
        Junit::Four => "JUnit 4",
        Junit::TestNg => "TestNG",
    };
    Some((twin.into(), content, label))
}

/// Ce que la classe reçoit : les paramètres du constructeur, sinon les champs injectés ou `final` (Lombok).
fn java_dependencies(source: &str, class: &str) -> Vec<(String, String)> {
    let pairs = |pattern: &str, text: &str| -> Vec<(String, String)> {
        Regex::new(pattern)
            .map(|re| {
                re.captures_iter(text)
                    .map(|c| (c[1].to_owned(), c[2].to_owned()))
                    .collect()
            })
            .unwrap_or_default()
    };
    let declared = Regex::new(&format!(r"(?m)^\s*(?:public\s+)?{class}\s*\(([^)]*)\)"))
        .ok()
        .and_then(|re| re.captures(source).map(|c| c[1].to_owned()));
    if let Some(parameters) = declared {
        return pairs(
            r"([A-Z]\w*)(?:<[^>]*>)?\s+(\w+)\s*(?:,|$)",
            parameters.trim(),
        );
    }
    let mut found = pairs(
        r"@(?:Autowired|Inject)\s+(?:private\s+)?([A-Z]\w*)(?:<[^>]*>)?\s+(\w+)\s*;",
        source,
    );
    if source.contains("@RequiredArgsConstructor") {
        found.extend(pairs(
            r"(?m)^\s*private\s+final\s+([A-Z]\w*)(?:<[^>]*>)?\s+(\w+)\s*;",
            source,
        ));
    }
    found
}

fn java_methods(source: &str) -> Vec<String> {
    let Ok(pattern) = Regex::new(
        r"(?m)^\s+public\s+(?:static\s+)?(?:synchronized\s+)?(?:<[^>]*>\s+)?[A-Za-z][\w.]*(?:<.*?>)?(?:\[\])?\s+([a-z]\w*)\s*\(",
    ) else {
        return Vec::new();
    };
    let mut found: Vec<String> = Vec::new();
    for capture in pattern.captures_iter(source) {
        let name = capture[1].to_owned();
        let accessor = ["get", "set", "is"].iter().any(|p| {
            name.strip_prefix(p)
                .is_some_and(|rest| rest.starts_with(char::is_uppercase))
        });
        if !found.contains(&name)
            && !accessor
            && !["equals", "hashCode", "toString", "isCreated"].contains(&name.as_str())
        {
            found.push(name);
        }
    }
    found.truncate(20);
    found
}

fn kotlin(context: &Context, source: &str, class: &str) -> Written {
    let pattern = Regex::new(&format!(r"\bclass\s+{class}\b")).ok()?;
    if !pattern.is_match(source) {
        return None;
    }
    let (junit, _) = jvm::testing(context).unwrap_or((Junit::Five, false));
    let package = source
        .lines()
        .find(|l| l.starts_with("package "))
        .map(|l| format!("{l}\n\n"))
        .unwrap_or_default();
    let (import, label) = match junit {
        Junit::Five => ("org.junit.jupiter.api.Test", "JUnit 5"),
        Junit::Four => ("org.junit.Test", "JUnit 4"),
        Junit::TestNg => ("org.testng.annotations.Test", "TestNG"),
    };
    // Une classe qui demande des arguments : on ne devine pas leurs valeurs.
    let body = if Regex::new(&format!(
        r"\bclass\s+{class}\s*(?:private\s+)?(?:constructor\s*)?\([^)]*:"
    ))
    .ok()?
    .is_match(source)
    {
        format!("        TODO(\"construire {class}\")\n")
    } else {
        format!("        assertNotNull({class}())\n")
    };
    let content = format!(
        "{package}import {import}\nimport kotlin.test.assertNotNull\n\nclass {class}Test {{\n\n    @Test\n    fun isCreated() {{\n{body}    }}\n}}\n"
    );
    let twin = crate::platform::slashed(&context.dir.join(format!("{class}Test.kt")))
        .replace("/src/main/", "/src/test/");
    Some((twin.into(), content, label))
}

/// Un test ignoré par fonction exportée.
fn go(context: &Context, source: &str, stem: &str) -> Written {
    let package = source
        .lines()
        .find_map(|l| l.strip_prefix("package "))?
        .trim();
    let functions = Regex::new(r"(?m)^func\s+(?:\([^)]*\)\s+)?([A-Z]\w*)\s*[(\[]").ok()?;
    let mut names: Vec<String> = functions
        .captures_iter(source)
        .map(|c| c[1].to_owned())
        .take(20)
        .collect();
    names.dedup();
    if names.is_empty() {
        names.push(Name::new(stem).pascal());
    }
    let tests: String = names
        .iter()
        .map(|n| format!("\nfunc Test{n}(t *testing.T) {{\n\tt.Skip(\"à écrire\")\n}}\n"))
        .collect();
    Some((
        context.dir.join(format!("{stem}_test.go")),
        format!("package {package}\n\nimport \"testing\"\n{tests}"),
        "go test",
    ))
}

/// En Rust, les tests vont au bas du fichier lui-même.
fn rust(file: &Path, source: &str) -> Result<Plan, String> {
    let mut plan = Plan {
        open: file.to_path_buf(),
        ..Plan::default()
    };
    if source.contains("#[cfg(test)]") {
        return Ok(plan);
    }
    let functions = Regex::new(r"(?m)^pub(?:\([^)]*\))?\s+(?:async\s+)?fn\s+(\w+)")
        .map_err(|e| e.to_string())?;
    let mut names: Vec<String> = functions
        .captures_iter(source)
        .map(|c| c[1].to_owned())
        .take(20)
        .collect();
    names.dedup();
    if names.is_empty() {
        names.push("works".to_owned());
    }
    let cases: Vec<String> = names
        .iter()
        .map(|n| format!("    #[test]\n    #[ignore = \"à écrire\"]\n    fn {n}() {{}}\n"))
        .collect();
    let gap = if source.is_empty() {
        ""
    } else if source.ends_with('\n') {
        "\n"
    } else {
        "\n\n"
    };
    plan.edit.push((
        file.to_path_buf(),
        format!(
            "{source}{gap}#[cfg(test)]\nmod tests {{\n{}}}\n",
            cases.join("\n")
        ),
    ));
    plan.tested = Some("cargo test".to_owned());
    Ok(plan)
}

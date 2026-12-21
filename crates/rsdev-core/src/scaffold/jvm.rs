//! Java, Kotlin et Spring : le paquet vient du dossier, le reste (jakarta ou javax, Lombok, préfixe des routes) du
//! code déjà là.

use std::{
    fs,
    path::{Path, PathBuf},
};

use regex::Regex;

use super::{Context, Kind, Name, Plan};

/// Où écrire : le dossier des sources (`…/src/main/java`) et le paquet.
struct Place {
    source: PathBuf,
    package: Vec<String>,
}

impl Place {
    fn dir(&self, source: &Path) -> PathBuf {
        self.package
            .iter()
            .fold(source.to_path_buf(), |d, p| d.join(p))
    }

    fn header(&self) -> String {
        if self.package.is_empty() {
            String::new()
        } else {
            format!("package {}", self.package.join("."))
        }
    }
}

/// Le paquet commun à tous les fichiers d'un dossier de sources : là où commence l'application.
fn base_package(context: &Context, source: &Path, extension: &str) -> Vec<String> {
    let mut common: Option<Vec<String>> = None;
    for path in context.paths() {
        if path.extension().is_none_or(|e| e != extension) {
            continue;
        }
        let Ok(relative) = path.strip_prefix(source) else {
            continue;
        };
        let mut parts: Vec<String> = relative
            .components()
            .map(|c| c.as_os_str().to_string_lossy().into_owned())
            .collect();
        parts.pop();
        common = Some(match common {
            None => parts,
            Some(before) => before
                .into_iter()
                .zip(parts)
                .take_while(|(a, b)| a == b)
                .map(|(a, _)| a)
                .collect(),
        });
    }
    common.unwrap_or_default()
}

fn place(context: &Context, language: &str, test: bool) -> Place {
    let set = if test { "test" } else { "main" };
    let parts: Vec<String> = context
        .dir
        .components()
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect();
    // Le dossier visé est-il déjà dans les sources (`src/main/java/...` ou `src/test/kotlin/...`) ?
    let found = parts.windows(3).position(|w| {
        w[0] == "src" && (w[1] == "main" || w[1] == "test") && (w[2] == "java" || w[2] == "kotlin")
    });
    if let Some(at) = found {
        let inside: PathBuf = parts[..at + 3].iter().collect();
        let package = parts[at + 3..].to_vec();
        let mut source = inside;
        if test {
            source = parts[..at + 1]
                .iter()
                .collect::<PathBuf>()
                .join("test")
                .join(&parts[at + 2]);
        }
        return Place { source, package };
    }
    // Sinon les sources du module, dans le paquet de l'application ; les sous-dossiers saisis s'y ajoutent.
    let source = context.module.join("src").join(set).join(language);
    let main = context.module.join("src/main").join(language);
    let mut package = base_package(
        context,
        &main,
        if language == "java" { "java" } else { "kt" },
    );
    if let Ok(extra) = context.dir.strip_prefix(&context.module) {
        package.extend(
            extra
                .components()
                .map(|c| c.as_os_str().to_string_lossy().into_owned()),
        );
    }
    Place { source, package }
}

/// Les fichiers Java du module.
fn java_files(context: &Context) -> Vec<PathBuf> {
    context
        .paths()
        .filter(|p| p.extension().is_some_and(|e| e == "java"))
        .collect()
}

/// L'import d'une classe du projet, si elle existe dans un autre paquet.
fn import_of(context: &Context, place: &Place, class: &str) -> Option<String> {
    let file = format!("{class}.java");
    let found = java_files(context)
        .into_iter()
        .find(|p| p.file_name().is_some_and(|f| f == file.as_str()))?;
    let text = fs::read_to_string(found).ok()?;
    let package = text
        .lines()
        .find_map(|l| l.trim().strip_prefix("package "))?
        .trim_end_matches(';')
        .trim()
        .to_owned();
    (package != place.package.join(".")).then(|| format!("import {package}.{class};\n"))
}

fn build_text(context: &Context) -> String {
    ["pom.xml", "build.gradle", "build.gradle.kts"]
        .iter()
        .filter_map(|f| fs::read_to_string(context.module.join(f)).ok())
        .collect()
}

/// `jakarta` depuis Spring Boot 3, `javax` avant : ce que le code importe fait foi.
fn persistence(context: &Context) -> &'static str {
    let uses = |needle: &str| {
        java_files(context)
            .into_iter()
            .take(200)
            .any(|p| fs::read_to_string(p).is_ok_and(|t| t.contains(needle)))
    };
    if uses("import javax.persistence")
        || build_text(context).contains("<version>2.") && !uses("import jakarta.")
    {
        "javax"
    } else {
        "jakarta"
    }
}

/// Le préfixe des routes (`/api`), d'après les contrôleurs existants.
fn route_prefix(context: &Context) -> String {
    let Ok(mapping) = Regex::new(r#"@RequestMapping\(\s*(?:value\s*=\s*)?"(/[\w-]+(?:/v\d+)?)/"#)
    else {
        return String::new();
    };
    java_files(context)
        .into_iter()
        .filter_map(|p| fs::read_to_string(p).ok())
        .find_map(|text| mapping.captures(&text).map(|c| c[1].to_owned()))
        .unwrap_or_default()
}

fn plural(name: &Name) -> String {
    let kebab = name.kebab();
    if let Some(stem) = kebab.strip_suffix('y')
        && !stem.ends_with(['a', 'e', 'o', 'u'])
    {
        format!("{stem}ies")
    } else if kebab.ends_with('s') || kebab.ends_with('x') {
        format!("{kebab}es")
    } else {
        format!("{kebab}s")
    }
}

/// L'outil de test des sources Java et Kotlin.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Junit {
    Five,
    Four,
    TestNg,
}

/// Comment le module teste : les tests écrits, sinon les dépendances. `None` si rien ne dit qu'il teste.
pub(super) fn testing(context: &Context) -> Option<(Junit, bool)> {
    let written: Vec<String> = context
        .samples(|p| p.contains("/src/test/") && (p.ends_with(".java") || p.ends_with(".kt")))
        .into_iter()
        .map(|(_, text)| text)
        .collect();
    let build = build_text(context);
    let says = |needle: &str| written.iter().any(|t| t.contains(needle));
    let starter = build.contains("spring-boot-starter-test") || build.contains("quarkus-junit");
    let junit = if says("org.junit.jupiter") {
        Junit::Five
    } else if says("org.testng") {
        Junit::TestNg
    } else if says("org.junit.Test") {
        Junit::Four
    } else if build.contains("testng") {
        Junit::TestNg
    } else if starter || build.contains("junit-jupiter") || build.contains("useJUnitPlatform") {
        Junit::Five
    } else if build.contains("junit") {
        Junit::Four
    } else if context.module.join("src/test").is_dir() {
        Junit::Five
    } else {
        return None;
    };
    Some((
        junit,
        starter || build.contains("mockito") || says("org.mockito"),
    ))
}

pub(super) fn junit_label(junit: Junit, mocks: bool) -> String {
    let name = match junit {
        Junit::Five => "JUnit 5",
        Junit::Four => "JUnit 4",
        Junit::TestNg => "TestNG",
    };
    if mocks {
        format!("{name} + Mockito")
    } else {
        name.to_owned()
    }
}

/// Le texte d'un test : la classe se construit, avec ses dépendances simulées quand elle en a.
fn java_test(
    header: &str,
    junit: Junit,
    mocks: bool,
    class: &str,
    dependency: Option<&(String, String)>,
) -> String {
    let (test_import, assert_import) = match junit {
        Junit::Five => (
            "org.junit.jupiter.api.Test",
            "org.junit.jupiter.api.Assertions.assertNotNull",
        ),
        Junit::Four => ("org.junit.Test", "org.junit.Assert.assertNotNull"),
        Junit::TestNg => (
            "org.testng.annotations.Test",
            "org.testng.Assert.assertNotNull",
        ),
    };
    let public = if junit == Junit::Five { "" } else { "public " };
    let mut imports = vec![test_import.to_owned()];
    let mut annotations = String::new();
    let mut fields = String::new();
    let mut extra = String::new();
    let mut value = format!("new {class}()");
    if let Some((kind, import)) = dependency {
        let field = Name::new(kind).camel();
        extra.push_str(import);
        match junit {
            Junit::Five if mocks => {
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
                fields = format!(
                    "    @Mock\n    private {kind} {field};\n\n    @InjectMocks\n    private {class} {value};\n\n"
                );
            }
            _ if mocks => {
                extra.push_str("import static org.mockito.Mockito.mock;\n");
                value = format!("new {class}(mock({kind}.class))");
            }
            _ => value = format!("new {class}(null)"),
        }
    }
    let imports: String = imports.iter().map(|i| format!("import {i};\n")).collect();
    format!(
        "{header}{imports}{extra}\nimport static {assert_import};\n\n{annotations}{public}class {class}Test {{\n\n{fields}    @Test\n    {public}void isCreated() {{\n        assertNotNull({value});\n    }}\n}}\n"
    )
}

/// Le dossier des sources de test qui répond à un dossier de sources.
pub(super) fn test_sources(source: &Path) -> PathBuf {
    let language = source.file_name().unwrap_or_default();
    source.parent().and_then(Path::parent).map_or_else(
        || source.to_path_buf(),
        |src| src.join("test").join(language),
    )
}

fn java(context: &Context, kind: Kind) -> Plan {
    let test = kind == Kind::JavaTest;
    let place = place(context, "java", test);
    let header = if place.package.is_empty() {
        String::new()
    } else {
        format!("{};\n\n", place.header())
    };
    let lombok = build_text(context).contains("lombok");
    let suffix = match kind {
        Kind::JavaTest => "Test",
        Kind::SpringController => "Controller",
        Kind::SpringService => "Service",
        Kind::SpringRepository => "Repository",
        _ => "",
    };
    let name = if suffix.is_empty() {
        context.name()
    } else {
        context.name().without(suffix)
    };
    let base = name.pascal();
    let class = format!("{base}{suffix}");
    let testing = testing(context);
    // Ce que la classe reçoit, pour le simuler dans son test : (type, import).
    let mut dependency: Option<(String, String)> = None;
    let body = match kind {
        Kind::JavaClass => format!("public class {class} {{\n}}\n"),
        Kind::JavaInterface => format!("public interface {class} {{\n}}\n"),
        Kind::JavaRecord => format!("public record {class}() {{\n}}\n"),
        Kind::JavaEnum => format!("public enum {class} {{\n}}\n"),
        Kind::SpringController => {
            let route = format!("{}/{}", route_prefix(context), plural(&name));
            let service = format!("{base}Service");
            let exists = java_files(context).iter().any(|p| {
                p.file_name()
                    .is_some_and(|f| f == format!("{service}.java").as_str())
            });
            let mut imports = String::from(
                "import org.springframework.web.bind.annotation.RequestMapping;\nimport org.springframework.web.bind.annotation.RestController;\n",
            );
            let mut members = String::new();
            let mut annotations = format!("@RestController\n@RequestMapping(\"{route}\")\n");
            // Le service du même nom, quand il existe, est injecté.
            if exists {
                let import = import_of(context, &place, &service).unwrap_or_default();
                imports.push_str(&import);
                dependency = Some((service.clone(), import));
                let field = Name::new(&service).camel();
                members.push_str(&format!("\n    private final {service} {field};\n"));
                if lombok {
                    imports.push_str("import lombok.RequiredArgsConstructor;\n");
                    annotations.push_str("@RequiredArgsConstructor\n");
                } else {
                    members.push_str(&format!(
                        "\n    public {class}({service} {field}) {{\n        this.{field} = {field};\n    }}\n"
                    ));
                }
            }
            format!("{imports}\n{annotations}public class {class} {{\n{members}}}\n")
        }
        Kind::SpringService => {
            let repository = format!("{base}Repository");
            let exists = java_files(context).iter().any(|p| {
                p.file_name()
                    .is_some_and(|f| f == format!("{repository}.java").as_str())
            });
            let mut imports = String::from("import org.springframework.stereotype.Service;\n");
            let mut members = String::new();
            let mut annotations = "@Service\n".to_owned();
            if exists {
                let import = import_of(context, &place, &repository).unwrap_or_default();
                imports.push_str(&import);
                dependency = Some((repository.clone(), import));
                let field = Name::new(&repository).camel();
                members.push_str(&format!("\n    private final {repository} {field};\n"));
                if lombok {
                    imports.push_str("import lombok.RequiredArgsConstructor;\n");
                    annotations.push_str("@RequiredArgsConstructor\n");
                } else {
                    members.push_str(&format!(
                        "\n    public {class}({repository} {field}) {{\n        this.{field} = {field};\n    }}\n"
                    ));
                }
            }
            format!("{imports}\n{annotations}public class {class} {{\n{members}}}\n")
        }
        Kind::SpringRepository => {
            let entity = import_of(context, &place, &base).unwrap_or_default();
            format!(
                "{entity}import org.springframework.data.jpa.repository.JpaRepository;\n\npublic interface {class} extends JpaRepository<{base}, Long> {{\n}}\n"
            )
        }
        Kind::SpringEntity => {
            let jpa = persistence(context);
            let mut imports = format!(
                "import {jpa}.persistence.Entity;\nimport {jpa}.persistence.GeneratedValue;\nimport {jpa}.persistence.GenerationType;\nimport {jpa}.persistence.Id;\n"
            );
            let mut annotations = "@Entity\n".to_owned();
            let mut accessors =
                "\n    public Long getId() {\n        return id;\n    }\n".to_owned();
            if lombok {
                imports.push_str("import lombok.Getter;\nimport lombok.Setter;\n");
                annotations.push_str("@Getter\n@Setter\n");
                accessors.clear();
            }
            format!(
                "{imports}\n{annotations}public class {class} {{\n\n    @Id\n    @GeneratedValue(strategy = GenerationType.IDENTITY)\n    private Long id;\n{accessors}}}\n"
            )
        }
        _ => String::new(),
    };
    let mut plan = Plan::default();
    if kind == Kind::JavaTest {
        // Un test demandé seul : de la classe du même nom si elle existe.
        let (junit, mocks) = testing.unwrap_or((Junit::Five, false));
        let target = format!("{base}.java");
        let exists = java_files(context)
            .iter()
            .any(|p| p.file_name().is_some_and(|f| f == target.as_str()));
        let subject = if exists { base.as_str() } else { "Object" };
        let text = java_test(&header, junit, mocks, subject, None).replacen(
            &format!("class {subject}Test"),
            &format!("class {class}"),
            1,
        );
        plan.file(place.dir(&place.source).join(format!("{class}.java")), text);
        plan.tested = Some(junit_label(junit, false));
        return plan;
    }
    plan.file(
        place.dir(&place.source).join(format!("{class}.java")),
        format!("{header}{body}"),
    );
    if matches!(
        kind,
        Kind::JavaClass | Kind::SpringService | Kind::SpringController
    ) && let Some((junit, mocks)) = testing
    {
        let path = place
            .dir(&test_sources(&place.source))
            .join(format!("{class}Test.java"));
        let text = java_test(&header, junit, mocks, &class, dependency.as_ref());
        plan.test(
            path,
            text,
            &junit_label(junit, mocks && dependency.is_some()),
        );
    }
    plan
}

fn kotlin(context: &Context, kind: Kind) -> Plan {
    let language = if context
        .paths()
        .any(|p| crate::platform::slashed(&p).contains("src/main/kotlin/"))
    {
        "kotlin"
    } else {
        "java"
    };
    let place = place(context, language, false);
    let header = if place.package.is_empty() {
        String::new()
    } else {
        format!("{}\n\n", place.header())
    };
    let class = context.name().pascal();
    let body = match kind {
        Kind::KotlinDataClass => format!("data class {class}(\n    val id: Long,\n)\n"),
        Kind::KotlinInterface => format!("interface {class} {{\n}}\n"),
        _ => format!("class {class} {{\n}}\n"),
    };
    let mut plan = Plan::default();
    plan.file(
        place.dir(&place.source).join(format!("{class}.kt")),
        format!("{header}{body}"),
    );
    if kind == Kind::KotlinClass
        && let Some((junit, _)) = testing(context)
    {
        let test = match junit {
            Junit::Five => "org.junit.jupiter.api.Test",
            Junit::Four => "org.junit.Test",
            Junit::TestNg => "org.testng.annotations.Test",
        };
        let path = place
            .dir(&test_sources(&place.source))
            .join(format!("{class}Test.kt"));
        plan.test(
            path,
            format!(
                "{header}import {test}\nimport kotlin.test.assertNotNull\n\nclass {class}Test {{\n\n    @Test\n    fun isCreated() {{\n        assertNotNull({class}())\n    }}\n}}\n"
            ),
            &junit_label(junit, false),
        );
    }
    plan
}

pub(super) fn plan(context: &Context, kind: Kind) -> Result<Plan, String> {
    Ok(match kind {
        Kind::KotlinClass | Kind::KotlinDataClass | Kind::KotlinInterface => kotlin(context, kind),
        _ => java(context, kind),
    })
}

//! Angular : ce que disent `angular.json` (ou `nx.json`), puis ce que montrent les fichiers déjà écrits.

use std::{
    fs,
    path::{Path, PathBuf},
};

use regex::Regex;
use serde_json::Value;

use super::{
    Context, Kind, Name, Plan,
    specs::{self, Js, Runner},
};
use crate::stack::package_dependencies;

/// Les habitudes du projet.
struct Conventions {
    /// La version majeure d'Angular.
    version: u32,
    /// `user.component.ts` plutôt que `user.ts`, type par type.
    component_suffix: bool,
    service_suffix: bool,
    class_suffix: bool,
    inline_template: bool,
    inline_style: bool,
    style: String,
    /// Écrire `standalone: true`.
    standalone_written: bool,
    /// Le composant se déclare dans un `NgModule`.
    in_module: bool,
    on_push: bool,
    /// L'outil de test ; `None` quand le projet ne veut pas de fichiers de test.
    test: Option<Js>,
    library: Mount,
    /// Sans `zone.js`, on attend que la vue soit stable.
    zoneless: bool,
    /// Le fournisseur sans zone que les tests voisins déclarent.
    provider: Option<&'static str>,
    flat: bool,
    prefix: String,
}

/// La part des échantillons qui vérifient `test` : la majorité l'emporte, `default` sans échantillon.
fn majority<T>(samples: &[T], default: bool, test: impl Fn(&T) -> bool) -> bool {
    if samples.is_empty() {
        return default;
    }
    samples.iter().filter(|s| test(s)).count() * 2 > samples.len()
}

fn read_json(path: &Path) -> Option<Value> {
    serde_json::from_str(&fs::read_to_string(path).ok()?).ok()
}

/// Les réglages de schéma pour `item`, du plus général au plus précis, depuis `angular.json` et `nx.json`.
struct Schematics {
    found: Vec<Value>,
    prefix: Option<String>,
}

impl Schematics {
    fn read(context: &Context, item: &str) -> Schematics {
        let mut schematics = Schematics {
            found: Vec::new(),
            prefix: None,
        };
        let keys = |table: &Value| {
            let mut found = Vec::new();
            for key in [
                format!("@schematics/angular:{item}"),
                format!("@nx/angular:{item}"),
                format!("@nrwl/angular:{item}"),
            ] {
                if let Some(value) = table.get(&key) {
                    found.push(value.clone());
                }
            }
            for key in ["@schematics/angular", "@nx/angular"] {
                if let Some(value) = table.get(key).and_then(|t| t.get(item)) {
                    found.push(value.clone());
                }
            }
            found
        };
        let dirs = context
            .dir
            .ancestors()
            .take_while(|d| d.starts_with(&context.stack.root));
        let mut dirs: Vec<_> = dirs.collect();
        dirs.reverse();
        for dir in dirs {
            if let Some(json) = read_json(&dir.join("nx.json")) {
                schematics.found.extend(keys(&json["generators"]));
            }
            if let Some(json) = read_json(&dir.join("angular.json")) {
                schematics.found.extend(keys(&json["schematics"]));
                // Le projet de l'espace de travail qui contient le dossier.
                let project = json["projects"]
                    .as_object()
                    .into_iter()
                    .flat_map(|p| p.values())
                    .filter(|p| {
                        let root = p["root"].as_str().unwrap_or("");
                        context.dir.starts_with(dir.join(root))
                    })
                    .max_by_key(|p| p["root"].as_str().unwrap_or("").len());
                if let Some(project) = project {
                    schematics.found.extend(keys(&project["schematics"]));
                    schematics.prefix = project["prefix"].as_str().map(str::to_owned);
                }
            }
            if let Some(json) = read_json(&dir.join("project.json")) {
                schematics.found.extend(keys(&json["generators"]));
                if let Some(prefix) = json["prefix"].as_str() {
                    schematics.prefix = Some(prefix.to_owned());
                }
            }
        }
        schematics
    }

    fn get(&self, key: &str) -> Option<&Value> {
        self.found.iter().rev().find_map(|v| v.get(key))
    }

    fn flag(&self, key: &str) -> Option<bool> {
        self.get(key)?.as_bool()
    }
}

fn version(context: &Context) -> u32 {
    context
        .dir
        .ancestors()
        .take_while(|d| d.starts_with(&context.stack.root))
        .filter_map(|d| read_json(&d.join("package.json")))
        .find_map(|json| {
            let version = package_dependencies(&json).remove("@angular/core")?;
            let digits: String = version
                .chars()
                .skip_while(|c| !c.is_ascii_digit())
                .take_while(char::is_ascii_digit)
                .collect();
            digits.parse().ok()
        })
        .unwrap_or(20)
}

fn conventions(context: &Context) -> Conventions {
    let schematics = Schematics::read(context, "component");
    let version = version(context);
    let components: Vec<(String, String)> = context
        .samples(|p| p.ends_with(".ts") && !p.ends_with(".spec.ts"))
        .into_iter()
        .filter(|(_, text)| text.contains("@Component("))
        .map(|(path, text)| (path.to_string_lossy().into_owned(), text))
        .collect();
    let services: Vec<String> = context
        .samples(|p| p.ends_with(".ts") && !p.ends_with(".spec.ts"))
        .into_iter()
        .filter(|(_, text)| text.contains("@Injectable("))
        .map(|(path, _)| path.to_string_lossy().into_owned())
        .collect();
    let recent = version >= 20;
    let style_of = |text: &str| {
        Regex::new(r#"styleUrls?\s*:\s*\[?\s*['"][^'"]+\.(scss|sass|less|css)['"]"#)
            .ok()
            .and_then(|re| re.captures(text).map(|c| c[1].to_owned()))
    };
    let style = schematics
        .get("style")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .or_else(|| {
            let found: Vec<String> = components.iter().filter_map(|(_, t)| style_of(t)).collect();
            ["scss", "sass", "less", "css"]
                .iter()
                .max_by_key(|ext| found.iter().filter(|f| f == *ext).count())
                .filter(|ext| found.iter().any(|f| f == *ext))
                .map(|ext| (*ext).to_owned())
        })
        .unwrap_or_else(|| "css".to_owned());
    let selector = Regex::new(r#"selector\s*:\s*['"]\[?([a-z][a-z0-9]*)-"#).ok();
    let mut prefixes: std::collections::BTreeMap<String, usize> = Default::default();
    for (_, text) in &components {
        if let Some(found) = selector.as_ref().and_then(|re| re.captures(text)) {
            *prefixes.entry(found[1].to_owned()).or_default() += 1;
        }
    }
    let prefix = schematics
        .get("prefix")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .or_else(|| schematics.prefix.clone())
        .or_else(|| prefixes.into_iter().max_by_key(|p| p.1).map(|p| p.0))
        .unwrap_or_else(|| "app".to_owned());
    let in_module = schematics.flag("standalone") == Some(false)
        || (schematics.flag("standalone").is_none()
            && majority(&components, false, |(_, text)| {
                text.contains("standalone: false")
                    || (version < 19 && !text.contains("standalone: true"))
            }));
    let skipped = schematics.flag("skipTests").unwrap_or(false)
        || schematics.get("unitTestRunner").and_then(Value::as_str) == Some("none");
    let test = (!skipped).then(|| {
        specs::javascript(context).unwrap_or_else(|| {
            // Ce que crée `ng new` : Vitest depuis Angular 21, Karma et Jasmine avant.
            if version >= 21 {
                Js::new(Runner::Vitest, false)
            } else {
                Js::new(Runner::Jasmine, false)
            }
        })
    });
    let written: Vec<String> = context
        .samples(|p| p.ends_with(".spec.ts") || p.ends_with(".test.ts"))
        .into_iter()
        .map(|(_, text)| text)
        .collect();
    let dependencies: Vec<_> = context
        .dir
        .ancestors()
        .take_while(|d| d.starts_with(&context.stack.root))
        .filter_map(|d| read_json(&d.join("package.json")))
        .map(|json| package_dependencies(&json))
        .collect();
    let depends = |name: &str| dependencies.iter().any(|d| d.contains_key(name));
    // Les tests voisins disent quelle bibliothèque est d'usage ; sans eux, les dépendances.
    let uses = |package: &str| {
        if written.is_empty() {
            depends(package)
        } else {
            majority(&written, false, |t| t.contains(package))
        }
    };
    let library = if uses("@ngneat/spectator") {
        Mount::Spectator
    } else if uses("@testing-library/angular") {
        Mount::TestingLibrary
    } else {
        Mount::TestBed
    };
    let provider = [
        "provideZonelessChangeDetection",
        "provideExperimentalZonelessChangeDetection",
    ]
    .into_iter()
    .find(|name| written.iter().any(|t| t.contains(name)));
    let zoneless =
        provider.is_some() || (version >= 18 && depends("@angular/core") && !depends("zone.js"));
    Conventions {
        version,
        component_suffix: schematics.get("type").map_or_else(
            || {
                majority(&components, !recent, |(path, _)| {
                    path.ends_with(".component.ts")
                })
            },
            |t| t.as_str() == Some("component"),
        ),
        service_suffix: majority(&services, !recent, |path| path.ends_with(".service.ts")),
        class_suffix: majority(&components, !recent, |(_, text)| {
            Regex::new(r"export class \w+Component\b").is_ok_and(|re| re.is_match(text))
        }),
        inline_template: schematics
            .flag("inlineTemplate")
            .unwrap_or_else(|| majority(&components, false, |(_, t)| !t.contains("templateUrl"))),
        inline_style: schematics
            .flag("inlineStyle")
            .unwrap_or_else(|| majority(&components, false, |(_, t)| !t.contains("styleUrl"))),
        style,
        standalone_written: !in_module
            && (version < 19
                || majority(&components, false, |(_, t)| t.contains("standalone: true"))),
        in_module,
        on_push: schematics
            .get("changeDetection")
            .and_then(Value::as_str)
            .map_or_else(
                || majority(&components, false, |(_, t)| t.contains("OnPush")),
                |c| c == "OnPush",
            ),
        test,
        library,
        zoneless,
        provider,
        flat: schematics.flag("flat").unwrap_or(false),
        prefix,
    }
}

/// La bibliothèque avec laquelle les tests du projet montent les composants.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Mount {
    TestBed,
    Spectator,
    TestingLibrary,
}

fn spectator(test: &Js) -> &'static str {
    match test.runner {
        Runner::Jest => "@ngneat/spectator/jest",
        Runner::Vitest => "@ngneat/spectator/vitest",
        _ => "@ngneat/spectator",
    }
}

/// Ce qu'un test doit fournir en plus pour une classe déjà écrite ; vide pour une classe neuve.
#[derive(Default)]
struct Extras {
    /// Les imports, lignes complètes.
    imports: String,
    providers: Vec<String>,
    /// Les entrées obligatoires et la valeur qu'on leur donne.
    inputs: Vec<(String, &'static str)>,
}

impl Extras {
    fn listed(&self, provider: Option<&str>) -> String {
        provider
            .map(|p| format!("{p}()"))
            .into_iter()
            .chain(self.providers.iter().cloned())
            .collect::<Vec<_>>()
            .join(", ")
    }

    fn set_inputs(&self, target: &str) -> String {
        self.inputs
            .iter()
            .map(|(name, value)| format!("    {target}.setInput('{name}', {value});\n"))
            .collect()
    }
}

fn component_spec(
    conventions: &Conventions,
    test: &Js,
    class: &str,
    from: &str,
    extras: &Extras,
) -> String {
    let created = test.truthy("component");
    match conventions.library {
        Mount::Spectator if !conventions.in_module => {
            let header = test.header(&["beforeEach", "describe", "expect", "it"]);
            let library = spectator(test);
            let created = test.truthy("spectator.component");
            let imports = &extras.imports;
            let providers = extras.listed(None);
            let factory = if providers.is_empty() {
                class.to_owned()
            } else {
                format!("{{ component: {class}, providers: [{providers}] }}")
            };
            let options = if extras.inputs.is_empty() {
                String::new()
            } else {
                let props: Vec<String> = extras
                    .inputs
                    .iter()
                    .map(|(name, value)| format!("{name}: {value}"))
                    .collect();
                format!("{{ props: {{ {} }} }}", props.join(", "))
            };
            format!(
                "{header}import {{ createComponentFactory, Spectator }} from '{library}';\n{imports}\nimport {{ {class} }} from '{from}';\n\ndescribe('{class}', () => {{\n  let spectator: Spectator<{class}>;\n  const createComponent = createComponentFactory({factory});\n\n  beforeEach(() => {{\n    spectator = createComponent({options});\n  }});\n\n  it('should create', () => {{\n    {created};\n  }});\n}});\n"
            )
        }
        Mount::TestingLibrary if !conventions.in_module => {
            let header = test.header(&["describe", "expect", "it"]);
            let created = test.truthy("fixture.componentInstance");
            let imports = &extras.imports;
            let mut options = Vec::new();
            let providers = extras.listed(None);
            if !providers.is_empty() {
                options.push(format!("providers: [{providers}]"));
            }
            if !extras.inputs.is_empty() {
                let inputs: Vec<String> = extras
                    .inputs
                    .iter()
                    .map(|(name, value)| format!("{name}: {value}"))
                    .collect();
                options.push(format!("inputs: {{ {} }}", inputs.join(", ")));
            }
            let options = if options.is_empty() {
                String::new()
            } else {
                format!(", {{ {} }}", options.join(", "))
            };
            format!(
                "{header}import {{ render }} from '@testing-library/angular';\n{imports}\nimport {{ {class} }} from '{from}';\n\ndescribe('{class}', () => {{\n  it('should create', async () => {{\n    const {{ fixture }} = await render({class}{options});\n\n    {created};\n  }});\n}});\n"
            )
        }
        _ => {
            let header = test.header(&["beforeEach", "describe", "expect", "it"]);
            let setup = if conventions.in_module {
                format!("declarations: [{class}],")
            } else {
                format!("imports: [{class}],")
            };
            let provider_import = conventions.provider.map_or_else(String::new, |name| {
                format!("import {{ {name} }} from '@angular/core';\n")
            });
            let listed = extras.listed(conventions.provider);
            let providers = if listed.is_empty() {
                String::new()
            } else {
                format!("\n      providers: [{listed}],")
            };
            let imports = &extras.imports;
            let inputs = extras.set_inputs("fixture.componentRef");
            let settle = if conventions.zoneless {
                "await fixture.whenStable();"
            } else {
                "fixture.detectChanges();"
            };
            format!(
                "{header}{provider_import}import {{ ComponentFixture, TestBed }} from '@angular/core/testing';\n{imports}\nimport {{ {class} }} from '{from}';\n\ndescribe('{class}', () => {{\n  let component: {class};\n  let fixture: ComponentFixture<{class}>;\n\n  beforeEach(async () => {{\n    await TestBed.configureTestingModule({{\n      {setup}{providers}\n    }}).compileComponents();\n\n    fixture = TestBed.createComponent({class});\n    component = fixture.componentInstance;\n{inputs}    {settle}\n  }});\n\n  it('should create', () => {{\n    {created};\n  }});\n}});\n"
            )
        }
    }
}

fn service_spec(
    conventions: &Conventions,
    test: &Js,
    class: &str,
    from: &str,
    extras: &Extras,
) -> String {
    let imports = &extras.imports;
    let providers = extras.listed(None);
    let header = test.header(&["beforeEach", "describe", "expect", "it"]);
    if conventions.library == Mount::Spectator {
        let library = spectator(test);
        let created = test.truthy("spectator.service");
        let factory = if providers.is_empty() {
            class.to_owned()
        } else {
            format!("{{ service: {class}, providers: [{providers}] }}")
        };
        return format!(
            "{header}import {{ createServiceFactory, SpectatorService }} from '{library}';\n{imports}\nimport {{ {class} }} from '{from}';\n\ndescribe('{class}', () => {{\n  let spectator: SpectatorService<{class}>;\n  const createService = createServiceFactory({factory});\n\n  beforeEach(() => {{\n    spectator = createService();\n  }});\n\n  it('should be created', () => {{\n    {created};\n  }});\n}});\n"
        );
    }
    let created = test.truthy("service");
    let module = if providers.is_empty() {
        "{}".to_owned()
    } else {
        format!("{{\n      providers: [{providers}],\n    }}")
    };
    format!(
        "{header}import {{ TestBed }} from '@angular/core/testing';\n{imports}\nimport {{ {class} }} from '{from}';\n\ndescribe('{class}', () => {{\n  let service: {class};\n\n  beforeEach(() => {{\n    TestBed.configureTestingModule({module});\n    service = TestBed.inject({class});\n  }});\n\n  it('should be created', () => {{\n    {created};\n  }});\n}});\n"
    )
}

/// Une directive ou un pipe : une simple instance suffit.
fn instance_spec(test: &Js, class: &str, from: &str) -> String {
    let header = test.header(&["describe", "expect", "it"]);
    let created = test.truthy(&format!("new {class}()"));
    format!(
        "{header}import {{ {class} }} from '{from}';\n\ndescribe('{class}', () => {{\n  it('should create an instance', () => {{\n    {created};\n  }});\n}});\n"
    )
}

/// Une garde ou un intercepteur fonctionnel s'appelle dans un contexte d'injection.
fn function_spec(test: &Js, name: &str, guard: bool, from: &str) -> String {
    let header = test.header(&["beforeEach", "describe", "expect", "it"]);
    let (kind, package, local, parameters) = if guard {
        (
            "CanActivateFn",
            "@angular/router",
            "executeGuard",
            "(...guardParameters) =>\n    TestBed.runInInjectionContext(() => NAME(...guardParameters))",
        )
    } else {
        (
            "HttpInterceptorFn",
            "@angular/common/http",
            "interceptor",
            "(request, next) =>\n    TestBed.runInInjectionContext(() => NAME(request, next))",
        )
    };
    let body = parameters.replace("NAME", name);
    let created = test.truthy(local);
    format!(
        "{header}import {{ TestBed }} from '@angular/core/testing';\nimport {{ {kind} }} from '{package}';\n\nimport {{ {name} }} from '{from}';\n\ndescribe('{name}', () => {{\n  const {local}: {kind} = {body};\n\n  beforeEach(() => {{\n    TestBed.configureTestingModule({{}});\n  }});\n\n  it('should be created', () => {{\n    {created};\n  }});\n}});\n"
    )
}

/// Ajoute au plan le test de `stem`, rangé comme les autres, s'il en faut un.
fn add_spec(
    context: &Context,
    conventions: &Conventions,
    dir: &Path,
    stem: &str,
    plan: &mut Plan,
    content: impl FnOnce(&Js, &str) -> String,
) {
    if let Some(test) = &conventions.test {
        let (path, from) = specs::place(context, dir, stem, "ts", "spec");
        plan.test(path, content(test, &from), test.label());
    }
}

fn component(context: &Context, conventions: &Conventions) -> Plan {
    let name = context.name().without("component");
    let kebab = name.kebab();
    let stem = if conventions.component_suffix {
        format!("{kebab}.component")
    } else {
        kebab.clone()
    };
    let class = if conventions.class_suffix {
        format!("{}Component", name.pascal())
    } else {
        name.pascal()
    };
    // Pas de dossier « user/user » quand on est déjà dans le dossier du composant.
    let own_folder = context.dir.file_name().is_some_and(|f| f == kebab.as_str());
    let dir = if conventions.flat || own_folder {
        context.dir.clone()
    } else {
        context.dir.join(&kebab)
    };
    let selector = format!("{}-{kebab}", conventions.prefix);

    let mut core = vec!["Component"];
    if conventions.on_push {
        core.insert(0, "ChangeDetectionStrategy");
    }
    let mut meta = vec![format!("  selector: '{selector}',")];
    if conventions.standalone_written {
        meta.push("  standalone: true,".to_owned());
    }
    if conventions.in_module {
        if conventions.version >= 19 {
            meta.push("  standalone: false,".to_owned());
        }
    } else {
        meta.push("  imports: [],".to_owned());
    }
    meta.push(if conventions.inline_template {
        format!("  template: `<p>{kebab} works!</p>`,")
    } else {
        format!("  templateUrl: './{stem}.html',")
    });
    meta.push(if conventions.inline_style {
        "  styles: ``,".to_owned()
    } else if conventions.version >= 17 {
        format!("  styleUrl: './{stem}.{}',", conventions.style)
    } else {
        format!("  styleUrls: ['./{stem}.{}'],", conventions.style)
    });
    if conventions.on_push {
        meta.push("  changeDetection: ChangeDetectionStrategy.OnPush,".to_owned());
    }
    let source = format!(
        "import {{ {} }} from '@angular/core';\n\n@Component({{\n{}\n}})\nexport class {class} {{}}\n",
        core.join(", "),
        meta.join("\n"),
    );

    let mut plan = Plan::default();
    plan.file(dir.join(format!("{stem}.ts")), source);
    if !conventions.inline_template {
        plan.file(
            dir.join(format!("{stem}.html")),
            format!("<p>{kebab} works!</p>\n"),
        );
    }
    if !conventions.inline_style {
        plan.file(
            dir.join(format!("{stem}.{}", conventions.style)),
            String::new(),
        );
    }
    add_spec(
        context,
        conventions,
        &dir,
        &stem,
        &mut plan,
        |test, from| component_spec(conventions, test, &class, from, &Extras::default()),
    );
    if conventions.in_module {
        declare(context, &dir, &stem, &class, &mut plan);
    }
    plan
}

/// Ajoute la classe aux `declarations` du `NgModule` le plus proche.
fn declare(context: &Context, dir: &Path, stem: &str, class: &str, plan: &mut Plan) {
    let modules: Vec<_> = context
        .paths()
        .filter(|p| {
            p.to_str()
                .is_some_and(|p| p.ends_with(".module.ts") && !p.ends_with("-routing.module.ts"))
        })
        .collect();
    let Some(module) = modules
        .iter()
        .filter(|m| m.parent().is_some_and(|parent| dir.starts_with(parent)))
        .max_by_key(|m| m.components().count())
    else {
        return;
    };
    let Ok(text) = fs::read_to_string(module) else {
        return;
    };
    let from = super::relative_import(module, &dir.join(stem));
    if let Some(updated) = super::register(&text, "declarations", class, &from) {
        plan.edit.push((module.clone(), updated));
    }
}

/// Une page : un composant et sa route, chargée à la demande, dans le fichier de routes le plus proche.
fn page(context: &Context, conventions: &Conventions) -> Plan {
    let mut plan = component(context, conventions);
    let name = context.name().without("component").without("page");
    let Some((source, class)) = plan.create.first().and_then(|(path, text)| {
        let class = text
            .split("export class ")
            .nth(1)?
            .split([' ', '{'])
            .next()?;
        Some((path.with_extension(""), class.to_owned()))
    }) else {
        return plan;
    };
    let routes: Vec<PathBuf> = context
        .paths()
        .filter(|p| {
            p.to_str()
                .is_some_and(|p| p.ends_with(".routes.ts") || p.ends_with("-routing.module.ts"))
        })
        .collect();
    // Le plus proche au-dessus du dossier, sinon celui de l'application.
    let near = routes
        .iter()
        .filter(|r| r.parent().is_some_and(|p| context.dir.starts_with(p)))
        .max_by_key(|r| r.components().count())
        .or_else(|| {
            routes
                .iter()
                .find(|r| r.file_name().is_some_and(|f| f == "app.routes.ts"))
        });
    if let Some(file) = near
        && let Ok(text) = fs::read_to_string(file)
    {
        let from = super::relative_import(file, &source);
        let route = format!(
            "{{ path: '{}', loadComponent: () => import('{from}').then((m) => m.{class}) }}",
            name.kebab()
        );
        if let Some(updated) = add_route(&text, &route) {
            plan.edit.push((file.clone(), updated));
        }
    }
    plan
}

/// Ajoute `route` au tableau des routes, avant le « ** » qui attraperait tout.
fn add_route(text: &str, route: &str) -> Option<String> {
    let start = Regex::new(r":\s*Routes\s*=\s*\[").ok()?.find(text)?.end();
    let mut depth = 1;
    let mut end = None;
    for (i, c) in text[start..].char_indices() {
        match c {
            '[' => depth += 1,
            ']' => {
                depth -= 1;
                if depth == 0 {
                    end = Some(start + i);
                    break;
                }
            }
            _ => {}
        }
    }
    let end = end?;
    let list = &text[start..end];
    let catch_all = Regex::new(r#"\{\s*path:\s*['"]\*\*['"]"#)
        .ok()?
        .find(list)
        .map(|m| start + m.start());
    if let Some(at) = catch_all {
        return Some(format!("{}{route},\n  {}", &text[..at], &text[at..]));
    }
    let kept = text[..end].trim_end();
    let comma = if kept.ends_with(['[', ',']) { "" } else { "," };
    Some(format!("{kept}{comma}\n  {route},\n{}", &text[end..]))
}

/// Un fichier seul et, s'il en faut un, son test.
fn single(
    context: &Context,
    conventions: &Conventions,
    stem: &str,
    source: String,
    spec: impl FnOnce(&Js, &str) -> String,
) -> Plan {
    let mut plan = Plan::default();
    plan.file(context.dir.join(format!("{stem}.ts")), source);
    add_spec(context, conventions, &context.dir, stem, &mut plan, spec);
    plan
}

fn stem(name: &Name, kind: &str, suffix: bool) -> String {
    if suffix {
        format!("{}.{kind}", name.kebab())
    } else {
        name.kebab()
    }
}

pub(super) fn plan(context: &Context, kind: Kind) -> Result<Plan, String> {
    let conventions = conventions(context);
    Ok(match kind {
        Kind::AngularComponent => component(context, &conventions),
        Kind::AngularPage => page(context, &conventions),
        Kind::AngularService => {
            let name = context.name().without("service");
            let stem = stem(&name, "service", conventions.service_suffix);
            let class = if conventions.service_suffix {
                format!("{}Service", name.pascal())
            } else {
                name.pascal()
            };
            let source = format!(
                "import {{ Injectable }} from '@angular/core';\n\n@Injectable({{\n  providedIn: 'root',\n}})\nexport class {class} {{}}\n"
            );
            single(context, &conventions, &stem, source, |test, from| {
                service_spec(&conventions, test, &class, from, &Extras::default())
            })
        }
        Kind::AngularDirective => {
            let name = context.name().without("directive");
            let stem = stem(&name, "directive", conventions.component_suffix);
            let class = if conventions.class_suffix {
                format!("{}Directive", name.pascal())
            } else {
                name.pascal()
            };
            let selector = format!(
                "{}{}",
                Name::new(&conventions.prefix).camel(),
                name.pascal()
            );
            let standalone = if conventions.standalone_written {
                "\n  standalone: true,"
            } else {
                ""
            };
            let source = format!(
                "import {{ Directive }} from '@angular/core';\n\n@Directive({{\n  selector: '[{selector}]',{standalone}\n}})\nexport class {class} {{}}\n"
            );
            single(context, &conventions, &stem, source, |test, from| {
                instance_spec(test, &class, from)
            })
        }
        Kind::AngularPipe => {
            let name = context.name().without("pipe");
            let stem = stem(&name, "pipe", true);
            let class = format!("{}Pipe", name.pascal());
            let pipe = name.camel();
            let standalone = if conventions.standalone_written {
                "\n  standalone: true,"
            } else {
                ""
            };
            let source = format!(
                "import {{ Pipe, PipeTransform }} from '@angular/core';\n\n@Pipe({{\n  name: '{pipe}',{standalone}\n}})\nexport class {class} implements PipeTransform {{\n  transform(value: unknown): unknown {{\n    return value;\n  }}\n}}\n"
            );
            single(context, &conventions, &stem, source, |test, from| {
                instance_spec(test, &class, from)
            })
        }
        Kind::AngularGuard => {
            let name = context.name().without("guard");
            let stem = stem(&name, "guard", true);
            let source = format!(
                "import {{ CanActivateFn }} from '@angular/router';\n\nexport const {}Guard: CanActivateFn = (route, state) => {{\n  return true;\n}};\n",
                name.camel()
            );
            let function = format!("{}Guard", name.camel());
            single(context, &conventions, &stem, source, |test, from| {
                function_spec(test, &function, true, from)
            })
        }
        Kind::AngularInterceptor => {
            let name = context.name().without("interceptor");
            let stem = stem(&name, "interceptor", true);
            let source = format!(
                "import {{ HttpInterceptorFn }} from '@angular/common/http';\n\nexport const {}Interceptor: HttpInterceptorFn = (request, next) => {{\n  return next(request);\n}};\n",
                name.camel()
            );
            let function = format!("{}Interceptor", name.camel());
            single(context, &conventions, &stem, source, |test, from| {
                function_spec(test, &function, false, from)
            })
        }
        Kind::AngularModel => {
            let name = context.name().without("model");
            let stem = stem(&name, "model", true);
            let mut plan = Plan::default();
            plan.file(
                context.dir.join(format!("{stem}.ts")),
                format!("export interface {} {{\n  id: string;\n}}\n", name.pascal()),
            );
            plan
        }
        _ => return Err("Modèle inconnu".to_owned()),
    })
}

/// Le test d'une classe, d'une garde ou d'un intercepteur déjà écrits.
pub(super) fn existing_spec(
    context: &Context,
    path: &Path,
    source: &str,
) -> Option<(PathBuf, String, &'static str)> {
    let conventions = conventions(context);
    // Demandé à la main : `skipTests` ne vaut que pour les créations.
    let test = conventions
        .test
        .clone()
        .or_else(|| specs::javascript(context))
        .unwrap_or_else(|| {
            let runner = if conventions.version >= 21 {
                Runner::Vitest
            } else {
                Runner::Jasmine
            };
            Js::new(runner, false)
        });
    let file = path.file_stem()?.to_str()?;
    let (target, from) = specs::place(context, path.parent()?, file, "ts", "spec");

    let found = |pattern: &str| {
        Regex::new(pattern)
            .ok()?
            .captures(source)
            .map(|c| c[1].to_owned())
    };
    if let Some(name) = found(r"export const (\w+)\s*:\s*CanActivate\w*Fn\b") {
        let content = function_spec(&test, &name, true, &from);
        return Some((target, content, test.label()));
    }
    if let Some(name) = found(r"export const (\w+)\s*:\s*HttpInterceptorFn\b") {
        let content = function_spec(&test, &name, false, &from);
        return Some((target, content, test.label()));
    }
    let decorator = found(r"@(Component|Injectable|Directive|Pipe)\s*\(").unwrap_or_default();
    if decorator.is_empty() {
        return None;
    }
    let class = found(r"export (?:default )?class (\w+)")?;
    let extras = extras(source, &from, conventions.version);
    let content = match decorator.as_str() {
        "Component" => component_spec(&conventions, &test, &class, &from, &extras),
        "Injectable" => service_spec(&conventions, &test, &class, &from, &extras),
        // Sans dépendance, une instance suffit ; sinon l'injecteur la construit.
        _ if extras.providers.is_empty() && !source.contains("inject(") => {
            instance_spec(&test, &class, &from)
        }
        _ => {
            let header = test.header(&["describe", "expect", "it"]);
            let imports = &extras.imports;
            let providers = extras
                .providers
                .iter()
                .cloned()
                .chain([class.clone()])
                .collect::<Vec<_>>()
                .join(", ");
            let created = test.truthy(&format!("TestBed.inject({class})"));
            format!(
                "{header}import {{ TestBed }} from '@angular/core/testing';\n{imports}\nimport {{ {class} }} from '{from}';\n\ndescribe('{class}', () => {{\n  it('should create an instance', () => {{\n    TestBed.configureTestingModule({{\n      providers: [{providers}],\n    }});\n    {created};\n  }});\n}});\n"
            )
        }
    };
    let methods = super::existing::methods(source);
    Some((
        target,
        super::existing::pending(content, &test, &methods),
        test.label(),
    ))
}

/// Ce que la classe demande à l'injection : le client HTTP et le routeur ont leur version de test, les autres
/// services du projet sont remplacés par un objet vide, à compléter avec ce que le test attend d'eux.
fn extras(source: &str, from: &str, version: u32) -> Extras {
    let mut extras = Extras::default();
    let imported = super::existing::imported(source);
    // Le test peut être rangé dans `__tests__` : les chemins relatifs remontent d'un cran.
    let rebase = |module: &str| {
        if from.starts_with("../") && module.starts_with('.') {
            format!("../{}", module.strip_prefix("./").unwrap_or(module))
        } else {
            module.to_owned()
        }
    };
    let mut lines: Vec<(String, String)> = Vec::new();
    let mut need = |symbol: &str, module: String| {
        lines.push((symbol.to_owned(), module));
    };
    for dependency in super::existing::injected(source) {
        match dependency.as_str() {
            "HttpClient" if version >= 15 => {
                need("provideHttpClient", "@angular/common/http".to_owned());
                need(
                    "provideHttpClientTesting",
                    "@angular/common/http/testing".to_owned(),
                );
                extras.providers.push("provideHttpClient()".to_owned());
                extras
                    .providers
                    .push("provideHttpClientTesting()".to_owned());
            }
            "HttpClient" => {
                need(
                    "HttpClientTestingModule",
                    "@angular/common/http/testing".to_owned(),
                );
                need("importProvidersFrom", "@angular/core".to_owned());
                extras
                    .providers
                    .push("importProvidersFrom(HttpClientTestingModule)".to_owned());
            }
            "Router" | "ActivatedRoute" => {
                if !extras.providers.iter().any(|p| p == "provideRouter([])") {
                    need("provideRouter", "@angular/router".to_owned());
                    extras.providers.push("provideRouter([])".to_owned());
                }
            }
            // Ce qu'Angular fournit sans rien demander.
            "ElementRef" | "ChangeDetectorRef" | "Renderer2" | "DestroyRef" | "NgZone"
            | "Injector" | "ViewContainerRef" | "TemplateRef" | "DOCUMENT" => {}
            other => {
                let Some(module) = imported.get(other) else {
                    continue;
                };
                if module.starts_with("@angular/") {
                    continue;
                }
                need(other, rebase(module));
                extras
                    .providers
                    .push(format!("{{ provide: {other}, useValue: {{}} }}"));
            }
        }
    }
    for (symbol, module) in lines {
        extras
            .imports
            .push_str(&format!("import {{ {symbol} }} from '{module}';\n"));
    }
    extras.inputs = super::existing::required_inputs(source);
    extras
}

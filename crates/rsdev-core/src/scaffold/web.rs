//! React, Vue, Svelte, NestJS et TypeScript : les fichiers déjà là donnent le nommage, le rangement et le style.

use std::{
    fs,
    path::{Path, PathBuf},
};

use regex::Regex;

use super::{
    Context, Kind, Name, Plan,
    specs::{self, Js},
};
use crate::stack::package_dependencies;

/// Comment le code s'écrit ici : points-virgules et guillemets.
struct Writing {
    semi: &'static str,
    quote: char,
}

impl Writing {
    fn of(samples: &[(std::path::PathBuf, String)]) -> Writing {
        let imports: Vec<&str> = samples
            .iter()
            .flat_map(|(_, text)| text.lines())
            .filter(|l| l.starts_with("import "))
            .collect();
        let with_semi = imports
            .iter()
            .filter(|l| l.trim_end().ends_with(';'))
            .count();
        let doubles = imports.iter().filter(|l| l.contains('"')).count();
        Writing {
            semi: if imports.is_empty() || with_semi * 2 > imports.len() {
                ";"
            } else {
                ""
            },
            quote: if doubles * 2 > imports.len() {
                '"'
            } else {
                '\''
            },
        }
    }

    /// Les imports écrits par l'outil de test, avec les guillemets et points-virgules d'ici.
    fn adapted(&self, imports: &str) -> String {
        let quoted = imports.replace('\'', &self.quote.to_string());
        if self.semi.is_empty() {
            quoted.replace(";\n", "\n")
        } else {
            quoted
        }
    }

    fn import(&self, what: &str, from: &str) -> String {
        let (q, s) = (self.quote, self.semi);
        format!("import {what} from {q}{from}{q}{s}\n")
    }
}

fn dependencies(context: &Context) -> std::collections::BTreeMap<String, String> {
    context
        .dir
        .ancestors()
        .take_while(|d| d.starts_with(&context.stack.root))
        .filter_map(|d| fs::read_to_string(d.join("package.json")).ok())
        .filter_map(|text| serde_json::from_str(&text).ok())
        .flat_map(|json| package_dependencies(&json))
        .collect()
}

/// Le test d'un fichier JavaScript : ses imports (ceux de l'outil puis `imports`), et un seul cas.
fn case(
    writing: &Writing,
    test: &Js,
    imports: &str,
    subject: &str,
    title: &str,
    body: &[String],
) -> String {
    let s = writing.semi;
    let names: &[&str] = &["describe", "expect", "it"];
    let header = writing.adapted(&test.header(names));
    let lines: String = body.iter().map(|line| format!("    {line}{s}\n")).collect();
    let gap = if header.is_empty() && imports.is_empty() {
        ""
    } else {
        "\n"
    };
    format!(
        "{header}{imports}{gap}describe('{subject}', () => {{\n  it('{title}', () => {{\n{lines}  }}){s}\n}}){s}\n"
    )
}

fn file_stem(path: &Path) -> String {
    path.file_stem()
        .map_or_else(String::new, |s| s.to_string_lossy().into_owned())
}

/// Le nom de fichier d'un composant, dans le style de ceux qui existent.
fn component_file_name(samples: &[(std::path::PathBuf, String)], name: &Name) -> String {
    let stems: Vec<String> = samples
        .iter()
        .map(|(path, _)| file_stem(path))
        .filter(|s| {
            !matches!(
                s.as_str(),
                "index" | "main" | "App" | "app" | "page" | "layout"
            )
        })
        .collect();
    let kebab = stems
        .iter()
        .filter(|s| s.chars().all(|c| !c.is_uppercase()))
        .count();
    if !stems.is_empty() && kebab * 2 > stems.len() {
        name.kebab()
    } else {
        name.pascal()
    }
}

fn is_source(path: &str, extensions: &[&str]) -> bool {
    !path.contains(".test.")
        && !path.contains(".spec.")
        && !path.contains(".stories.")
        && extensions.iter().any(|e| path.ends_with(e))
}

fn react_component(context: &Context) -> Plan {
    let name = context.name();
    let samples = context.samples(|p| is_source(p, &[".tsx", ".jsx"]));
    let typescript = samples
        .iter()
        .any(|(p, _)| p.extension().is_some_and(|e| e == "tsx"))
        || context.module.join("tsconfig.json").exists();
    let ext = if typescript { "tsx" } else { "jsx" };
    let writing = Writing::of(&samples);
    let dependencies = dependencies(context);
    let class = name.pascal();
    let file = component_file_name(&samples, &name);

    // « Button/Button.tsx » ou « Button/index.tsx » : un dossier par composant.
    let foldered = samples
        .iter()
        .filter(|(path, _)| {
            let folder = path
                .parent()
                .and_then(Path::file_name)
                .map(|f| f.to_string_lossy().into_owned());
            folder.is_some_and(|f| f == file_stem(path) || file_stem(path) == "index")
        })
        .count()
        * 2
        > samples.len();
    let dir = if foldered && context.dir.file_name().is_none_or(|f| f != file.as_str()) {
        context.dir.join(&file)
    } else {
        context.dir.clone()
    };

    let module_style = ["module.scss", "module.css", "module.less"]
        .into_iter()
        .find(|suffix| {
            context
                .paths()
                .any(|p| p.to_string_lossy().ends_with(suffix))
        });
    let default = samples
        .iter()
        .filter(|(_, t)| t.contains("export default"))
        .count()
        * 2
        > samples.len()
        || samples.is_empty();
    let arrows = Regex::new(r"(?m)^(export )?const [A-Z]\w*(: [\w.<>]+)? = ").ok();
    let arrow = !samples.is_empty()
        && samples
            .iter()
            .filter(|(_, t)| arrows.as_ref().is_some_and(|re| re.is_match(t)))
            .count()
            * 2
            > samples.len();

    let s = writing.semi;
    let mut source = String::new();
    if module_style.is_some() {
        let style = module_style.unwrap_or_default();
        source.push_str(&writing.import("styles", &format!("./{file}.{style}")));
        source.push('\n');
    }
    let class_name = if module_style.is_some() {
        " className={styles.root}"
    } else {
        ""
    };
    let (props, argument) = if typescript {
        source.push_str(&format!(
            "export interface {class}Props {{\n  className?: string{s}\n}}\n\n"
        ));
        (
            format!("{{ className }}: {class}Props"),
            " className={className}",
        )
    } else {
        ("{ className }".to_owned(), " className={className}")
    };
    let attributes = if module_style.is_some() {
        class_name
    } else {
        argument
    };
    let body = format!("return <div{attributes}>{class}</div>{s}");
    if arrow {
        let export = if default { "" } else { "export " };
        source.push_str(&format!(
            "{export}const {class} = ({props}) => {{\n  {body}\n}}{s}\n"
        ));
        if default {
            source.push_str(&format!("\nexport default {class}{s}\n"));
        }
    } else {
        let export = if default {
            "export default "
        } else {
            "export "
        };
        source.push_str(&format!(
            "{export}function {class}({props}) {{\n  {body}\n}}\n"
        ));
    }

    let mut plan = Plan::default();
    plan.file(dir.join(format!("{file}.{ext}")), source);
    if let Some(style) = module_style {
        plan.file(
            dir.join(format!("{file}.{style}")),
            ".root {\n}\n".to_owned(),
        );
    }
    if let Some(test) = specs::javascript(context) {
        let (path, from) = specs::place(context, &dir, &file, ext, "test");
        let what = if default {
            class.clone()
        } else {
            format!("{{ {class} }}")
        };
        let library = dependencies.contains_key("@testing-library/react");
        let mut imports = if library {
            writing.import("{ render, screen }", "@testing-library/react")
        } else {
            writing.import("{ renderToStaticMarkup }", "react-dom/server")
        };
        imports.push('\n');
        imports.push_str(&writing.import(&what, &from));
        // Sans Testing Library, le rendu en texte de React suffit et n'a pas besoin d'un DOM.
        let body = if library {
            vec![
                format!("render(<{class} />)"),
                test.truthy(&format!("screen.getByText('{class}')")),
            ]
        } else {
            vec![test.truthy(&format!(
                "renderToStaticMarkup(<{class} />).includes('{class}')"
            ))]
        };
        plan.test(
            path,
            case(&writing, &test, &imports, &class, "renders", &body),
            test.label(),
        );
    }
    // Un baril « index.ts » à côté, quand les dossiers de composants en ont un.
    if foldered
        && context
            .paths()
            .any(|p| p.file_name().is_some_and(|f| f == "index.ts"))
        && !dir.join("index.ts").exists()
    {
        let q = writing.quote;
        let line = if default {
            format!("export {{ default as {class} }} from {q}./{file}{q}{s}\n")
        } else {
            format!("export * from {q}./{file}{q}{s}\n")
        };
        plan.file(dir.join("index.ts"), line);
    }
    plan
}

fn hook(context: &Context, vue: bool) -> Plan {
    let mut name = context.name();
    // « useAuth » comme « auth ».
    let text = name.camel();
    if let Some(rest) = text.strip_prefix("use")
        && rest.starts_with(char::is_uppercase)
    {
        name = Name::new(rest);
    }
    let function = format!("use{}", name.pascal());
    let samples = context.samples(|p| is_source(p, &[".ts", ".js", ".tsx"]));
    let writing = Writing::of(&samples);
    let typescript = context
        .paths()
        .any(|p| p.extension().is_some_and(|e| e == "ts" || e == "tsx"));
    let ext = if typescript { "ts" } else { "js" };
    let kebab = context.paths().any(|p| file_stem(&p).starts_with("use-"));
    let file = if kebab {
        format!("use-{}", name.kebab())
    } else {
        function.clone()
    };
    let s = writing.semi;
    let source = if vue {
        format!(
            "{}\nexport function {function}() {{\n  const value = ref(null){s}\n\n  return {{ value }}{s}\n}}\n",
            writing.import("{ ref }", "vue")
        )
    } else {
        format!(
            "{}\nexport function {function}() {{\n  const [value, setValue] = useState(null){s}\n\n  return {{ value, setValue }}{s}\n}}\n",
            writing.import("{ useState }", "react")
        )
    };
    let mut plan = Plan::default();
    plan.file(context.dir.join(format!("{file}.{ext}")), source);
    let library = dependencies(context).contains_key("@testing-library/react");
    // Un hook React ne s'appelle que depuis un composant : il faut Testing Library pour le tester.
    if (vue || library)
        && let Some(test) = specs::javascript(context)
    {
        let (path, from) = specs::place(context, &context.dir, &file, ext, "test");
        let mut imports = String::new();
        if !vue {
            imports.push_str(&writing.import("{ renderHook }", "@testing-library/react"));
            imports.push('\n');
        }
        imports.push_str(&writing.import(&format!("{{ {function} }}"), &from));
        let body = if vue {
            vec![
                format!("const {{ value }} = {function}()"),
                test.truthy("value"),
            ]
        } else {
            vec![
                format!("const {{ result }} = renderHook(() => {function}())"),
                test.truthy("result.current"),
            ]
        };
        plan.test(
            path,
            case(
                &writing,
                &test,
                &imports,
                &function,
                "gives its state",
                &body,
            ),
            test.label(),
        );
    }
    plan
}

fn vue_component(context: &Context) -> Plan {
    let name = context.name();
    let samples = context.samples(|p| p.ends_with(".vue"));
    let file = component_file_name(&samples, &name);
    let share = |test: &dyn Fn(&str) -> bool, default: bool| {
        if samples.is_empty() {
            default
        } else {
            samples.iter().filter(|(_, t)| test(t)).count() * 2 > samples.len()
        }
    };
    let typescript = share(
        &|t| t.contains("lang=\"ts\""),
        dependencies(context).contains_key("typescript"),
    );
    let setup = share(
        &|t| t.contains("<script setup") || (t.contains("<script") && t.contains(" setup")),
        true,
    );
    let scoped = share(
        &|t| t.contains("<style scoped") || t.contains(" scoped"),
        true,
    );
    let style_lang = ["scss", "less"]
        .into_iter()
        .find(|lang| share(&|t| t.contains(&format!("lang=\"{lang}\"")), false));
    let template_first = share(
        &|t| {
            t.find("<template")
                .is_some_and(|a| t.find("<script").is_none_or(|b| a < b))
        },
        false,
    );
    let lang = if typescript { " lang=\"ts\"" } else { "" };
    let script = if setup {
        format!("<script setup{lang}>\n</script>\n")
    } else {
        format!(
            "<script{lang}>\nimport {{ defineComponent }} from 'vue';\n\nexport default defineComponent({{\n  name: '{}',\n}});\n</script>\n",
            name.pascal()
        )
    };
    let template = format!(
        "<template>\n  <div class=\"{}\">{}</div>\n</template>\n",
        name.kebab(),
        name.pascal()
    );
    let style = format!(
        "<style{}{}>\n</style>\n",
        if scoped { " scoped" } else { "" },
        style_lang.map_or_else(String::new, |l| format!(" lang=\"{l}\""))
    );
    let source = if template_first {
        format!("{template}\n{script}\n{style}")
    } else {
        format!("{script}\n{template}\n{style}")
    };
    let mut plan = Plan::default();
    plan.file(context.dir.join(format!("{file}.vue")), source);
    let dependencies = dependencies(context);
    let testing_library = dependencies.contains_key("@testing-library/vue");
    if (testing_library || dependencies.contains_key("@vue/test-utils"))
        && let Some(test) = specs::javascript(context)
    {
        let class = name.pascal();
        let ext = if typescript { "ts" } else { "js" };
        let (path, from) = specs::place(context, &context.dir, &file, ext, "spec");
        let writing = Writing::of(&context.samples(|p| is_source(p, &[".ts", ".js"])));
        let mut imports = if testing_library {
            writing.import("{ render, screen }", "@testing-library/vue")
        } else {
            writing.import("{ mount }", "@vue/test-utils")
        };
        imports.push('\n');
        imports.push_str(&writing.import(&class, &format!("{from}.vue")));
        let body = if testing_library {
            vec![
                format!("render({class})"),
                test.truthy(&format!("screen.getByText('{class}')")),
            ]
        } else {
            vec![
                format!("const wrapper = mount({class})"),
                test.truthy(&format!("wrapper.text().includes('{class}')")),
            ]
        };
        plan.test(
            path,
            case(&writing, &test, &imports, &class, "renders", &body),
            test.label(),
        );
    }
    plan
}

fn svelte_component(context: &Context) -> Plan {
    let name = context.name();
    let samples = context.samples(|p| p.ends_with(".svelte"));
    let file = component_file_name(&samples, &name);
    let typescript = samples.iter().any(|(_, t)| t.contains("lang=\"ts\""))
        || context.module.join("tsconfig.json").exists();
    let lang = if typescript { " lang=\"ts\"" } else { "" };
    let mut plan = Plan::default();
    plan.file(
        context.dir.join(format!("{file}.svelte")),
        format!(
            "<script{lang}>\n</script>\n\n<div class=\"{}\">{}</div>\n\n<style>\n</style>\n",
            name.kebab(),
            name.pascal()
        ),
    );
    if dependencies(context).contains_key("@testing-library/svelte")
        && let Some(test) = specs::javascript(context)
    {
        let class = name.pascal();
        let ext = if typescript { "ts" } else { "js" };
        let (path, from) = specs::place(context, &context.dir, &file, ext, "test");
        let writing = Writing::of(&context.samples(|p| is_source(p, &[".ts", ".js"])));
        let mut imports = writing.import("{ render, screen }", "@testing-library/svelte");
        imports.push('\n');
        imports.push_str(&writing.import(&class, &format!("{from}.svelte")));
        let body = vec![
            format!("render({class})"),
            test.truthy(&format!("screen.getByText('{class}')")),
        ];
        plan.test(
            path,
            case(&writing, &test, &imports, &class, "renders", &body),
            test.label(),
        );
    }
    plan
}

fn nest(context: &Context, kind: Kind) -> Plan {
    let (suffix, decorator, meta) = match kind {
        Kind::NestModule => ("module", "Module", "{}".to_owned()),
        Kind::NestController => (
            "controller",
            "Controller",
            format!("'{}'", context.name().without("controller").kebab()),
        ),
        _ => ("service", "Injectable", String::new()),
    };
    let name = context.name().without(suffix);
    let kebab = name.kebab();
    let dir = if context.dir.file_name().is_some_and(|f| f == kebab.as_str()) {
        context.dir.clone()
    } else {
        context.dir.join(&kebab)
    };
    let class = format!("{}{}", name.pascal(), super::capitalized(suffix));
    let source = format!(
        "import {{ {decorator} }} from '@nestjs/common';\n\n@{decorator}({meta})\nexport class {class} {{}}\n"
    );
    let mut plan = Plan::default();
    let stem = format!("{kebab}.{suffix}");
    register_nest(context, kind, &class, &dir.join(&stem), &mut plan);
    plan.file(dir.join(format!("{stem}.ts")), source);
    // `nest new` teste avec Jest : c'est l'outil quand rien d'autre n'est annoncé.
    if kind != Kind::NestModule {
        let test =
            specs::javascript(context).unwrap_or_else(|| Js::new(specs::Runner::Jest, false));
        let (path, from) = specs::place(context, &dir, &stem, "ts", "spec");
        let header = test.header(&["beforeEach", "describe", "expect", "it"]);
        let list = if kind == Kind::NestController {
            "controllers"
        } else {
            "providers"
        };
        let created = test.truthy("instance");
        plan.test(
            path,
            format!(
                "{header}import {{ Test, TestingModule }} from '@nestjs/testing';\n\nimport {{ {class} }} from '{from}';\n\ndescribe('{class}', () => {{\n  let instance: {class};\n\n  beforeEach(async () => {{\n    const module: TestingModule = await Test.createTestingModule({{\n      {list}: [{class}],\n    }}).compile();\n\n    instance = module.get<{class}>({class});\n  }});\n\n  it('should be defined', () => {{\n    {created};\n  }});\n}});\n"
            ),
            test.label(),
        );
    }
    plan
}

/// Déclare la classe dans le module le plus proche, comme le fait `nest generate`.
fn register_nest(context: &Context, kind: Kind, class: &str, source: &Path, plan: &mut Plan) {
    let new_module = source.with_extension("module.ts");
    let modules: Vec<PathBuf> = context
        .paths()
        .filter(|p| p.to_str().is_some_and(|p| p.ends_with(".module.ts")))
        .filter(|p| *p != new_module)
        .collect();
    let Some(module) = modules
        .iter()
        .filter(|m| m.parent().is_some_and(|p| source.starts_with(p)))
        .max_by_key(|m| m.components().count())
    else {
        return;
    };
    let key = match kind {
        Kind::NestModule => "imports",
        Kind::NestController => "controllers",
        _ => "providers",
    };
    if let Ok(text) = fs::read_to_string(module)
        && let Some(updated) =
            super::register(&text, key, class, &super::relative_import(module, source))
    {
        plan.edit.push((module.to_path_buf(), updated));
    }
}

fn typescript(context: &Context, interface: bool) -> Plan {
    let name = context.name();
    let samples = context.samples(|p| is_source(p, &[".ts"]));
    let writing = Writing::of(&samples);
    let file = component_file_name(&samples, &name);
    // Les noms en minuscules l'emportent pour les fichiers qui ne sont pas des composants.
    let file = if samples.is_empty() {
        name.kebab()
    } else {
        file
    };
    let source = if interface {
        format!(
            "export interface {} {{\n  id: string{}\n}}\n",
            name.pascal(),
            writing.semi
        )
    } else {
        format!("export class {} {{}}\n", name.pascal())
    };
    let mut plan = Plan::default();
    plan.file(context.dir.join(format!("{file}.ts")), source);
    if !interface && let Some(test) = specs::javascript(context) {
        let class = name.pascal();
        let (path, from) = specs::place(context, &context.dir, &file, "ts", "spec");
        let imports = writing.import(&format!("{{ {class} }}"), &from);
        let body = vec![test.truthy(&format!("new {class}()"))];
        plan.test(
            path,
            case(&writing, &test, &imports, &class, "can be created", &body),
            test.label(),
        );
    }
    plan
}

pub(super) fn plan(context: &Context, kind: Kind) -> Result<Plan, String> {
    Ok(match kind {
        Kind::ReactComponent => react_component(context),
        Kind::ReactHook => hook(context, false),
        Kind::VueComposable => hook(context, true),
        Kind::VueComponent => vue_component(context),
        Kind::SvelteComponent => svelte_component(context),
        Kind::NestModule | Kind::NestController | Kind::NestService => nest(context, kind),
        Kind::TypeScriptClass => typescript(context, false),
        Kind::TypeScriptInterface => typescript(context, true),
        _ => return Err("Modèle inconnu".to_owned()),
    })
}

//! L'audit en ligne de commande (`kiln-audit`), pour la CI : mêmes règles que le panneau Sécurité, sortie en texte, en
//! Markdown ou en SARIF, et un code de sortie qui fait échouer le build au-delà d'une gravité.

use std::path::PathBuf;

use super::{
    Finding, Severity, audit, deps, history, ignore::Ignored, licenses, osv, report, sarif,
};

/// Le format de la sortie.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Text,
    Markdown,
    Sarif,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Options {
    pub root: PathBuf,
    pub format: Format,
    /// Écrire dans ce fichier plutôt que sur la sortie standard.
    pub output: Option<PathBuf>,
    /// Échouer à partir de cette gravité ; `None` n'échoue jamais.
    pub fail_on: Option<Severity>,
    /// Chercher les failles des dépendances sur api.osv.dev (réseau).
    pub online: bool,
    /// Chercher des secrets dans l'historique Git.
    pub history: bool,
    /// Écarter tout ce qui est trouvé maintenant (dans `.kiln/security-ignore.json`) : seul le nouveau comptera.
    pub baseline: bool,
    pub help: bool,
}

impl Options {
    #[cfg(test)]
    fn from_root(root: &std::path::Path) -> Self {
        Self {
            root: root.to_path_buf(),
            ..Self::default()
        }
    }
}

impl Default for Options {
    fn default() -> Self {
        Self {
            root: PathBuf::from("."),
            format: Format::Text,
            output: None,
            fail_on: Some(Severity::High),
            online: false,
            history: false,
            baseline: false,
            help: false,
        }
    }
}

pub const USAGE: &str = "\
kiln-audit — audit de sécurité d'un projet (dépendances, code, secrets, Dockerfile, compose, workflows)

Usage : kiln-audit [dossier] [options]

Options :
  --format <texte|markdown|sarif>  Format de la sortie (défaut : texte)
  --output <fichier>               Écrire le rapport dans un fichier
  --fail-on <gravité>              Échouer à partir de critical, high (défaut), medium, low ou none
  --online                         Chercher les failles connues des dépendances sur api.osv.dev
                                   (envoie le nom, l'écosystème et la version, rien d'autre)
  --history                        Chercher des secrets dans l'historique Git
  --baseline                       Écarter ce qui échouerait maintenant au seuil de --fail-on (tout, avec none) en
                                   l'écrivant dans .kiln/security-ignore.json : à relire et à versionner, puis
                                   seul le nouveau fera échouer la CI
  -h, --help                       Cette aide

Les constats écartés dans .kiln/security-ignore.json ne comptent pas.
Code de sortie : 0 rien à signaler au-delà du seuil, 1 constats au-delà du seuil, 2 erreur d'usage ou d'analyse.
";

fn severity(text: &str) -> Result<Option<Severity>, String> {
    Ok(match text.to_lowercase().as_str() {
        "critical" | "critique" => Some(Severity::Critical),
        "high" | "elevee" | "élevée" => Some(Severity::High),
        "medium" | "moyenne" => Some(Severity::Medium),
        "low" | "faible" => Some(Severity::Low),
        "none" | "aucune" => None,
        other => {
            return Err(format!(
                "Gravité inconnue « {other} » (critical, high, medium, low ou none)"
            ));
        }
    })
}

/// Lit les arguments (sans le nom du programme).
pub fn parse<I: IntoIterator<Item = String>>(args: I) -> Result<Options, String> {
    let mut options = Options::default();
    let mut args = args.into_iter();
    let mut root = None;
    while let Some(arg) = args.next() {
        let mut value = |name: &str| {
            args.next()
                .ok_or_else(|| format!("{name} attend une valeur"))
        };
        match arg.as_str() {
            "-h" | "--help" => options.help = true,
            "--online" => options.online = true,
            "--history" => options.history = true,
            "--baseline" => options.baseline = true,
            "--format" => {
                options.format = match value("--format")?.as_str() {
                    "texte" | "text" => Format::Text,
                    "markdown" | "md" => Format::Markdown,
                    "sarif" => Format::Sarif,
                    other => {
                        return Err(format!(
                            "Format inconnu « {other} » (texte, markdown ou sarif)"
                        ));
                    }
                }
            }
            "--output" => options.output = Some(PathBuf::from(value("--output")?)),
            "--fail-on" => options.fail_on = severity(&value("--fail-on")?)?,
            flag if flag.starts_with('-') => return Err(format!("Option inconnue : {flag}")),
            path => {
                if root.replace(PathBuf::from(path)).is_some() {
                    return Err("Un seul dossier à la fois".to_owned());
                }
            }
        }
    }
    if let Some(root) = root {
        options.root = root;
    }
    Ok(options)
}

/// Le résultat d'une analyse : ce qu'on écrit, et le code de sortie.
#[derive(Debug)]
pub struct Outcome {
    pub text: String,
    pub code: i32,
    /// Une ligne de bilan pour la sortie d'erreur (quand le rapport va dans un fichier ou en SARIF).
    pub summary: String,
}

fn text_report(findings: &[Finding], vulnerabilities: &[osv::Vulnerability]) -> String {
    use std::fmt::Write;
    let mut out = String::new();
    for v in vulnerabilities {
        let _ = writeln!(
            out,
            "{:<8} {} {} {} — {}",
            v.severity.label(),
            v.dependency.name,
            v.dependency.version,
            v.name(),
            v.summary
        );
    }
    for f in findings {
        let place = if f.line == 0 {
            f.path.display().to_string()
        } else {
            format!("{}:{}", f.path.display(), f.line)
        };
        let _ = writeln!(
            out,
            "{:<8} {place}  [{}] {}",
            f.severity.label(),
            f.rule,
            f.title
        );
    }
    out
}

/// Analyse le projet et prépare la sortie.
pub fn run(options: &Options) -> Result<Outcome, String> {
    if !options.root.is_dir() {
        return Err(format!("{} n'est pas un dossier", options.root.display()));
    }
    let root = options.root.as_path();
    let ignored = Ignored::load(root);
    let dependencies = deps::scan(root);
    let mut findings = audit(root);
    if options.history {
        findings.extend(history::scan(root, 1_000)?.into_iter().map(|leak| {
            let mut finding = leak.finding;
            finding.title = format!("{} (historique, commit {})", finding.title, leak.commit);
            finding
        }));
        super::sort(&mut findings);
    }
    findings.retain(|f| !ignored.contains(&super::ignore::finding_key(f)));
    let mut vulnerabilities = Vec::new();
    if options.online {
        vulnerabilities = osv::scan(&dependencies)?;
        vulnerabilities.retain(|v| !ignored.contains(&super::ignore::vulnerability_key(v)));
    }
    // Sans seuil (`none`), tout compte ; sinon, ce qui est au moins aussi grave que lui.
    let blocking = |s: Severity| options.fail_on.is_none_or(|limit| s <= limit);
    if options.baseline {
        let mut ignored = ignored;
        let before = ignored.len();
        for finding in findings.iter().filter(|f| blocking(f.severity)) {
            ignored.add(super::ignore::finding_key(finding));
        }
        for vulnerability in vulnerabilities.iter().filter(|v| blocking(v.severity)) {
            ignored.add(super::ignore::vulnerability_key(vulnerability));
        }
        ignored.save(root)?;
        return Ok(Outcome {
            text: String::new(),
            code: 0,
            summary: format!(
                "ligne de base : {} entrée(s) ajoutée(s) à {} ({} au total) — à relire puis à versionner",
                ignored.len() - before,
                super::ignore::path(root).display(),
                ignored.len()
            ),
        });
    }
    let name = root
        .canonicalize()
        .ok()
        .and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
        .unwrap_or_else(|| "projet".to_owned());
    let text = match options.format {
        Format::Text => text_report(&findings, &vulnerabilities),
        Format::Markdown => report(&name, &dependencies, &vulnerabilities, &[], &findings),
        Format::Sarif => sarif::sarif(&findings, &vulnerabilities),
    };
    let failing = if options.fail_on.is_none() {
        0
    } else {
        findings.iter().filter(|f| blocking(f.severity)).count()
            + vulnerabilities
                .iter()
                .filter(|v| blocking(v.severity))
                .count()
    };
    let read = licenses::scan(root, &dependencies).len();
    let summary = format!(
        "{} dépendance(s) dont {read} licence(s) lue(s), {} constat(s), {} faille(s){} · {failing} au-delà du seuil",
        dependencies.len(),
        findings.len(),
        vulnerabilities.len(),
        if options.online {
            ""
        } else {
            " (non cherchées : --online)"
        },
    );
    Ok(Outcome {
        text,
        code: i32::from(failing > 0),
        summary,
    })
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    fn args(list: &[&str]) -> Result<Options, String> {
        parse(list.iter().map(|s| (*s).to_owned()))
    }

    #[test]
    fn arguments_are_read_with_their_defaults_and_bad_ones_are_explained() {
        let defaults = args(&[]).unwrap();
        assert_eq!(defaults.fail_on, Some(Severity::High));
        assert_eq!(defaults.format, Format::Text);
        let full = args(&[
            "projet",
            "--format",
            "sarif",
            "--fail-on",
            "none",
            "--online",
            "--output",
            "r.sarif",
        ])
        .unwrap();
        assert_eq!(full.root, PathBuf::from("projet"));
        assert_eq!(full.format, Format::Sarif);
        assert_eq!(full.fail_on, None);
        assert!(full.online);
        assert_eq!(full.output, Some(PathBuf::from("r.sarif")));
        assert!(
            args(&["--format"])
                .unwrap_err()
                .contains("attend une valeur")
        );
        assert!(
            args(&["--format", "xml"])
                .unwrap_err()
                .contains("Format inconnu")
        );
        assert!(
            args(&["--fail-on", "énorme"])
                .unwrap_err()
                .contains("Gravité inconnue")
        );
        assert!(args(&["--zzz"]).unwrap_err().contains("Option inconnue"));
        assert!(args(&["a", "b"]).unwrap_err().contains("Un seul dossier"));
        assert!(args(&["-h"]).unwrap().help);
    }

    #[test]
    fn the_exit_code_follows_the_threshold_and_ignored_findings_do_not_count() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::write(root.join("Dockerfile"), "FROM node:latest\nUSER root\n").unwrap();
        let strict = Options {
            root: root.to_path_buf(),
            ..Options::default()
        };
        let outcome = run(&strict).unwrap();
        assert_eq!(outcome.code, 1, "{}", outcome.text);
        assert!(outcome.text.contains("DOCKER-ROOT"), "{}", outcome.text);
        // Au seuil « critical », un Dockerfile en root n'échoue pas ; avec « none », jamais.
        let lenient = Options {
            fail_on: Some(Severity::Critical),
            ..strict.clone()
        };
        assert_eq!(run(&lenient).unwrap().code, 0);
        let never = Options {
            fail_on: None,
            ..strict.clone()
        };
        assert_eq!(run(&never).unwrap().code, 0);
        // En écartant chaque constat, le seuil « low » ne trouve plus rien.
        let mut ignored = Ignored::default();
        for finding in audit(root) {
            ignored.add(super::super::ignore::finding_key(&finding));
        }
        ignored.save(root).unwrap();
        let all = Options {
            fail_on: Some(Severity::Low),
            ..strict
        };
        let outcome = run(&all).unwrap();
        assert_eq!(outcome.code, 0, "{}", outcome.text);
        assert!(outcome.text.is_empty());
    }

    #[test]
    fn a_baseline_sets_aside_what_exists_and_only_new_findings_fail_afterwards() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::write(root.join("Dockerfile"), "FROM node:latest\nUSER root\n").unwrap();
        assert_eq!(run(&Options::from_root(root)).unwrap().code, 1);
        let baseline = run(&Options {
            baseline: true,
            ..Options::from_root(root)
        })
        .unwrap();
        assert_eq!(baseline.code, 0);
        assert!(
            baseline.summary.contains("ligne de base"),
            "{}",
            baseline.summary
        );
        assert!(super::super::ignore::path(root).is_file());
        assert_eq!(
            run(&Options::from_root(root)).unwrap().code,
            0,
            "l'existant ne compte plus"
        );
        // Un nouveau défaut, ailleurs : lui fait échouer.
        fs::create_dir(root.join("api")).unwrap();
        fs::write(
            root.join("api/Dockerfile"),
            "FROM python:latest\nUSER root\n",
        )
        .unwrap();
        let after = run(&Options::from_root(root)).unwrap();
        assert_eq!(after.code, 1, "{}", after.text);
        assert!(after.text.contains("api/Dockerfile"), "{}", after.text);
        // Refaire la ligne de base n'ajoute que le nouveau.
        let again = run(&Options {
            baseline: true,
            ..Options::from_root(root)
        })
        .unwrap();
        assert_eq!(again.code, 0);
        assert_eq!(run(&Options::from_root(root)).unwrap().code, 0);
    }

    #[test]
    fn sarif_and_markdown_come_out_and_a_missing_folder_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("Dockerfile"), "FROM x:latest\n").unwrap();
        let sarif = run(&Options {
            root: dir.path().to_path_buf(),
            format: Format::Sarif,
            ..Options::default()
        })
        .unwrap();
        let doc: serde_json::Value = serde_json::from_str(&sarif.text).unwrap();
        assert_eq!(doc["version"], "2.1.0");
        let markdown = run(&Options {
            root: dir.path().to_path_buf(),
            format: Format::Markdown,
            ..Options::default()
        })
        .unwrap();
        assert!(markdown.text.starts_with("# Rapport de sécurité"));
        let error = run(&Options {
            root: dir.path().join("absent"),
            ..Options::default()
        })
        .unwrap_err();
        assert!(error.contains("n'est pas un dossier"), "{error}");
    }
}

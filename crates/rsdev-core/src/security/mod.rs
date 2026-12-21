//! La sécurité d'un projet : ses dépendances, leurs failles connues, leurs mises à jour, puis l'audit du code, des
//! secrets, des Dockerfile, des fichiers compose et des workflows d'intégration continue.
//!
//! Tout se lit sans rien modifier. Seules les failles et les mises à jour interrogent le réseau (voir [`osv`] et
//! [`updates`]), et seulement quand on le demande : elles envoient les noms et les versions des dépendances.

pub mod cli;
pub mod code;
pub mod deps;
pub mod docker;
pub mod history;
pub mod ignore;
pub mod licenses;
pub mod osv;
pub mod sarif;
pub mod sbom;
pub mod updates;

use std::path::{Path, PathBuf};

/// La gravité d'un problème, de la plus forte à la plus faible.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Severity {
    Critical,
    High,
    Medium,
    Low,
    Info,
}

impl Severity {
    pub fn label(self) -> &'static str {
        match self {
            Severity::Critical => "Critique",
            Severity::High => "Élevée",
            Severity::Medium => "Moyenne",
            Severity::Low => "Faible",
            Severity::Info => "Info",
        }
    }
}

/// D'où vient un constat.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Category {
    Code,
    Secret,
    Docker,
    Compose,
    Workflow,
    License,
}

impl Category {
    pub fn label(self) -> &'static str {
        match self {
            Category::Code => "Code",
            Category::Secret => "Secret",
            Category::Docker => "Dockerfile",
            Category::Compose => "Compose",
            Category::Workflow => "Workflow",
            Category::License => "Licence",
        }
    }
}

/// Un problème trouvé à un endroit d'un fichier.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finding {
    /// L'identifiant stable de la règle (`DOCKER-ROOT`, `JS-EVAL`…).
    pub rule: &'static str,
    pub severity: Severity,
    pub category: Category,
    pub title: String,
    /// Pourquoi c'est un problème, et comment le corriger.
    pub advice: String,
    /// Relatif à la racine du projet.
    pub path: PathBuf,
    /// À partir de 1 ; 0 quand le constat vise le fichier entier.
    pub line: usize,
    pub snippet: String,
}

/// Tri d'un rapport : le plus grave d'abord, puis par fichier et par ligne.
pub fn sort(findings: &mut [Finding]) {
    findings.sort_by(|a, b| {
        (a.severity, &a.path, a.line, a.rule).cmp(&(b.severity, &b.path, b.line, b.rule))
    });
}

/// Les dossiers qu'on ne parcourt jamais : dépendances installées, sorties de compilation, historique.
pub(crate) const SKIPPED: [&str; 14] = [
    "node_modules",
    "target",
    ".git",
    "vendor",
    "dist",
    "build",
    ".venv",
    "venv",
    "__pycache__",
    ".next",
    ".gradle",
    ".idea",
    "coverage",
    ".terraform",
];

/// Parcourt les fichiers du projet (hors dossiers ignorés et fichiers que `.gitignore` exclut), sur 8 niveaux.
pub(crate) fn walk(root: &std::path::Path) -> impl Iterator<Item = PathBuf> {
    ::ignore::WalkBuilder::new(root)
        .hidden(false)
        .max_depth(Some(8))
        .filter_entry(|entry| {
            !entry
                .file_name()
                .to_str()
                .is_some_and(|name| SKIPPED.contains(&name))
        })
        .build()
        .filter_map(Result::ok)
        .filter(|entry| entry.file_type().is_some_and(|t| t.is_file()))
        .map(::ignore::DirEntry::into_path)
}

/// L'audit statique du projet : code, secrets, Dockerfile, compose et workflows, la gravité la plus haute d'abord.
pub fn audit(root: &Path) -> Vec<Finding> {
    let mut findings = code::scan(root);
    findings.extend(docker::scan(root));
    let dependencies = deps::scan(root);
    findings.extend(licenses::findings(
        &dependencies,
        &licenses::scan(root, &dependencies),
    ));
    sort(&mut findings);
    findings
}

/// Le rapport complet en Markdown, à enregistrer ou à joindre à une revue.
pub fn report(
    project: &str,
    dependencies: &[deps::Dependency],
    vulnerabilities: &[osv::Vulnerability],
    updates: &[updates::Update],
    findings: &[Finding],
) -> String {
    use std::fmt::Write;
    let mut out = format!("# Rapport de sécurité — {project}\n\n");
    let _ = writeln!(
        out,
        "- {} dépendances ({} directes)\n- {} failles connues\n- {} mises à jour disponibles\n- {} constats dans le code et l'infrastructure\n",
        dependencies.len(),
        dependencies.iter().filter(|d| d.direct).count(),
        vulnerabilities.len(),
        updates.len(),
        findings.len()
    );
    if !vulnerabilities.is_empty() {
        out.push_str("## Failles des dépendances\n\n");
        for v in vulnerabilities {
            let _ = write!(
                out,
                "- **{}** `{}` {} `{}` — {} ({})",
                v.severity.label(),
                v.dependency.name,
                v.dependency.version,
                v.name(),
                v.summary,
                v.url
            );
            match &v.fixed {
                Some(fixed) => {
                    let _ = writeln!(out, " → corrigée en **{fixed}**");
                }
                None => out.push_str(" → pas de correctif publié\n"),
            }
        }
        out.push('\n');
    }
    if !updates.is_empty() {
        out.push_str("## Mises à jour\n\n");
        for u in updates {
            let _ = writeln!(
                out,
                "- `{}` {} → {} ({})",
                u.dependency.name,
                u.dependency.version,
                u.latest,
                u.bump.label()
            );
        }
        out.push('\n');
    }
    if !findings.is_empty() {
        out.push_str("## Code et infrastructure\n\n");
        for f in findings {
            let place = if f.line == 0 {
                f.path.display().to_string()
            } else {
                format!("{}:{}", f.path.display(), f.line)
            };
            let _ = writeln!(
                out,
                "- **{}** {} — `{place}`\n  {}",
                f.severity.label(),
                f.title,
                f.advice
            );
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_audit_merges_code_and_infrastructure_by_severity_and_the_report_names_each_part() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("a.py"),
            "import hashlib\nh = hashlib.md5(x)\nk = 'AKIAIOSFODNN7EXAMPLE'\n",
        )
        .unwrap();
        std::fs::write(dir.path().join("Dockerfile"), "FROM node\n").unwrap();
        let found = audit(dir.path());
        assert_eq!(found[0].rule, "SECRET-AWS-KEY");
        assert!(found.windows(2).all(|w| w[0].severity <= w[1].severity));
        assert!(found.iter().any(|f| f.category == Category::Docker));
        let text = report("demo", &[], &[], &[], &found);
        assert!(text.starts_with("# Rapport de sécurité — demo"));
        assert!(text.contains("## Code et infrastructure"));
        assert!(text.contains("a.py:3"));
        assert!(!text.contains("## Failles"));
    }
}

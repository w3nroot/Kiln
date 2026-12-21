//! L'export SARIF 2.1.0 : le format que GitHub Code Scanning, GitLab, Azure DevOps et VS Code savent lire.
//! Les constats du code, des Dockerfile, des fichiers compose et des workflows deviennent des résultats localisés ;
//! les failles de dépendances pointent vers le fichier qui déclare le paquet.

use std::{collections::BTreeMap, path::Path};

use serde_json::{Value, json};

use super::{Finding, Severity, ignore, osv::Vulnerability};

/// Le niveau SARIF d'une gravité.
fn level(severity: Severity) -> &'static str {
    match severity {
        Severity::Critical | Severity::High => "error",
        Severity::Medium => "warning",
        Severity::Low | Severity::Info => "note",
    }
}

/// La note de 0 à 10 que GitHub utilise pour classer les alertes (`security-severity`).
fn score(severity: Severity) -> &'static str {
    match severity {
        Severity::Critical => "9.5",
        Severity::High => "8.0",
        Severity::Medium => "5.5",
        Severity::Low => "3.0",
        Severity::Info => "0.0",
    }
}

/// Un chemin relatif en URI : barres obliques et espaces échappés.
fn uri(path: &Path) -> String {
    path.to_string_lossy()
        .replace('\\', "/")
        .replace(' ', "%20")
}

fn location(path: &Path, line: usize) -> Value {
    json!({
        "physicalLocation": {
            "artifactLocation": { "uri": uri(path), "uriBaseId": "%SRCROOT%" },
            "region": { "startLine": line.max(1) }
        }
    })
}

/// Le rapport SARIF d'une analyse. Les constats déjà écartés par l'équipe ne doivent pas être passés ici.
pub fn sarif(findings: &[Finding], vulnerabilities: &[Vulnerability]) -> String {
    let mut rules: BTreeMap<String, Value> = BTreeMap::new();
    let mut results = Vec::new();
    for f in findings {
        rules.entry(f.rule.to_string()).or_insert_with(|| {
            json!({
                "id": f.rule,
                "name": f.rule,
                "shortDescription": { "text": f.title },
                "help": { "text": f.advice },
                "defaultConfiguration": { "level": level(f.severity) },
                "properties": {
                    "security-severity": score(f.severity),
                    "tags": ["security", f.category.label()]
                }
            })
        });
        results.push(json!({
            "ruleId": f.rule,
            "level": level(f.severity),
            "message": { "text": format!("{} — {}", f.title, f.advice) },
            "locations": [location(&f.path, f.line)],
            "partialFingerprints": { "kilnKey/v1": ignore::finding_key(f) }
        }));
    }
    for v in vulnerabilities {
        let id = v.name();
        rules.entry(id.to_owned()).or_insert_with(|| {
            json!({
                "id": id,
                "name": id,
                "shortDescription": { "text": v.summary },
                "helpUri": v.url,
                "defaultConfiguration": { "level": level(v.severity) },
                "properties": {
                    "security-severity": v.score.map_or_else(|| score(v.severity).to_owned(), |s| format!("{s:.1}")),
                    "tags": ["security", "dependance"]
                }
            })
        });
        let fix = match &v.fixed {
            Some(fixed) => format!("corrigée à partir de la version {fixed}"),
            None => "aucun correctif publié".to_owned(),
        };
        results.push(json!({
            "ruleId": id,
            "level": level(v.severity),
            "message": { "text": format!(
                "{} {} — {} ({fix})", v.dependency.name, v.dependency.version, v.summary
            ) },
            "locations": [location(&v.dependency.source, 1)],
            "partialFingerprints": { "kilnKey/v1": ignore::vulnerability_key(v) }
        }));
    }
    let document = json!({
        "$schema": "https://json.schemastore.org/sarif-2.1.0.json",
        "version": "2.1.0",
        "runs": [{
            "tool": { "driver": {
                "name": "Kiln",
                "informationUri": "https://github.com/skolln",
                "rules": rules.into_values().collect::<Vec<_>>()
            } },
            "results": results
        }]
    });
    let mut text = serde_json::to_string_pretty(&document).unwrap_or_default();
    text.push('\n');
    text
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;
    use crate::security::{
        Category,
        deps::{Dependency, Ecosystem},
    };

    fn finding(rule: &'static str, severity: Severity, path: &str, line: usize) -> Finding {
        Finding {
            rule,
            severity,
            category: Category::Docker,
            title: "Titre".into(),
            advice: "Conseil".into(),
            path: PathBuf::from(path),
            line,
            snippet: "FROM x".into(),
        }
    }

    #[test]
    fn findings_become_located_results_with_one_rule_each() {
        let findings = vec![
            finding("DOCKER-ROOT", Severity::High, "docker/Dockerfile", 3),
            finding("DOCKER-ROOT", Severity::High, "Dockerfile", 0),
            finding("DOCKER-LATEST", Severity::Low, "mon dossier\\Dockerfile", 1),
        ];
        let text = sarif(&findings, &[]);
        let doc: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(doc["version"], "2.1.0");
        let run = &doc["runs"][0];
        assert_eq!(run["tool"]["driver"]["rules"].as_array().unwrap().len(), 2);
        let results = run["results"].as_array().unwrap();
        assert_eq!(results.len(), 3);
        assert_eq!(results[0]["level"], "error");
        assert_eq!(
            results[0]["locations"][0]["physicalLocation"]["region"]["startLine"],
            3
        );
        // Une ligne 0 (fichier entier) devient la ligne 1, que SARIF exige strictement positive.
        assert_eq!(
            results[1]["locations"][0]["physicalLocation"]["region"]["startLine"],
            1
        );
        assert_eq!(results[2]["level"], "note");
        assert_eq!(
            results[2]["locations"][0]["physicalLocation"]["artifactLocation"]["uri"],
            "mon%20dossier/Dockerfile"
        );
        let rule = run["tool"]["driver"]["rules"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["id"] == "DOCKER-ROOT")
            .unwrap();
        assert_eq!(rule["properties"]["security-severity"], "8.0");
    }

    #[test]
    fn a_vulnerability_points_to_the_file_that_declares_the_package() {
        let vulnerability = Vulnerability {
            id: "GHSA-xxxx".into(),
            aliases: vec!["CVE-2021-23337".into()],
            summary: "Injection de commande".into(),
            severity: Severity::High,
            score: Some(7.2),
            dependency: Dependency {
                ecosystem: Ecosystem::Npm,
                name: "lodash".into(),
                version: "4.17.15".into(),
                direct: true,
                dev: false,
                source: PathBuf::from("package-lock.json"),
            },
            fixed: Some("4.17.21".into()),
            url: "https://osv.dev/vulnerability/GHSA-xxxx".into(),
        };
        let text = sarif(&[], &[vulnerability]);
        let doc: Value = serde_json::from_str(&text).unwrap();
        let result = &doc["runs"][0]["results"][0];
        let message = result["message"]["text"].as_str().unwrap();
        assert!(
            message.contains("lodash 4.17.15") && message.contains("4.17.21"),
            "{message}"
        );
        assert_eq!(
            result["locations"][0]["physicalLocation"]["artifactLocation"]["uri"],
            "package-lock.json"
        );
        assert_eq!(
            doc["runs"][0]["tool"]["driver"]["rules"][0]["properties"]["security-severity"],
            "7.2"
        );
        assert!(text.ends_with("}\n"));
    }
}

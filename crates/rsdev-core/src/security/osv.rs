//! Les failles connues des dépendances, d'après OSV.dev (la base ouverte de Google, qui réunit GitHub Advisory, RustSec,
//! PyPA, Go, etc.). Une requête envoie le nom, l'écosystème et la version de chaque dépendance, rien d'autre.

use std::{collections::BTreeMap, thread, time::Duration};

use serde_json::{Value, json};

use super::{Severity, deps::Dependency, updates::compare};

const API: &str = "https://api.osv.dev/v1";
const BATCH: usize = 500;

#[derive(Debug, Clone, PartialEq)]
pub struct Vulnerability {
    pub id: String,
    /// Les autres noms de la faille (`CVE-…`, `GHSA-…`).
    pub aliases: Vec<String>,
    pub summary: String,
    pub severity: Severity,
    /// La note CVSS v3 quand elle est connue.
    pub score: Option<f32>,
    pub dependency: Dependency,
    /// La plus petite version qui corrige la faille et dépasse celle du projet.
    pub fixed: Option<String>,
    pub url: String,
}

impl Vulnerability {
    /// Le nom le plus connu : le CVE s'il existe.
    pub fn name(&self) -> &str {
        self.aliases
            .iter()
            .find(|a| a.starts_with("CVE-"))
            .unwrap_or(&self.id)
    }
}

fn agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(30)))
        .user_agent("Kiln-security-panel")
        .build()
        .into()
}

/// Les failles de toutes les dépendances données, la plus grave d'abord.
pub fn scan(dependencies: &[Dependency]) -> Result<Vec<Vulnerability>, String> {
    let agent = agent();
    // Une même version n'est demandée qu'une fois.
    let mut unique: Vec<&Dependency> = Vec::new();
    for dep in dependencies {
        if !unique
            .iter()
            .any(|u| (u.ecosystem, &u.name, &u.version) == (dep.ecosystem, &dep.name, &dep.version))
        {
            unique.push(dep);
        }
    }
    let mut hits: Vec<(&Dependency, Vec<String>)> = Vec::new();
    for chunk in unique.chunks(BATCH) {
        let queries: Vec<Value> = chunk
            .iter()
            .map(|d| {
                json!({"package": {"name": d.name, "ecosystem": d.ecosystem.osv()}, "version": d.version})
            })
            .collect();
        let body = json!({ "queries": queries }).to_string();
        let response: Value = agent
            .post(&format!("{API}/querybatch"))
            .header("Content-Type", "application/json")
            .send(body)
            .map_err(|e| format!("OSV.dev : {e}"))?
            .body_mut()
            .read_to_string()
            .map_err(|e| format!("OSV.dev : {e}"))
            .and_then(|text| serde_json::from_str(&text).map_err(|e| format!("OSV.dev : {e}")))?;
        for (dep, ids) in chunk.iter().zip(batch_ids(&response)) {
            if !ids.is_empty() {
                hits.push((dep, ids));
            }
        }
    }
    // Le détail de chaque faille, huit à la fois.
    let mut ids: Vec<String> = hits.iter().flat_map(|(_, ids)| ids.clone()).collect();
    ids.sort();
    ids.dedup();
    let details = fetch_details(&agent, &ids)?;
    let mut out = Vec::new();
    for (dep, ids) in hits {
        for id in ids {
            if let Some(detail) = details.get(&id) {
                // Pour chaque dépendance du projet qui porte ce paquet et cette version.
                for affected in dependencies.iter().filter(|d| {
                    (d.ecosystem, &d.name, &d.version) == (dep.ecosystem, &dep.name, &dep.version)
                }) {
                    out.push(vulnerability(detail, affected));
                }
            }
        }
    }
    out.sort_by(|a, b| {
        (
            a.severity,
            std::cmp::Reverse(a.score.map(|s| (s * 10.0) as i32)),
            &a.dependency.name,
        )
            .cmp(&(
                b.severity,
                std::cmp::Reverse(b.score.map(|s| (s * 10.0) as i32)),
                &b.dependency.name,
            ))
    });
    out.dedup_by(|a, b| a.id == b.id && a.dependency == b.dependency);
    Ok(out)
}

fn fetch_details(agent: &ureq::Agent, ids: &[String]) -> Result<BTreeMap<String, Value>, String> {
    let details = std::sync::Mutex::new(BTreeMap::new());
    let next = std::sync::atomic::AtomicUsize::new(0);
    let failed = std::sync::Mutex::new(None);
    thread::scope(|scope| {
        for _ in 0..8.min(ids.len()) {
            scope.spawn(|| {
                loop {
                    let ix = next.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    let Some(id) = ids.get(ix) else { break };
                    match agent
                        .get(&format!("{API}/vulns/{id}"))
                        .call()
                        .map_err(|e| e.to_string())
                        .and_then(|mut r| r.body_mut().read_to_string().map_err(|e| e.to_string()))
                        .and_then(|text| {
                            serde_json::from_str::<Value>(&text).map_err(|e| e.to_string())
                        }) {
                        Ok(json) => {
                            details.lock().expect("verrou").insert(id.clone(), json);
                        }
                        Err(error) => {
                            *failed.lock().expect("verrou") =
                                Some(format!("OSV.dev ({id}) : {error}"))
                        }
                    }
                }
            });
        }
    });
    let details = details.into_inner().expect("verrou");
    match failed.into_inner().expect("verrou") {
        Some(error) if details.is_empty() => Err(error),
        _ => Ok(details),
    }
}

/// Les identifiants de failles de chaque requête d'un lot, dans l'ordre des requêtes.
pub fn batch_ids(response: &Value) -> Vec<Vec<String>> {
    response
        .get("results")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .map(|result| {
            result
                .get("vulns")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(|v| v.get("id")?.as_str().map(str::to_owned))
                .collect()
        })
        .collect()
}

/// Une faille décrite par OSV, pour une dépendance du projet.
pub fn vulnerability(detail: &Value, dependency: &Dependency) -> Vulnerability {
    let id = detail
        .get("id")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let aliases = detail
        .get("aliases")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|a| a.as_str().map(str::to_owned))
        .collect();
    let summary = detail
        .get("summary")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .or_else(|| {
            detail
                .get("details")
                .and_then(Value::as_str)
                .and_then(|d| d.lines().next())
        })
        .unwrap_or("Faille sans description")
        .trim()
        .to_owned();
    let score = detail
        .get("severity")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|s| s.get("score")?.as_str())
        .find_map(cvss3_score);
    let from_database = detail
        .pointer("/database_specific/severity")
        .and_then(Value::as_str)
        .and_then(label_severity);
    let severity = score
        .map(severity_of_score)
        .or(from_database)
        .unwrap_or(Severity::Medium);
    Vulnerability {
        url: format!("https://osv.dev/{id}"),
        fixed: fixed_version(detail, dependency),
        id,
        aliases,
        summary,
        severity,
        score,
        dependency: dependency.clone(),
    }
}

fn label_severity(label: &str) -> Option<Severity> {
    match label.to_ascii_uppercase().as_str() {
        "CRITICAL" => Some(Severity::Critical),
        "HIGH" => Some(Severity::High),
        "MODERATE" | "MEDIUM" => Some(Severity::Medium),
        "LOW" => Some(Severity::Low),
        _ => None,
    }
}

pub fn severity_of_score(score: f32) -> Severity {
    match score {
        s if s >= 9.0 => Severity::Critical,
        s if s >= 7.0 => Severity::High,
        s if s >= 4.0 => Severity::Medium,
        s if s > 0.0 => Severity::Low,
        _ => Severity::Info,
    }
}

/// La plus petite version corrigée qui dépasse celle du projet, pour le paquet concerné.
fn fixed_version(detail: &Value, dependency: &Dependency) -> Option<String> {
    let mut fixed: Vec<String> = detail
        .get("affected")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|a| {
            a.pointer("/package/name").and_then(Value::as_str) == Some(dependency.name.as_str())
        })
        .flat_map(|a| {
            a.get("ranges")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
        })
        .flat_map(|r| {
            r.get("events")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
        })
        .filter_map(|e| e.get("fixed")?.as_str().map(str::to_owned))
        .filter(|v| compare(v, &dependency.version) == std::cmp::Ordering::Greater)
        .collect();
    fixed.sort_by(|a, b| compare(a, b));
    fixed.into_iter().next()
}

/// La note de base d'un vecteur CVSS v3.0 ou v3.1 (`CVSS:3.1/AV:N/AC:L/…`) ; `None` pour une autre version.
pub fn cvss3_score(vector: &str) -> Option<f32> {
    let mut parts = vector.split('/');
    if !parts.next()?.starts_with("CVSS:3") {
        return None;
    }
    let metrics: BTreeMap<&str, &str> = parts.filter_map(|p| p.split_once(':')).collect();
    let changed = *metrics.get("S")? == "C";
    let weight = |key: &str, table: &[(&str, f64)]| -> Option<f64> {
        let value = metrics.get(key)?;
        table.iter().find(|(k, _)| k == value).map(|(_, w)| *w)
    };
    let av = weight("AV", &[("N", 0.85), ("A", 0.62), ("L", 0.55), ("P", 0.2)])?;
    let ac = weight("AC", &[("L", 0.77), ("H", 0.44)])?;
    let pr = if changed {
        weight("PR", &[("N", 0.85), ("L", 0.68), ("H", 0.5)])?
    } else {
        weight("PR", &[("N", 0.85), ("L", 0.62), ("H", 0.27)])?
    };
    let ui = weight("UI", &[("N", 0.85), ("R", 0.62)])?;
    let cia = [("H", 0.56), ("L", 0.22), ("N", 0.0)];
    let (c, i, a) = (weight("C", &cia)?, weight("I", &cia)?, weight("A", &cia)?);
    let iss = 1.0 - (1.0 - c) * (1.0 - i) * (1.0 - a);
    let impact = if changed {
        7.52 * (iss - 0.029) - 3.25 * (iss - 0.02).powi(15)
    } else {
        6.42 * iss
    };
    if impact <= 0.0 {
        return Some(0.0);
    }
    let exploitability = 8.22 * av * ac * pr * ui;
    let raw = if changed {
        (1.08 * (impact + exploitability)).min(10.0)
    } else {
        (impact + exploitability).min(10.0)
    };
    Some(((raw * 10.0).ceil() / 10.0) as f32)
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;
    use crate::security::deps::Ecosystem;

    fn lodash() -> Dependency {
        Dependency {
            ecosystem: Ecosystem::Npm,
            name: "lodash".into(),
            version: "4.17.15".into(),
            direct: true,
            dev: false,
            source: PathBuf::from("package-lock.json"),
        }
    }

    #[test]
    fn cvss_scores_match_the_specification() {
        // Exemples de la spécification FIRST : 9.8 (critique), 7.5, 6.1 (changement de portée), 0.
        assert_eq!(
            cvss3_score("CVSS:3.1/AV:N/AC:L/PR:N/UI:N/S:U/C:H/I:H/A:H"),
            Some(9.8)
        );
        assert_eq!(
            cvss3_score("CVSS:3.1/AV:N/AC:L/PR:N/UI:N/S:U/C:N/I:N/A:H"),
            Some(7.5)
        );
        assert_eq!(
            cvss3_score("CVSS:3.1/AV:N/AC:L/PR:N/UI:R/S:C/C:L/I:L/A:N"),
            Some(6.1)
        );
        assert_eq!(
            cvss3_score("CVSS:3.0/AV:L/AC:H/PR:H/UI:R/S:U/C:N/I:N/A:N"),
            Some(0.0)
        );
        assert_eq!(cvss3_score("CVSS:4.0/AV:N/AC:L"), None);
        assert_eq!(cvss3_score("n'importe quoi"), None);
        assert_eq!(severity_of_score(9.8), Severity::Critical);
        assert_eq!(severity_of_score(7.0), Severity::High);
        assert_eq!(severity_of_score(6.1), Severity::Medium);
        assert_eq!(severity_of_score(2.0), Severity::Low);
    }

    #[test]
    fn a_batch_answer_is_read_in_request_order() {
        let response = json!({"results": [{}, {"vulns": [{"id": "A", "modified": "x"}, {"id": "B"}]}, {"vulns": []}]});
        assert_eq!(
            batch_ids(&response),
            vec![vec![], vec!["A".to_owned(), "B".into()], vec![]]
        );
    }

    #[test]
    fn a_vulnerability_gets_its_score_its_cve_and_the_nearest_fix() {
        let detail = json!({
            "id": "GHSA-35jh-r3h4-6jhm",
            "aliases": ["CVE-2021-23337"],
            "summary": "Command Injection in lodash",
            "severity": [{"type": "CVSS_V3", "score": "CVSS:3.1/AV:N/AC:L/PR:H/UI:N/S:U/C:H/I:H/A:H"}],
            "affected": [
                {"package": {"name": "lodash", "ecosystem": "npm"},
                 "ranges": [{"type": "SEMVER", "events": [{"introduced": "0"}, {"fixed": "4.17.21"}, {"fixed": "4.17.19"}, {"fixed": "3.0.0"}]}]},
                {"package": {"name": "autre", "ecosystem": "npm"},
                 "ranges": [{"events": [{"fixed": "4.17.16"}]}]}
            ]
        });
        let v = vulnerability(&detail, &lodash());
        assert_eq!(v.name(), "CVE-2021-23337");
        assert_eq!(v.score, Some(7.2));
        assert_eq!(v.severity, Severity::High);
        assert_eq!(v.fixed.as_deref(), Some("4.17.19"));
        assert_eq!(v.url, "https://osv.dev/GHSA-35jh-r3h4-6jhm");
    }

    #[test]
    fn without_a_score_the_database_label_decides() {
        let detail = json!({"id": "RUSTSEC-2020-0001", "details": "Première ligne\nsuite",
            "database_specific": {"severity": "CRITICAL"}});
        let v = vulnerability(&detail, &lodash());
        assert_eq!((v.severity, v.score), (Severity::Critical, None));
        assert_eq!(v.summary, "Première ligne");
        let unknown = vulnerability(&json!({"id": "X"}), &lodash());
        assert_eq!(unknown.severity, Severity::Medium);
        assert_eq!(unknown.name(), "X");
    }

    /// Contre le vrai OSV.dev : `RSDEV_TEST_NET=1` (n'envoie que des versions publiques connues pour être vulnérables).
    #[test]
    fn osv_finds_known_vulnerabilities_when_the_network_is_allowed() {
        if std::env::var("RSDEV_TEST_NET").is_err() {
            return;
        }
        let mut sain = lodash();
        sain.version = "99.0.0".into();
        sain.name = "lodash".into();
        let list = scan(&[lodash(), sain]).unwrap();
        assert!(!list.is_empty(), "lodash 4.17.15 a des failles connues");
        assert!(
            list.iter().all(|v| v.dependency.version == "4.17.15"),
            "{list:?}"
        );
        assert!(list.iter().any(|v| v.fixed.is_some()));
        assert!(list.windows(2).all(|w| w[0].severity <= w[1].severity));
    }
}

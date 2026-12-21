//! L'inventaire des composants (SBOM) au format CycloneDX 1.5, en JSON : ce que demandent les audits et les clients
//! qui veulent savoir ce qu'embarque un logiciel. Chaque composant porte son `purl`, l'identifiant universel de paquet.

use serde_json::{Value, json};

use super::{
    deps::{Dependency, Ecosystem},
    licenses::{self, Licenses},
};

/// Les caractères qu'un `purl` garde tels quels dans un nom.
fn encode(segment: &str) -> String {
    segment
        .bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'.' | b'-' | b'_' | b'~' => {
                (b as char).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
}

/// `pkg:type/namespace/nom@version`, d'après la spécification package-url.
pub fn purl(dependency: &Dependency) -> String {
    let version = encode(dependency.version.trim_start_matches('v'));
    let version = if dependency.ecosystem == Ecosystem::Go {
        // Les modules Go gardent leur `v` : `v1.9.0`.
        encode(&dependency.version)
    } else {
        version
    };
    let name = &dependency.name;
    let path = match dependency.ecosystem {
        Ecosystem::Crates => format!("cargo/{}", encode(name)),
        Ecosystem::Npm => match name.strip_prefix('@').and_then(|n| n.split_once('/')) {
            Some((scope, package)) => format!("npm/%40{}/{}", encode(scope), encode(package)),
            None => format!("npm/{}", encode(name)),
        },
        Ecosystem::Go => format!(
            "golang/{}",
            name.split('/').map(encode).collect::<Vec<_>>().join("/")
        ),
        // PyPI ignore la casse et confond `_` et `-`.
        Ecosystem::PyPi => format!(
            "pypi/{}",
            encode(&name.to_ascii_lowercase().replace('_', "-"))
        ),
        Ecosystem::Maven => match name.split_once(':') {
            Some((group, artifact)) => format!("maven/{}/{}", encode(group), encode(artifact)),
            None => format!("maven/{}", encode(name)),
        },
    };
    format!("pkg:{path}@{version}")
}

/// La date `secs` (secondes depuis 1970) en ISO 8601 UTC, sans dépendance de calendrier.
pub fn iso(secs: u64) -> String {
    let days = (secs / 86_400) as i64;
    let rest = secs % 86_400;
    // Conversion jours → date civile (algorithme de Howard Hinnant).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let day_of_era = z.rem_euclid(146_097);
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_index = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_index + 2) / 5 + 1;
    let month = if month_index < 10 {
        month_index + 3
    } else {
        month_index - 9
    };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        rest / 3_600,
        rest % 3_600 / 60,
        rest % 60
    )
}

/// L'instant présent, pour dater un SBOM.
pub fn now() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    iso(secs)
}

/// Le SBOM du projet. `timestamp` est la date d'établissement (ISO 8601), passée par l'appelant pour rester testable.
/// La licence d'un composant : une expression SPDX quand elle en est une, sinon un nom libre (CycloneDX distingue les deux).
fn license_entry(text: &str) -> Value {
    // Une expression SPDX porte des identifiants connus ; « UNLICENSED » ou « SEE LICENSE IN … » sont des noms libres.
    let spdx = licenses::classify(text) != licenses::Kind::Other
        && text.split_whitespace().all(|word| {
            word.chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '+' | '(' | ')'))
        });
    if spdx {
        json!({"expression": text})
    } else {
        json!({"license": {"name": text}})
    }
}

pub fn cyclonedx(
    project: &str,
    dependencies: &[Dependency],
    licenses: &Licenses,
    timestamp: &str,
) -> String {
    let mut seen = std::collections::BTreeSet::new();
    let components: Vec<Value> = dependencies
        .iter()
        .filter_map(|d| {
            let id = purl(d);
            // Une même version listée dans plusieurs fichiers ne compte qu'une fois.
            seen.insert(id.clone()).then(|| {
                let mut component = json!({
                    "type": "library",
                    "bom-ref": id,
                    "name": d.name,
                    "version": d.version,
                    "purl": id,
                    "scope": if d.dev { "optional" } else { "required" },
                    "properties": [
                        {"name": "kiln:direct", "value": d.direct.to_string()},
                        {"name": "kiln:source", "value": d.source.display().to_string()},
                    ],
                });
                if let Some(license) = licenses.get(&licenses::key(d)) {
                    component["licenses"] = json!([license_entry(license)]);
                }
                component
            })
        })
        .collect();
    let bom = json!({
        "bomFormat": "CycloneDX",
        "specVersion": "1.5",
        "version": 1,
        "metadata": {
            "timestamp": timestamp,
            "tools": {"components": [{"type": "application", "name": "Kiln", "author": "SkollN"}]},
            "component": {"type": "application", "name": project, "bom-ref": format!("projet:{project}")},
        },
        "components": components,
    });
    serde_json::to_string_pretty(&bom).expect("un SBOM se sérialise") + "\n"
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    fn dep(ecosystem: Ecosystem, name: &str, version: &str, dev: bool) -> Dependency {
        Dependency {
            ecosystem,
            name: name.into(),
            version: version.into(),
            direct: true,
            dev,
            source: PathBuf::from("lock"),
        }
    }

    #[test]
    fn purls_follow_the_package_url_rules_of_each_ecosystem() {
        assert_eq!(
            purl(&dep(Ecosystem::Crates, "serde", "1.0.1", false)),
            "pkg:cargo/serde@1.0.1"
        );
        assert_eq!(
            purl(&dep(Ecosystem::Npm, "lodash", "4.17.15", false)),
            "pkg:npm/lodash@4.17.15"
        );
        assert_eq!(
            purl(&dep(Ecosystem::Npm, "@babel/core", "7.1.0", false)),
            "pkg:npm/%40babel/core@7.1.0"
        );
        assert_eq!(
            purl(&dep(
                Ecosystem::Go,
                "github.com/gin-gonic/gin",
                "v1.9.0",
                false
            )),
            "pkg:golang/github.com/gin-gonic/gin@v1.9.0"
        );
        assert_eq!(
            purl(&dep(Ecosystem::PyPi, "Django_Rest", "3.0.0", false)),
            "pkg:pypi/django-rest@3.0.0"
        );
        assert_eq!(
            purl(&dep(
                Ecosystem::Maven,
                "org.apache.logging.log4j:log4j-core",
                "2.14.1",
                false
            )),
            "pkg:maven/org.apache.logging.log4j/log4j-core@2.14.1"
        );
        assert_eq!(
            purl(&dep(Ecosystem::Crates, "a b", "1+x", false)),
            "pkg:cargo/a%20b@1%2Bx"
        );
    }

    #[test]
    fn dates_are_written_in_iso_8601_utc_including_leap_days() {
        assert_eq!(iso(0), "1970-01-01T00:00:00Z");
        assert_eq!(iso(951_782_400), "2000-02-29T00:00:00Z");
        assert_eq!(iso(1_700_000_000), "2023-11-14T22:13:20Z");
        assert_eq!(iso(4_102_444_799), "2099-12-31T23:59:59Z");
    }

    #[test]
    fn the_bom_is_valid_cyclonedx_with_one_component_per_package_version() {
        let list = [
            dep(Ecosystem::Npm, "lodash", "4.17.15", false),
            dep(Ecosystem::Npm, "lodash", "4.17.15", false),
            dep(Ecosystem::Crates, "tempfile", "3.2.0", true),
        ];
        let text = cyclonedx("demo", &list, &Licenses::new(), "2026-01-02T03:04:05Z");
        let json: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(json["bomFormat"], "CycloneDX");
        assert_eq!(json["specVersion"], "1.5");
        assert_eq!(json["metadata"]["timestamp"], "2026-01-02T03:04:05Z");
        assert_eq!(json["metadata"]["component"]["name"], "demo");
        let components = json["components"].as_array().unwrap();
        assert_eq!(components.len(), 2);
        assert_eq!(components[0]["purl"], "pkg:npm/lodash@4.17.15");
        assert_eq!(components[0]["scope"], "required");
        assert_eq!(components[1]["scope"], "optional");
        assert!(text.ends_with('\n'));
    }

    #[test]
    fn licenses_are_written_as_an_spdx_expression_or_as_a_free_name() {
        let list = vec![
            dep(Ecosystem::Npm, "a", "1.0.0", false),
            dep(Ecosystem::Npm, "b", "1.0.0", false),
            dep(Ecosystem::Npm, "c", "1.0.0", false),
        ];
        let mut found = Licenses::new();
        found.insert(licenses::key(&list[0]), "MIT OR Apache-2.0".to_owned());
        found.insert(
            licenses::key(&list[1]),
            "SEE LICENSE IN LICENSE.md".to_owned(),
        );
        let doc: Value =
            serde_json::from_str(&cyclonedx("demo", &list, &found, "2026-01-02T03:04:05Z"))
                .unwrap();
        let components = doc["components"].as_array().unwrap();
        assert_eq!(
            components[0]["licenses"][0]["expression"],
            "MIT OR Apache-2.0"
        );
        assert_eq!(
            components[1]["licenses"][0]["license"]["name"],
            "SEE LICENSE IN LICENSE.md"
        );
        assert!(
            components[2].get("licenses").is_none(),
            "sans licence lue, aucun champ inventé"
        );
    }
}

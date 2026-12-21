//! Les pods d'un cluster Kubernetes, lus et pilotés par la ligne de commande `kubectl` et son contexte courant.
//!
//! Rien ne change sans geste : lister ne fait que lire, et la suppression d'un pod demande une confirmation.

use std::process::Stdio;

use serde_json::Value;

use crate::task::Task;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pod {
    pub namespace: String,
    pub name: String,
    /// Conteneurs prêts / conteneurs du pod : « 1/2 ».
    pub ready: String,
    /// Ce que `kubectl get pods` afficherait : `Running`, `CrashLoopBackOff`, `Terminating`…
    pub status: String,
    pub restarts: u64,
    /// L'âge, en abrégé : « 3d », « 5h », « 12m », « 40s ».
    pub age: String,
    pub healthy: bool,
}

/// L'âge d'un instant RFC 3339 par rapport à `now` (secondes Unix), au plus grand des jours, heures, minutes, secondes.
pub fn age(created: &str, now: i64) -> String {
    let Ok(created) = chrono::DateTime::parse_from_rfc3339(created) else {
        return "?".into();
    };
    let seconds = (now - created.timestamp()).max(0);
    match seconds {
        s if s >= 86_400 => format!("{}d", s / 86_400),
        s if s >= 3_600 => format!("{}h", s / 3_600),
        s if s >= 60 => format!("{}m", s / 60),
        s => format!("{s}s"),
    }
}

/// Lit `kubectl get pods -o json`.
pub fn parse_pods(json: &str, now: i64) -> Vec<Pod> {
    let Ok(value) = serde_json::from_str::<Value>(json) else {
        return Vec::new();
    };
    let mut pods: Vec<Pod> = value["items"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|item| {
            let name = item["metadata"]["name"].as_str()?.to_owned();
            let statuses = item["status"]["containerStatuses"].as_array();
            let total = item["spec"]["containers"].as_array().map_or(0, Vec::len);
            let ready = statuses.map_or(0, |s| s.iter().filter(|c| c["ready"] == true).count());
            let restarts = statuses
                .into_iter()
                .flatten()
                .filter_map(|c| c["restartCount"].as_u64())
                .sum();
            // La raison d'un conteneur en attente ou terminé en erreur dit mieux ce qui cloche que la phase.
            let reason = statuses.into_iter().flatten().find_map(|c| {
                c["state"]["waiting"]["reason"].as_str().or_else(|| {
                    let t = &c["state"]["terminated"];
                    (t["exitCode"].as_i64() != Some(0))
                        .then(|| t["reason"].as_str())
                        .flatten()
                })
            });
            let status = if item["metadata"]["deletionTimestamp"].is_string() {
                "Terminating".to_owned()
            } else if let Some(reason) = reason {
                reason.to_owned()
            } else if let Some(reason) = item["status"]["reason"].as_str() {
                reason.to_owned()
            } else {
                item["status"]["phase"]
                    .as_str()
                    .unwrap_or("Unknown")
                    .to_owned()
            };
            let healthy = matches!(status.as_str(), "Running" | "Succeeded" | "Completed")
                && (ready == total || status != "Running");
            Some(Pod {
                namespace: item["metadata"]["namespace"]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned(),
                name,
                ready: format!("{ready}/{total}"),
                status,
                restarts,
                age: age(
                    item["metadata"]["creationTimestamp"]
                        .as_str()
                        .unwrap_or_default(),
                    now,
                ),
                healthy,
            })
        })
        .collect();
    // Les pods en difficulté d'abord : c'est ce qu'on cherche en ouvrant le panneau.
    pods.sort_by(|a, b| {
        (a.healthy, &a.namespace, &a.name).cmp(&(b.healthy, &b.namespace, &b.name))
    });
    pods
}

fn run(args: &[&str]) -> Result<String, String> {
    let output = crate::platform::command("kubectl")
        .args(args)
        .stdin(Stdio::null())
        .output()
        .map_err(|_| {
            "La commande « kubectl » est introuvable : installez-la (brew install kubectl)"
                .to_owned()
        })?;
    if output.status.success() {
        return Ok(String::from_utf8_lossy(&output.stdout).into_owned());
    }
    let error = String::from_utf8_lossy(&output.stderr);
    let first = error
        .lines()
        .find(|l| !l.trim().is_empty())
        .unwrap_or("échec de kubectl");
    Err(first.trim().to_owned())
}

/// Les contextes du fichier de configuration et celui qui est courant.
pub fn contexts() -> Result<(Vec<String>, Option<String>), String> {
    let all: Vec<String> = run(&["config", "get-contexts", "--output", "name"])?
        .lines()
        .map(|l| l.trim().to_owned())
        .filter(|l| !l.is_empty())
        .collect();
    // Sans contexte courant, kubectl échoue : ce n'est pas une erreur pour nous.
    let current = run(&["config", "current-context"])
        .ok()
        .map(|c| c.trim().to_owned())
        .filter(|c| !c.is_empty());
    Ok((all, current))
}

/// Les pods d'un contexte, d'un espace de noms ou de tous (`None`).
pub fn pods(context: &str, namespace: Option<&str>, now: i64) -> Result<Vec<Pod>, String> {
    let mut args = vec!["--context", context, "get", "pods", "--output", "json"];
    match namespace {
        Some(namespace) => args.extend(["--namespace", namespace]),
        None => args.push("--all-namespaces"),
    }
    run(&args).map(|json| parse_pods(&json, now))
}

/// Supprime un pod : son contrôleur en recrée un si le pod en a un.
pub fn delete_pod(context: &str, pod: &Pod) -> Result<(), String> {
    run(&[
        "--context",
        context,
        "--namespace",
        &pod.namespace,
        "delete",
        "pod",
        "--",
        &pod.name,
    ])
    .map(drop)
}

/// Le journal d'un pod, tous conteneurs confondus, suivi en continu.
pub fn logs(context: &str, pod: &Pod) -> Task {
    Task {
        dir: None,
        label: format!("kubectl logs -f {}/{}", pod.namespace, pod.name),
        program: "kubectl".into(),
        args: [
            "--context",
            context,
            "--namespace",
            &pod.namespace,
            "logs",
            "--follow",
            "--tail",
            "200",
            "--all-containers=true",
            "--prefix=true",
            "--",
            &pod.name,
        ]
        .map(str::to_owned)
        .to_vec(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // 2026-12-15T17:00:00Z
    const NOW: i64 = 1_797_354_000;

    const PODS: &str = r#"{"items":[
      {"metadata":{"name":"web-7d9","namespace":"prod","creationTimestamp":"2026-12-12T17:00:00Z"},
       "spec":{"containers":[{"name":"app"},{"name":"proxy"}]},
       "status":{"phase":"Running","containerStatuses":[
         {"ready":true,"restartCount":0,"state":{"running":{}}},
         {"ready":true,"restartCount":2,"state":{"running":{}}}]}},
      {"metadata":{"name":"api-1","namespace":"prod","creationTimestamp":"2026-12-15T16:55:00Z"},
       "spec":{"containers":[{"name":"app"}]},
       "status":{"phase":"Running","containerStatuses":[
         {"ready":false,"restartCount":14,"state":{"waiting":{"reason":"CrashLoopBackOff"}}}]}},
      {"metadata":{"name":"old","namespace":"dev","creationTimestamp":"2026-12-15T10:00:00Z","deletionTimestamp":"2026-12-15T16:59:00Z"},
       "spec":{"containers":[{"name":"app"}]},
       "status":{"phase":"Running","containerStatuses":[{"ready":true,"restartCount":0,"state":{"running":{}}}]}},
      {"metadata":{"name":"job-x","namespace":"dev","creationTimestamp":"2026-12-15T16:59:30Z"},
       "spec":{"containers":[{"name":"job"}]},
       "status":{"phase":"Succeeded","containerStatuses":[
         {"ready":false,"restartCount":0,"state":{"terminated":{"exitCode":0,"reason":"Completed"}}}]}},
      {"metadata":{"name":"pending","namespace":"dev","creationTimestamp":"2026-12-15T16:30:00Z"},
       "spec":{"containers":[{"name":"app"}]},
       "status":{"phase":"Pending"}}
    ]}"#;

    #[test]
    fn ages_are_shortened_to_their_largest_unit() {
        assert_eq!(age("2026-12-12T17:00:00Z", NOW), "3d");
        assert_eq!(age("2026-12-15T12:00:00Z", NOW), "5h");
        assert_eq!(age("2026-12-15T16:48:00Z", NOW), "12m");
        assert_eq!(age("2026-12-15T16:59:20Z", NOW), "40s");
        assert_eq!(age("2027-01-01T00:00:00Z", NOW), "0s");
        assert_eq!(age("n'importe quoi", NOW), "?");
    }

    #[test]
    fn pods_are_read_like_kubectl_would_show_them() {
        let pods = parse_pods(PODS, NOW);
        let by = |name: &str| pods.iter().find(|p| p.name == name).unwrap();
        assert_eq!(by("web-7d9").ready, "2/2");
        assert_eq!(by("web-7d9").restarts, 2);
        assert_eq!(by("web-7d9").age, "3d");
        assert!(by("web-7d9").healthy);
        assert_eq!(by("api-1").status, "CrashLoopBackOff");
        assert_eq!(by("api-1").ready, "0/1");
        assert_eq!(by("api-1").restarts, 14);
        assert!(!by("api-1").healthy);
        assert_eq!(by("old").status, "Terminating");
        assert_eq!(by("job-x").status, "Succeeded");
        assert!(by("job-x").healthy);
        assert_eq!(by("pending").status, "Pending");
        assert_eq!(by("pending").ready, "0/1");
        assert!(!by("pending").healthy);
    }

    #[test]
    fn pods_in_trouble_come_first() {
        let pods = parse_pods(PODS, NOW);
        let names: Vec<_> = pods.iter().map(|p| p.name.as_str()).collect();
        // Les en difficulté (par espace de noms puis nom), puis les sains.
        assert_eq!(names, ["old", "pending", "api-1", "job-x", "web-7d9"]);
        assert!(parse_pods("pas du json", NOW).is_empty());
    }

    #[test]
    fn logs_follow_every_container_of_the_pod() {
        let pod = parse_pods(PODS, NOW)
            .into_iter()
            .find(|p| p.name == "api-1")
            .unwrap();
        let task = logs("prod-cluster", &pod);
        assert_eq!(task.program, "kubectl");
        assert!(
            task.args
                .windows(2)
                .any(|w| w == ["--context", "prod-cluster"])
        );
        assert!(task.args.windows(2).any(|w| w == ["--namespace", "prod"]));
        assert!(task.args.contains(&"--all-containers=true".to_owned()));
        assert_eq!(task.args.last().map(String::as_str), Some("api-1"));
    }
}

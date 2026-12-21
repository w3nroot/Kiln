//! L'effort que les serveurs de langage ont le droit de prendre : leur priorité, leurs cœurs et leur mémoire. Un serveur
//! indexe tout le projet à l'ouverture : sans limite, il prend tous les cœurs et plusieurs gigaoctets de mémoire, et la
//! machine chauffe. Chaque serveur se borne à sa façon : fils et cache de `rust-analyzer`, tas de `jdtls` et de Kotlin,
//! mémoire de `tsserver` et des serveurs Node, `GOMEMLIMIT` et `GOMAXPROCS` de `gopls`, `-j` de `clangd`.

use serde_json::{Value, json};

use crate::platform::Priority;

/// Les serveurs écrits pour Node, qui se bornent par `NODE_OPTIONS`.
const NODE_SERVERS: [&str; 4] = ["angular", "vue", "svelte", "pyright"];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Effort {
    /// Aucune limite : l'indexation la plus rapide.
    Normal,
    /// La moitié des cœurs et une priorité réduite : l'éditeur reste fluide pendant l'indexation.
    #[default]
    Balanced,
    /// Le quart des cœurs, un cache plus petit et la priorité de l'arrière-plan : pour la batterie.
    Eco,
}

/// Les limites que la personne a fixées elle-même pour un serveur ; 0 laisse l'effort décider.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Limits {
    /// Les cœurs du serveur (ses fils, ou ceux de son exécution).
    pub threads: u32,
    /// Sa mémoire, en Mo : le tas d'une machine virtuelle Java, la limite de Node ou de Go.
    pub megabytes: u32,
}

impl Effort {
    pub fn from_id(id: &str) -> Self {
        match id {
            "normal" => Effort::Normal,
            "eco" => Effort::Eco,
            _ => Effort::Balanced,
        }
    }

    pub fn id(self) -> &'static str {
        match self {
            Effort::Normal => "normal",
            Effort::Balanced => "balanced",
            Effort::Eco => "eco",
        }
    }

    /// L'effort réglé, sauf si `RSDEV_EFFORT` en impose un autre (pour mesurer sans changer les réglages).
    pub fn chosen(setting: &str) -> Self {
        match std::env::var("RSDEV_EFFORT") {
            Ok(id) if !id.is_empty() => Self::from_id(&id),
            _ => Self::from_id(setting),
        }
    }

    pub fn priority(self) -> Priority {
        match self {
            Effort::Normal => Priority::Normal,
            Effort::Balanced => Priority::Reduced,
            Effort::Eco => Priority::Background,
        }
    }

    /// La mémoire permise, en Mo : celle que la personne a fixée, sinon celle de l'effort (`balanced` et `eco`), sans
    /// limite à « Plein régime ». Assez large pour un gros projet en « Équilibré » ; « Économe » peut arrêter un
    /// serveur sur un très gros projet.
    fn memory(self, limits: Limits, balanced: u32, eco: u32) -> Option<u32> {
        match (limits.megabytes, self) {
            (0, Effort::Normal) => None,
            (0, Effort::Balanced) => Some(balanced),
            (0, Effort::Eco) => Some(eco),
            (fixed, _) => Some(fixed),
        }
    }

    /// Les cœurs permis : ceux que la personne a fixés, sinon une part de ceux de la machine.
    fn threads(self, limits: Limits, cores: usize, floor_eco: usize) -> Option<usize> {
        match (limits.threads, self) {
            (0, Effort::Normal) => None,
            (0, Effort::Balanced) => Some((cores / 2).max(2)),
            (0, Effort::Eco) => Some((cores / 4).max(floor_eco)),
            (fixed, _) => Some(fixed as usize),
        }
    }

    /// Les arguments que `server` reçoit en plus des siens : le tas et les cœurs de la machine virtuelle de `jdtls`,
    /// les travailleurs de `clangd`.
    pub fn args(self, server: &str, cores: usize, limits: Limits) -> Vec<String> {
        let mut args = Vec::new();
        match server {
            "jdtls" => {
                if let Some(heap) = self.memory(limits, 2048, 1024) {
                    args.push(format!("--jvm-arg=-Xmx{heap}m"));
                }
                if let Some(threads) = self.threads(limits, cores, 2) {
                    args.push(format!("--jvm-arg=-XX:ActiveProcessorCount={threads}"));
                }
            }
            "clangd" => {
                if let Some(threads) = self.threads(limits, cores, 1) {
                    args.push(format!("-j={threads}"));
                }
            }
            _ => {}
        }
        args
    }

    /// Les variables d'environnement que `server` reçoit en plus : la limite de Node, de la machine virtuelle de Kotlin
    /// ou de l'exécution de Go. `existing` donne celles que la personne a déjà, qu'on garde.
    pub fn environment(
        self,
        server: &str,
        cores: usize,
        limits: Limits,
        existing: &dyn Fn(&str) -> Option<String>,
    ) -> Vec<(&'static str, String)> {
        let with_previous = |name: &str, added: String| match existing(name) {
            Some(previous) if !previous.trim().is_empty() => format!("{previous} {added}"),
            _ => added,
        };
        let mut variables = Vec::new();
        if NODE_SERVERS.contains(&server) {
            if let Some(megabytes) = self.memory(limits, 3072, 1536) {
                let added = format!("--max-old-space-size={megabytes}");
                variables.push(("NODE_OPTIONS", with_previous("NODE_OPTIONS", added)));
            }
        } else if server == "kotlin" {
            if let Some(megabytes) = self.memory(limits, 2048, 1024) {
                variables.push((
                    "JAVA_OPTS",
                    with_previous("JAVA_OPTS", format!("-Xmx{megabytes}m")),
                ));
            }
        } else if server == "gopls" {
            // `GOMEMLIMIT` est souple : Go libère plus souvent la mémoire au lieu de s'arrêter.
            if let Some(megabytes) = self.memory(limits, 3072, 1536) {
                variables.push(("GOMEMLIMIT", format!("{megabytes}MiB")));
            }
            if let Some(threads) = self.threads(limits, cores, 2) {
                variables.push(("GOMAXPROCS", threads.to_string()));
            }
        }
        variables
    }

    /// Les options d'initialisation que `server` reçoit en plus des siennes ; `cores` est le nombre de cœurs de la machine.
    pub fn options(self, server: &str, cores: usize, limits: Limits) -> Option<Value> {
        if server == "typescript" {
            return self
                .memory(limits, 3072, 1536)
                .map(|megabytes| json!({"maxTsServerMemory": megabytes}));
        }
        if server != "rust-analyzer" {
            return None;
        }
        let threads = self.threads(limits, cores, 1)?;
        let mut options = json!({"numThreads": threads, "cachePriming": {"numThreads": threads}});
        if self == Effort::Eco {
            options["lru"] = json!({"capacity": 32});
        }
        Some(options)
    }
}

/// Ajoute les `limits` aux `options` propres au serveur : les clés du serveur l'emportent.
pub fn merged(options: Value, limits: Option<Value>) -> Value {
    match (options, limits) {
        (Value::Null, Some(limits)) => limits,
        (Value::Object(mut options), Some(Value::Object(limits))) => {
            for (key, value) in limits {
                options.entry(key).or_insert(value);
            }
            Value::Object(options)
        }
        (options, _) => options,
    }
}

/// Le nombre de cœurs de la machine.
pub fn cores() -> usize {
    std::thread::available_parallelism().map_or(4, std::num::NonZero::get)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn none(_: &str) -> Option<String> {
        None
    }

    #[test]
    fn each_effort_limits_rust_analyzer_more() {
        let auto = Limits::default();
        assert_eq!(Effort::Normal.options("rust-analyzer", 16, auto), None);
        let balanced = Effort::Balanced.options("rust-analyzer", 16, auto).unwrap();
        assert_eq!(balanced["numThreads"], 8);
        assert_eq!(balanced["cachePriming"]["numThreads"], 8);
        assert!(balanced.get("lru").is_none());
        let eco = Effort::Eco.options("rust-analyzer", 16, auto).unwrap();
        assert_eq!(eco["numThreads"], 4);
        assert_eq!(eco["lru"]["capacity"], 32);
    }

    #[test]
    fn a_small_machine_keeps_a_working_server_and_others_are_left_alone() {
        let auto = Limits::default();
        assert_eq!(
            Effort::Balanced.options("rust-analyzer", 2, auto).unwrap()["numThreads"],
            2
        );
        assert_eq!(
            Effort::Eco.options("rust-analyzer", 2, auto).unwrap()["numThreads"],
            1
        );
        for server in ["sourcekit-lsp", "lua", "gopls"] {
            assert_eq!(Effort::Eco.options(server, 16, auto), None, "{server}");
        }
        assert!(Effort::Eco.args("sourcekit-lsp", 16, auto).is_empty());
        assert!(
            Effort::Eco
                .environment("sourcekit-lsp", 16, auto, &none)
                .is_empty()
        );
    }

    #[test]
    fn each_server_is_bounded_in_its_own_way() {
        let auto = Limits::default();
        assert!(Effort::Normal.args("jdtls", 16, auto).is_empty());
        assert_eq!(
            Effort::Balanced.args("jdtls", 16, auto),
            [
                "--jvm-arg=-Xmx2048m",
                "--jvm-arg=-XX:ActiveProcessorCount=8"
            ]
        );
        assert_eq!(Effort::Eco.args("clangd", 16, auto), ["-j=4"]);
        assert!(Effort::Normal.args("clangd", 16, auto).is_empty());
        assert_eq!(
            Effort::Balanced.environment("angular", 16, auto, &none),
            [("NODE_OPTIONS", "--max-old-space-size=3072".to_owned())]
        );
        assert_eq!(
            Effort::Eco.environment("vue", 16, auto, &|n| (n == "NODE_OPTIONS")
                .then(|| "--no-warnings".into())),
            [(
                "NODE_OPTIONS",
                "--no-warnings --max-old-space-size=1536".to_owned()
            )]
        );
        assert_eq!(
            Effort::Eco.environment("kotlin", 16, auto, &none),
            [("JAVA_OPTS", "-Xmx1024m".to_owned())]
        );
        assert_eq!(
            Effort::Balanced.environment("gopls", 16, auto, &none),
            [
                ("GOMEMLIMIT", "3072MiB".to_owned()),
                ("GOMAXPROCS", "8".to_owned())
            ]
        );
        assert!(
            Effort::Normal
                .environment("angular", 16, auto, &none)
                .is_empty()
        );
        assert_eq!(
            Effort::Eco.options("typescript", 16, auto).unwrap()["maxTsServerMemory"],
            1536
        );
        assert_eq!(Effort::Normal.options("typescript", 16, auto), None);
    }

    #[test]
    fn limits_are_added_without_overriding_the_servers_own_options() {
        let own = json!({"preferences": {"a": 1}, "maxTsServerMemory": 100});
        let result = merged(own, Some(json!({"maxTsServerMemory": 3072, "x": 1})));
        assert_eq!(result["maxTsServerMemory"], 100);
        assert_eq!(result["x"], 1);
        assert_eq!(result["preferences"]["a"], 1);
        assert_eq!(merged(Value::Null, Some(json!({"y": 2}))), json!({"y": 2}));
        assert_eq!(merged(json!({"z": 3}), None), json!({"z": 3}));
    }

    #[test]
    fn what_the_person_fixed_wins_over_the_effort_and_zero_leaves_it_to_the_effort() {
        let fixed = Limits {
            threads: 3,
            megabytes: 800,
        };
        for effort in [Effort::Normal, Effort::Balanced, Effort::Eco] {
            assert_eq!(
                effort.options("rust-analyzer", 16, fixed).unwrap()["numThreads"],
                3
            );
            assert_eq!(
                effort.args("jdtls", 16, fixed),
                ["--jvm-arg=-Xmx800m", "--jvm-arg=-XX:ActiveProcessorCount=3"]
            );
            assert_eq!(effort.args("clangd", 16, fixed), ["-j=3"]);
            assert_eq!(
                effort.environment("angular", 16, fixed, &none),
                [("NODE_OPTIONS", "--max-old-space-size=800".to_owned())]
            );
            assert_eq!(
                effort.environment("gopls", 16, fixed, &none),
                [
                    ("GOMEMLIMIT", "800MiB".to_owned()),
                    ("GOMAXPROCS", "3".to_owned())
                ]
            );
            assert_eq!(
                effort.options("typescript", 16, fixed).unwrap()["maxTsServerMemory"],
                800
            );
        }
        let memory_only = Limits {
            megabytes: 900,
            ..Limits::default()
        };
        assert_eq!(
            Effort::Normal.args("jdtls", 16, memory_only),
            ["--jvm-arg=-Xmx900m"]
        );
    }

    #[test]
    fn the_default_is_balanced_and_unknown_values_fall_back_to_it() {
        assert_eq!(Effort::default(), Effort::Balanced);
        assert_eq!(Effort::from_id("n'importe quoi"), Effort::Balanced);
        for effort in [Effort::Normal, Effort::Balanced, Effort::Eco] {
            assert_eq!(Effort::from_id(effort.id()), effort);
        }
        assert_eq!(Effort::Normal.priority(), Priority::Normal);
        assert_eq!(Effort::Eco.priority(), Priority::Background);
    }
}

//! Tous les programmes que Kiln lance : comment savoir s'ils sont là, et comment les installer. L'assistant les
//! installe tous, pour que rien ne soit à ajouter à la main ensuite. Kiln ne
//! les embarque pas (plusieurs gigaoctets) ; l'assistant d'installation écrit un script, montré dans le terminal, qui
//! installe ce qui manque avec les gestionnaires habituels (Homebrew, rustup, npm).

use std::process::Stdio;

use crate::lsp::find_program;

/// Comment savoir qu'un outil est là.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Probe {
    /// Le programme existe.
    Program(&'static str),
    /// Il répond : macOS et rustup posent des relais qui existent sans l'outil derrière.
    Runs(&'static str, &'static [&'static str]),
    /// Le fichier existe, sous le dossier personnel.
    Home(&'static str),
    /// Un programme livré par un composant de rustup, rangé dans la chaîne d'outils et non dans le `PATH`.
    Sysroot(&'static str),
}

impl Probe {
    fn ok(self) -> bool {
        match self {
            Probe::Program(name) => find_program(name).is_some(),
            Probe::Home(file) => std::env::var_os("HOME")
                .is_some_and(|home| std::path::Path::new(&home).join(file).exists()),
            Probe::Sysroot(name) => find_program("rustc")
                .and_then(|rustc| {
                    crate::platform::command(rustc)
                        .args(["--print", "sysroot"])
                        .output()
                        .ok()
                })
                .is_some_and(|out| {
                    let root = String::from_utf8_lossy(&out.stdout).trim().to_owned();
                    std::fs::read_dir(std::path::Path::new(&root).join("lib/rustlib"))
                        .into_iter()
                        .flatten()
                        .flatten()
                        .any(|target| target.path().join("bin").join(name).is_file())
                }),
            Probe::Runs(name, args) => find_program(name).is_some_and(|program| {
                crate::platform::command(program)
                    .args(args)
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .status()
                    .is_ok_and(|s| s.success())
            }),
        }
    }
}

#[derive(Debug)]
pub struct Tool {
    pub id: &'static str,
    pub label: &'static str,
    /// Ce qu'il apporte dans Kiln.
    pub purpose: &'static str,
    pub probes: &'static [Probe],
    /// Les outils à installer d'abord.
    pub needs: &'static [&'static str],
    /// Les commandes, enchaînées : la suivante ne part que si la précédente a réussi.
    pub commands: &'static [&'static str],
}

impl Tool {
    pub fn installed(&self) -> bool {
        self.probes.iter().all(|p| p.ok())
    }
}

use Probe::{Home, Program, Runs, Sysroot};

mod linux;
mod windows;

/// Le client d'Oracle, pris chez Oracle et copié là où Kiln le cherche, après accord sur sa licence.
const ORACLE: &str = r#"(
  set -e
  echo "L'Instant Client appartient à Oracle et a sa propre licence :"
  echo "https://www.oracle.com/downloads/licenses/instant-client-lic.html"
  reply=''
  read -r "reply?Acceptez-vous cette licence ? (o/n) "
  [[ $reply == [oO]* ]]
  work=$(mktemp -d)
  trap 'hdiutil detach -quiet "$work/volume" 2>/dev/null; rm -rf "${work:?}"' EXIT
  curl -fL --progress-bar -o "$work/client.dmg" https://download.oracle.com/otn_software/mac/instantclient/instantclient-basic-macos-arm64.dmg
  hdiutil attach -quiet -nobrowse -readonly -mountpoint "$work/volume" "$work/client.dmg"
  dest="$HOME/Library/Application Support/RSDev/instantclient"
  mkdir -p "$dest"
  ditto "$work/volume" "$dest"
  [[ -f "$dest/libclntsh.dylib" ]]
)"#;

/// Le système pour lequel un catalogue et son script sont écrits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum System {
    Mac,
    Linux,
    Windows,
}

impl System {
    /// Celui sur lequel Kiln tourne.
    pub const CURRENT: System = if cfg!(target_os = "macos") {
        System::Mac
    } else if cfg!(windows) {
        System::Windows
    } else {
        System::Linux
    };

    pub const fn tools(self) -> &'static [Tool] {
        match self {
            System::Mac => MAC,
            System::Linux => linux::TOOLS,
            System::Windows => windows::TOOLS,
        }
    }
}

/// Le catalogue de ce système, dans l'ordre d'installation : un outil vient après ceux dont il a besoin.
pub static TOOLS: &[Tool] = System::CURRENT.tools();

const MAC: &[Tool] = &[
    Tool {
        id: "xcode",
        label: "Outils en ligne de commande d'Apple",
        purpose: "Git, C et C++ (clangd), Swift (sourcekit-lsp), débogueur natif (lldb-dap), Python",
        probes: &[
            Runs("xcode-select", &["-p"]),
            Program("clangd"),
            Program("sourcekit-lsp"),
            Runs("xcrun", &["-f", "lldb-dap"]),
        ],
        needs: &[],
        commands: &[
            "xcode-select -p >/dev/null 2>&1 || xcode-select --install",
            "echo 'Validez la fenêtre d’Apple ; la suite reprend quand l’installation est finie.'",
            "until xcode-select -p >/dev/null 2>&1; do sleep 10; done",
        ],
    },
    Tool {
        id: "brew",
        label: "Homebrew",
        purpose: "Le gestionnaire qui installe les autres outils (demande votre mot de passe)",
        probes: &[Program("brew")],
        needs: &["xcode"],
        commands: &[
            "/bin/bash -c \"$(curl -fsSL https://raw.githubusercontent.com/Homebrew/install/HEAD/install.sh)\"",
        ],
    },
    Tool {
        id: "rust",
        label: "Rust (rustup, cargo)",
        purpose: "Compiler, tester et déboguer les projets Rust",
        probes: &[Runs("rustc", &["--version"]), Runs("cargo", &["--version"])],
        needs: &["xcode"],
        commands: &[
            "command -v rustup >/dev/null 2>&1 || curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y",
            "rustc --version >/dev/null 2>&1 || rustup default stable",
        ],
    },
    Tool {
        id: "rust-tools",
        label: "rust-analyzer, clippy, rustfmt",
        purpose: "Complétion, analyse et formatage du Rust",
        probes: &[
            Runs("rust-analyzer", &["--version"]),
            Runs("cargo", &["clippy", "--version"]),
            Runs("cargo", &["fmt", "--version"]),
        ],
        needs: &["rust"],
        commands: &["rustup component add rust-analyzer clippy rustfmt rust-src"],
    },
    Tool {
        id: "rust-coverage",
        label: "Couverture Rust (cargo-llvm-cov)",
        purpose: "Mesurer la couverture des tests Rust",
        probes: &[
            Runs("cargo", &["llvm-cov", "--version"]),
            Sysroot("llvm-cov"),
        ],
        needs: &["rust"],
        commands: &[
            "rustup component add llvm-tools-preview",
            "cargo llvm-cov --version >/dev/null 2>&1 || cargo install --locked cargo-llvm-cov",
        ],
    },
    Tool {
        id: "node",
        label: "Node.js et npm",
        purpose: "JavaScript, TypeScript, Angular, React, Vue : exécuter, tester, déboguer",
        probes: &[Runs("node", &["--version"]), Program("npm")],
        needs: &["brew"],
        commands: &["brew install node"],
    },
    Tool {
        id: "typescript",
        label: "Serveur TypeScript et JavaScript",
        purpose: "Complétion et erreurs des fichiers .ts, .tsx, .js, .jsx",
        probes: &[Program("typescript-language-server")],
        needs: &["node"],
        commands: &["npm install -g typescript-language-server typescript@5"],
    },
    Tool {
        id: "angular",
        label: "Serveur Angular",
        purpose: "Complétion dans les gabarits Angular",
        probes: &[Program("ngserver")],
        needs: &["node"],
        commands: &["npm install -g @angular/language-server"],
    },
    Tool {
        id: "vue",
        label: "Serveur Vue",
        purpose: "Complétion et erreurs des fichiers .vue",
        probes: &[Program("vue-language-server")],
        needs: &["node"],
        commands: &["npm install -g @vue/language-server@2.2.10 typescript@5"],
    },
    Tool {
        id: "svelte",
        label: "Serveur Svelte",
        purpose: "Complétion et erreurs des fichiers .svelte",
        probes: &[Program("svelteserver")],
        needs: &["node"],
        commands: &["npm install -g svelte-language-server"],
    },
    Tool {
        id: "js-tools",
        label: "Prettier, ESLint, Biome",
        purpose: "Formater et analyser JavaScript et TypeScript quand le projet ne les a pas installés",
        probes: &[Program("prettier"), Program("eslint"), Program("biome")],
        needs: &["node"],
        commands: &["npm install -g prettier eslint @biomejs/biome"],
    },
    Tool {
        id: "packagers",
        label: "pnpm et Yarn",
        purpose: "Les projets qui les utilisent",
        probes: &[Program("pnpm"), Program("yarn")],
        needs: &["node"],
        commands: &["npm install -g pnpm yarn"],
    },
    Tool {
        id: "bun",
        label: "Bun",
        purpose: "Les projets qui l’utilisent",
        probes: &[Program("bun")],
        needs: &["brew"],
        commands: &["brew install oven-sh/bun/bun"],
    },
    Tool {
        id: "pyright",
        label: "Pyright",
        purpose: "Complétion et types du Python",
        probes: &[Program("pyright-langserver")],
        needs: &["node"],
        commands: &["npm install -g pyright"],
    },
    Tool {
        id: "ruff",
        label: "Ruff",
        purpose: "Formatage et analyse du Python",
        probes: &[Program("ruff")],
        needs: &["brew"],
        commands: &["brew install ruff"],
    },
    Tool {
        id: "black",
        label: "Black",
        purpose: "Formatage des projets Python qui le demandent",
        probes: &[Program("black")],
        needs: &["brew"],
        commands: &["brew install black"],
    },
    Tool {
        id: "python-tests",
        label: "pytest et coverage",
        purpose: "Lancer les tests Python et mesurer leur couverture",
        probes: &[Runs("python3", &["-c", "import pytest, coverage"])],
        needs: &["xcode"],
        commands: &["PIP_BREAK_SYSTEM_PACKAGES=1 python3 -m pip install --user pytest coverage"],
    },
    Tool {
        id: "jdk",
        label: "Java (JDK Temurin)",
        purpose: "Compiler, tester et déboguer le Java (demande votre mot de passe)",
        probes: &[Runs("java", &["-version"]), Runs("javac", &["-version"])],
        needs: &["brew"],
        commands: &["brew install --cask temurin"],
    },
    Tool {
        id: "jdtls",
        label: "Serveur Java (jdtls)",
        purpose: "Complétion et erreurs du Java",
        probes: &[Program("jdtls")],
        needs: &["jdk"],
        commands: &["brew install jdtls"],
    },
    Tool {
        id: "kotlin",
        label: "Serveur Kotlin",
        purpose: "Complétion et erreurs du Kotlin",
        probes: &[Program("kotlin-language-server")],
        needs: &["jdk"],
        commands: &["brew install kotlin-language-server"],
    },
    Tool {
        id: "go",
        label: "Go, gopls et Delve",
        purpose: "Compiler, compléter et déboguer le Go",
        probes: &[Runs("go", &["version"]), Program("gopls"), Program("dlv")],
        needs: &["brew"],
        commands: &["brew install go gopls delve"],
    },
    Tool {
        id: "dotnet",
        label: ".NET",
        purpose: "Lancer les services .NET (demande votre mot de passe)",
        probes: &[Runs("dotnet", &["--version"])],
        needs: &["brew"],
        commands: &["brew install --cask dotnet-sdk"],
    },
    Tool {
        id: "maven",
        label: "Maven et Gradle",
        purpose: "Construire les projets Java et Kotlin sans « wrapper »",
        probes: &[Program("mvn"), Program("gradle")],
        needs: &["jdk"],
        commands: &["brew install maven gradle"],
    },
    Tool {
        id: "gh",
        label: "GitHub CLI",
        purpose: "Panneau GitHub et mises à jour depuis un dépôt privé (puis « gh auth login »)",
        probes: &[Program("gh")],
        needs: &["brew"],
        commands: &["brew install gh"],
    },
    Tool {
        id: "docker",
        label: "Docker Desktop",
        purpose: "Panneau Docker et services en conteneurs (à ouvrir une fois après l’installation)",
        probes: &[Program("docker")],
        needs: &["brew"],
        commands: &["brew install --cask docker-desktop"],
    },
    Tool {
        id: "kubectl",
        label: "kubectl",
        purpose: "Panneau Kubernetes",
        probes: &[Program("kubectl")],
        needs: &["brew"],
        commands: &["brew install kubectl"],
    },
    Tool {
        id: "oracle",
        label: "Oracle Instant Client",
        purpose: "Explorateur de bases Oracle (licence d'Oracle à accepter)",
        probes: &[Home(
            "Library/Application Support/RSDev/instantclient/libclntsh.dylib",
        )],
        needs: &[],
        commands: &[ORACLE],
    },
];

pub fn tool(id: &str) -> Option<&'static Tool> {
    TOOLS.iter().find(|t| t.id == id)
}

/// L'état du poste : chaque outil, présent ou non. Lance des programmes : à faire en tâche de fond.
pub fn status() -> Vec<(&'static Tool, bool)> {
    TOOLS.iter().map(|t| (t, t.installed())).collect()
}

/// Ce qu'il faut installer pour obtenir `wanted` : eux et leurs prérequis absents, dans l'ordre du catalogue.
pub fn plan(wanted: &[&str], present: &dyn Fn(&str) -> bool) -> Vec<&'static Tool> {
    let mut chosen: Vec<&str> = Vec::new();
    let mut queue: Vec<&str> = wanted.to_vec();
    while let Some(id) = queue.pop() {
        if chosen.contains(&id) || present(id) {
            continue;
        }
        if let Some(found) = tool(id) {
            chosen.push(found.id);
            queue.extend(found.needs);
        }
    }
    TOOLS.iter().filter(|t| chosen.contains(&t.id)).collect()
}

/// Le script qui installe `tools`. Un échec n'arrête pas les autres ; le bilan les nomme.
pub fn script(tools: &[&Tool]) -> String {
    script_for(System::CURRENT, tools)
}

/// zsh sur Mac, bash sur Linux, PowerShell sur Windows.
pub fn script_for(system: System, tools: &[&Tool]) -> String {
    if system == System::Windows {
        return powershell(tools);
    }
    let mut script = String::from(if system == System::Mac {
        "#!/bin/zsh\n# Écrit par Kiln : installation des outils des langages.\nexport PATH=\"$PATH:/opt/homebrew/bin:/usr/local/bin:$HOME/.cargo/bin\"\nfailed=()\n"
    } else {
        "#!/bin/bash\n# Écrit par Kiln : installation des outils des langages.\nexport PATH=\"$PATH:/usr/local/go/bin:$HOME/go/bin:$HOME/.local/bin:$HOME/.cargo/bin\"\nfailed=()\n"
    });
    for tool in tools {
        let name = tool.label.replace('\'', "’");
        let commands = tool
            .commands
            .iter()
            .map(|c| format!("{{ {c}\n}}"))
            .collect::<Vec<_>>()
            .join(" && ");
        script.push_str(&format!(
            "\nprintf '\\n\\033[1;36m==> %s\\033[0m\\n' '{name}'\nif {commands}; then echo '✓ {name}'; else failed+=('{name}'); fi\nhash -r\n"
        ));
    }
    let count = if system == System::Mac {
        "${#failed}"
    } else {
        "${#failed[@]}"
    };
    script.push_str(&format!("\nif (( {count} )); then\n"));
    script.push_str(
        "  printf '\\n\\033[1;31mNon installés :\\033[0m\\n'\n  printf '  - %s\\n' \"${failed[@]}\"\n  exit 1\nfi\nprintf '\\n\\033[1;32mTout est installé.\\033[0m Rouvrez la fenêtre des outils pour vérifier.\\n'\n",
    );
    script
}

fn powershell(tools: &[&Tool]) -> String {
    // Le `PATH` est relu après chaque outil : un installeur le change sans que ce script le sache.
    let mut script = String::from(
        r#"# Écrit par Kiln : installation des outils des langages.
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
function Update-Path {
    $env:Path = [Environment]::GetEnvironmentVariable('Path', 'Machine') + ';' + [Environment]::GetEnvironmentVariable('Path', 'User') + ";$env:USERPROFILE\.cargo\bin;$env:USERPROFILE\go\bin;$env:APPDATA\npm"
}
function Assert-Ok { if ($LASTEXITCODE -ne 0) { throw "code $LASTEXITCODE" } }
# winget rend un code d'erreur quand le paquet est déjà là et à jour : ce n'est pas un échec.
function Assert-Winget { if ($LASTEXITCODE -ne 0 -and $LASTEXITCODE -ne -1978335189) { throw "winget : code $LASTEXITCODE" } }
$failed = @()
Update-Path
"#,
    );
    for tool in tools {
        let name = tool.label.replace('\'', "’");
        let commands = tool.commands.join("\n    ");
        script.push_str(&format!(
            "\nWrite-Host \"`n==> {name}\" -ForegroundColor Cyan\ntry {{\n    {commands}\n    Write-Host '✓ {name}'\n}} catch {{\n    Write-Host $_ -ForegroundColor Red\n    $failed += '{name}'\n}}\nUpdate-Path\n"
        ));
    }
    script.push_str(
        "\nif ($failed.Count) {\n    Write-Host \"`nNon installés :\" -ForegroundColor Red\n    $failed | ForEach-Object { Write-Host \"  - $_\" }\n} else {\n    Write-Host \"`nTout est installé. Rouvrez Kiln pour qu'il voie le nouveau PATH.\" -ForegroundColor Green\n}\nRead-Host 'Entrée pour fermer'\n",
    );
    script
}

/// La commande qui lance le script écrit : le programme et ses arguments.
pub fn runner(script: &std::path::Path) -> (String, Vec<String>) {
    let path = script.display().to_string();
    match System::CURRENT {
        System::Mac => ("/bin/zsh".into(), vec![path]),
        System::Linux => ("/bin/bash".into(), vec![path]),
        // Un script écrit sur place s'exécute sous « RemoteSigned » : la politique du poste n'est pas contournée.
        System::Windows => (
            "powershell.exe".into(),
            vec![
                "-NoLogo".into(),
                "-ExecutionPolicy".into(),
                "RemoteSigned".into(),
                "-File".into(),
                path,
            ],
        ),
    }
}

/// Écrit le script dans un fichier à la personne seule et rend son chemin.
pub fn write_script(tools: &[&Tool]) -> Result<std::path::PathBuf, String> {
    let dir = crate::update::private_dir("kiln-outils")?;
    let path = dir.join(match System::CURRENT {
        System::Mac => "installer.zsh",
        System::Linux => "installer.sh",
        System::Windows => "installer.ps1",
    });
    // PowerShell 5 lit un script sans marque d'ordre des octets dans le jeu de caractères du système.
    let mark = if System::CURRENT == System::Windows {
        "\u{feff}"
    } else {
        ""
    };
    std::fs::write(&path, format!("{mark}{}", script(tools))).map_err(|e| e.to_string())?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    use std::process::Command;

    #[cfg(target_os = "macos")]
    #[test]
    fn every_language_server_and_debugger_can_be_installed() {
        let covered: Vec<&str> = TOOLS
            .iter()
            .flat_map(|t| t.probes)
            .map(|p| match p {
                Program(name) => *name,
                Runs("xcrun", args) => args[1],
                Runs(name, _) | Home(name) | Sysroot(name) => name,
            })
            .collect();
        for server in crate::lsp::SERVERS {
            assert!(covered.contains(&server.program), "{}", server.program);
        }
        // Ce que les débogueurs et les tests lancent.
        for program in [
            "lldb-dap", "node", "npm", "javac", "java", "go", "dlv", "cargo",
        ] {
            assert!(covered.contains(&program), "{program}");
        }
        // La couverture, les formateurs, les gestionnaires de paquets, les services et les panneaux.
        for program in [
            "llvm-cov", "python3", "prettier", "eslint", "biome", "ruff", "black", "pnpm", "yarn",
            "bun", "dotnet", "mvn", "gradle", "gh", "docker", "kubectl",
        ] {
            assert!(covered.contains(&program), "{program}");
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn the_coverage_plan_only_needs_what_the_catalog_installs() {
        let install: String = TOOLS.iter().flat_map(|t| t.commands).copied().collect();
        for needed in [
            "cargo-llvm-cov",
            "llvm-tools-preview",
            "pytest",
            "coverage",
            "brew install go",
        ] {
            assert!(install.contains(needed), "{needed}");
        }
    }

    /// zsh relit le script complet sans rien exécuter : un guillemet mal fermé dans le catalogue se verrait.
    #[cfg(target_os = "macos")]
    #[test]
    fn the_whole_script_is_valid_shell() {
        let all: Vec<&Tool> = TOOLS.iter().collect();
        let status = Command::new("/bin/zsh")
            .args(["-f", "-n", "-c", &script(&all)])
            .status()
            .unwrap();
        assert!(status.success());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn prerequisites_come_first_and_only_when_missing() {
        let nothing = plan(&["angular", "jdtls"], &|_| false);
        let ids: Vec<&str> = nothing.iter().map(|t| t.id).collect();
        assert_eq!(ids, ["xcode", "brew", "node", "angular", "jdk", "jdtls"]);
        let have = plan(&["angular"], &|id| ["xcode", "brew", "node"].contains(&id));
        assert_eq!(have.iter().map(|t| t.id).collect::<Vec<_>>(), ["angular"]);
        // Chaque prérequis est déclaré avant celui qui le demande.
        for (i, tool) in TOOLS.iter().enumerate() {
            for need in tool.needs {
                assert!(
                    TOOLS[..i].iter().any(|t| t.id == *need),
                    "{} : {need}",
                    tool.id
                );
            }
        }
    }

    /// Le script tourne avec de faux gestionnaires : l'ordre est tenu, et un échec est nommé sans arrêter la suite.
    #[cfg(target_os = "macos")]
    #[test]
    fn the_script_runs_in_order_and_reports_failures() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let journal = dir.path().join("journal");
        for (name, body) in [
            ("brew", "echo \"brew $*\" >> \"$JOURNAL\""),
            (
                "npm",
                "echo \"npm $*\" >> \"$JOURNAL\"; case $* in *angular*) exit 1;; esac",
            ),
        ] {
            let path = dir.path().join(name);
            std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let tools = [
            tool("node").unwrap(),
            tool("angular").unwrap(),
            tool("pyright").unwrap(),
        ];
        let output = Command::new("/bin/zsh")
            .arg("-f")
            .arg("-c")
            .arg(script(&tools))
            .env("PATH", format!("{}:/usr/bin:/bin", dir.path().display()))
            .env("JOURNAL", &journal)
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(1));
        assert_eq!(
            std::fs::read_to_string(journal).unwrap(),
            "brew install node\nnpm install -g @angular/language-server\nnpm install -g pyright\n"
        );
        let shown = String::from_utf8_lossy(&output.stdout);
        assert!(
            shown.contains("Non installés") && shown.contains("- Serveur Angular"),
            "{shown}"
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn the_oracle_client_is_only_fetched_after_the_licence_is_accepted() {
        use std::{io::Write as _, os::unix::fs::PermissionsExt as _};
        let dir = tempfile::tempdir().unwrap();
        let bin = dir.path().join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let fake = |name: &str, body: &str| {
            let path = bin.join(name);
            std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        };
        fake("curl", "echo fetched >> \"$HOME/curl.log\"");
        fake(
            "hdiutil",
            "if [ \"$1\" = attach ]; then mkdir -p \"$6\" && touch \"$6/libclntsh.dylib\"; fi",
        );
        let run = |answer: &str| {
            let mut child = Command::new("/bin/zsh")
                .args(["-f", "-c", ORACLE])
                .env("HOME", dir.path())
                .env("PATH", format!("{}:/usr/bin:/bin", bin.display()))
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .unwrap();
            child
                .stdin
                .take()
                .unwrap()
                .write_all(answer.as_bytes())
                .unwrap();
            child.wait().unwrap().success()
        };
        let library = dir
            .path()
            .join("Library/Application Support/RSDev/instantclient/libclntsh.dylib");
        assert!(!run("n\n"));
        assert!(!dir.path().join("curl.log").exists() && !library.exists());
        assert!(run("o\n"));
        assert!(library.exists());
    }

    /// Les trois catalogues tiennent les mêmes promesses, quel que soit le système qui lance les essais.
    #[test]
    fn every_system_installs_what_kiln_runs_and_orders_it() {
        for system in [System::Mac, System::Linux, System::Windows] {
            let tools = system.tools();
            for (i, tool) in tools.iter().enumerate() {
                for need in tool.needs {
                    assert!(
                        tools[..i].iter().any(|t| t.id == *need),
                        "{system:?} {} : {need}",
                        tool.id
                    );
                }
            }
            let install: String = tools.iter().flat_map(|t| t.commands).copied().collect();
            for needed in [
                "typescript-language-server",
                "@angular/language-server",
                "@vue/language-server@2.2.10",
                "svelte-language-server",
                "pyright",
                "pytest",
                "coverage",
                "black",
                "ruff",
                "cargo-llvm-cov",
                "llvm-tools-preview",
                "rust-analyzer",
                "gopls",
                "delve",
                "jdtls",
                "kotlin-language-server",
                "gradle",
                "kubectl",
                "pnpm",
                "instantclient",
            ] {
                assert!(install.contains(needed), "{system:?} : {needed}");
            }
        }
    }

    #[test]
    fn linux_and_windows_scripts_name_every_tool() {
        for system in [System::Linux, System::Windows] {
            let tools: Vec<&Tool> = system.tools().iter().collect();
            let script = script_for(system, &tools);
            for tool in &tools {
                assert!(
                    script.contains(&tool.label.replace('\'', "’")),
                    "{}",
                    tool.id
                );
            }
        }
    }

    /// bash relit le script de Linux sans rien exécuter.
    #[test]
    #[cfg(unix)]
    fn the_linux_script_is_valid_shell() {
        let tools: Vec<&Tool> = System::Linux.tools().iter().collect();
        let status = Command::new("/bin/bash")
            .args(["-n", "-c", &script_for(System::Linux, &tools)])
            .status()
            .unwrap();
        assert!(status.success());
    }
}

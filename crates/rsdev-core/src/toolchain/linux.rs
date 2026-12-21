//! Debian, Ubuntu et leurs dérivés : `apt`, et les installeurs officiels pour ce que la distribution n'a pas ou trop vieux.

use super::{
    Probe::{Home, Program, Runs, Sysroot},
    Tool,
};

pub const TOOLS: &[Tool] = &[
    Tool {
        id: "base",
        label: "Outils de développement du système",
        purpose: "Git, C et C++ (clangd), débogueur natif (lldb-dap), Python",
        probes: &[
            Program("git"),
            Program("clangd"),
            Program("lldb-dap"),
            Program("python3"),
            Program("sqlite3"),
        ],
        needs: &[],
        commands: &[
            r#"sudo apt-get update && sudo apt-get install -y git curl unzip sqlite3 build-essential clang clangd lldb pkg-config libssl-dev python3 python3-pip python3-venv"#,
            r#"command -v lldb-dap >/dev/null || { a=$(ls /usr/bin/lldb-dap-* 2>/dev/null | sort -V | tail -1); [ -z "$a" ] || sudo ln -sf "$a" /usr/local/bin/lldb-dap; }"#,
        ],
    },
    Tool {
        id: "rust",
        label: "Rust (rustup, cargo)",
        purpose: "Compiler, tester et déboguer les projets Rust",
        probes: &[Runs("rustc", &["--version"]), Runs("cargo", &["--version"])],
        needs: &["base"],
        commands: &[
            r#"command -v rustup >/dev/null 2>&1 || curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y"#,
            r#"rustc --version >/dev/null 2>&1 || rustup default stable"#,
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
        commands: &[r#"rustup component add rust-analyzer clippy rustfmt rust-src"#],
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
            r#"rustup component add llvm-tools-preview"#,
            r#"cargo llvm-cov --version >/dev/null 2>&1 || cargo install --locked cargo-llvm-cov"#,
        ],
    },
    Tool {
        id: "node",
        label: "Node.js et npm",
        purpose: "JavaScript, TypeScript, Angular, React, Vue : exécuter, tester, déboguer",
        probes: &[Runs("node", &["--version"]), Program("npm")],
        needs: &["base"],
        commands: &[
            r#"curl -fsSL https://deb.nodesource.com/setup_22.x | sudo -E bash -"#,
            r#"sudo apt-get install -y nodejs"#,
        ],
    },
    Tool {
        id: "typescript",
        label: "Serveur TypeScript et JavaScript",
        purpose: "Complétion et erreurs des fichiers .ts, .tsx, .js, .jsx",
        probes: &[Program("typescript-language-server")],
        needs: &["node"],
        commands: &[r#"sudo npm install -g typescript-language-server typescript@5"#],
    },
    Tool {
        id: "angular",
        label: "Serveur Angular",
        purpose: "Complétion dans les gabarits Angular",
        probes: &[Program("ngserver")],
        needs: &["node"],
        commands: &[r#"sudo npm install -g @angular/language-server"#],
    },
    Tool {
        id: "vue",
        label: "Serveur Vue",
        purpose: "Complétion et erreurs des fichiers .vue",
        probes: &[Program("vue-language-server")],
        needs: &["node"],
        commands: &[r#"sudo npm install -g @vue/language-server@2.2.10 typescript@5"#],
    },
    Tool {
        id: "svelte",
        label: "Serveur Svelte",
        purpose: "Complétion et erreurs des fichiers .svelte",
        probes: &[Program("svelteserver")],
        needs: &["node"],
        commands: &[r#"sudo npm install -g svelte-language-server"#],
    },
    Tool {
        id: "js-tools",
        label: "Prettier, ESLint, Biome",
        purpose: "Formater et analyser JavaScript et TypeScript",
        probes: &[Program("prettier"), Program("eslint"), Program("biome")],
        needs: &["node"],
        commands: &[r#"sudo npm install -g prettier eslint @biomejs/biome"#],
    },
    Tool {
        id: "packagers",
        label: "pnpm et Yarn",
        purpose: "Les projets qui les utilisent",
        probes: &[Program("pnpm"), Program("yarn")],
        needs: &["node"],
        commands: &[r#"sudo npm install -g pnpm yarn"#],
    },
    Tool {
        id: "pyright",
        label: "Pyright",
        purpose: "Complétion et types du Python",
        probes: &[Program("pyright-langserver")],
        needs: &["node"],
        commands: &[r#"sudo npm install -g pyright"#],
    },
    Tool {
        id: "bun",
        label: "Bun",
        purpose: "Les projets qui l’utilisent",
        probes: &[Program("bun")],
        needs: &["base"],
        commands: &[r#"curl -fsSL https://bun.sh/install | bash"#],
    },
    Tool {
        id: "python-tools",
        label: "Ruff, Black, pytest et coverage",
        purpose: "Formater, analyser, tester le Python et mesurer sa couverture",
        probes: &[
            Program("ruff"),
            Program("black"),
            Runs("python3", &["-c", "import pytest, coverage"]),
        ],
        needs: &["base"],
        commands: &[
            r#"PIP_BREAK_SYSTEM_PACKAGES=1 python3 -m pip install --user ruff black pytest coverage"#,
        ],
    },
    Tool {
        id: "jdk",
        label: "Java (JDK)",
        purpose: "Compiler, tester et déboguer le Java",
        probes: &[Runs("java", &["-version"]), Runs("javac", &["-version"])],
        needs: &["base"],
        commands: &[r#"sudo apt-get install -y default-jdk"#],
    },
    Tool {
        id: "jdtls",
        label: "Serveur Java (jdtls)",
        purpose: "Complétion et erreurs du Java",
        probes: &[Program("jdtls")],
        needs: &["jdk"],
        commands: &[
            r#"mkdir -p "$HOME/.local/share/jdtls" "$HOME/.local/bin" && curl -fL https://download.eclipse.org/jdtls/snapshots/jdt-language-server-latest.tar.gz | tar -xz -C "$HOME/.local/share/jdtls" && ln -sf "$HOME/.local/share/jdtls/bin/jdtls" "$HOME/.local/bin/jdtls""#,
        ],
    },
    Tool {
        id: "kotlin",
        label: "Serveur Kotlin",
        purpose: "Complétion et erreurs du Kotlin",
        probes: &[Program("kotlin-language-server")],
        needs: &["jdk"],
        commands: &[
            r#"work=$(mktemp -d) && curl -fL -o "$work/server.zip" https://github.com/fwcd/kotlin-language-server/releases/latest/download/server.zip && mkdir -p "$HOME/.local/share/kotlin-language-server" "$HOME/.local/bin" && unzip -oq "$work/server.zip" -d "$HOME/.local/share/kotlin-language-server" && ln -sf "$HOME/.local/share/kotlin-language-server/server/bin/kotlin-language-server" "$HOME/.local/bin/kotlin-language-server" && rm -rf "${work:?}""#,
        ],
    },
    Tool {
        id: "go",
        label: "Go, gopls et Delve",
        purpose: "Compiler, compléter et déboguer le Go",
        probes: &[Runs("go", &["version"]), Program("gopls"), Program("dlv")],
        needs: &["base"],
        commands: &[
            r#"command -v go >/dev/null 2>&1 || [ -x /usr/local/go/bin/go ] || { v=$(curl -fsSL "https://go.dev/VERSION?m=text" | head -1) && curl -fsSL "https://go.dev/dl/$v.linux-$(dpkg --print-architecture).tar.gz" | sudo tar -xz -C /usr/local; }"#,
            r#"export PATH="$PATH:/usr/local/go/bin" && go install golang.org/x/tools/gopls@latest && go install github.com/go-delve/delve/cmd/dlv@latest"#,
        ],
    },
    Tool {
        id: "dotnet",
        label: ".NET",
        purpose: "Lancer les services .NET",
        probes: &[Runs("dotnet", &["--version"])],
        needs: &["base"],
        commands: &[
            r#"curl -fsSL https://dot.net/v1/dotnet-install.sh | bash -s -- --channel LTS"#,
        ],
    },
    Tool {
        id: "maven",
        label: "Maven et Gradle",
        purpose: "Construire les projets Java et Kotlin sans « wrapper »",
        probes: &[Program("mvn"), Program("gradle")],
        needs: &["jdk"],
        commands: &[
            r#"sudo apt-get install -y maven"#,
            r#"command -v gradle >/dev/null 2>&1 || { work=$(mktemp -d) && curl -fL -o "$work/gradle.zip" https://services.gradle.org/distributions/gradle-8.14-bin.zip && mkdir -p "$HOME/.local/share" "$HOME/.local/bin" && unzip -oq "$work/gradle.zip" -d "$HOME/.local/share" && ln -sf "$HOME/.local/share/gradle-8.14/bin/gradle" "$HOME/.local/bin/gradle" && rm -rf "${work:?}"; }"#,
        ],
    },
    Tool {
        id: "gh",
        label: "GitHub CLI",
        purpose: "Panneau GitHub et mises à jour depuis un dépôt privé (puis « gh auth login »)",
        probes: &[Program("gh")],
        needs: &["base"],
        commands: &[r#"sudo apt-get install -y gh"#],
    },
    Tool {
        id: "docker",
        label: "Docker",
        purpose: "Panneau Docker et services (ajoutez-vous au groupe « docker » pour vous en servir)",
        probes: &[Program("docker")],
        needs: &["base"],
        commands: &[
            r#"sudo apt-get install -y docker.io"#,
            r#"sudo apt-get install -y docker-compose-v2 || sudo apt-get install -y docker-compose"#,
        ],
    },
    Tool {
        id: "kubectl",
        label: "kubectl",
        purpose: "Panneau Kubernetes",
        probes: &[Program("kubectl")],
        needs: &["base"],
        commands: &[
            r#"mkdir -p "$HOME/.local/bin" && curl -fL -o "$HOME/.local/bin/kubectl" "https://dl.k8s.io/release/$(curl -fsSL https://dl.k8s.io/release/stable.txt)/bin/linux/$(dpkg --print-architecture)/kubectl" && chmod +x "$HOME/.local/bin/kubectl""#,
        ],
    },
    Tool {
        id: "oracle",
        label: "Oracle Instant Client",
        purpose: "Explorateur de bases Oracle (licence d’Oracle à accepter)",
        probes: &[Home(".config/rsdev/instantclient/libclntsh.so")],
        needs: &["base"],
        commands: &[r#"(
  set -e
  echo "L'Instant Client appartient à Oracle et a sa propre licence :"
  echo "https://www.oracle.com/downloads/licenses/instant-client-lic.html"
  read -r -p "Acceptez-vous cette licence ? (o/n) " reply
  [[ $reply == [oO]* ]]
  case $(dpkg --print-architecture) in arm64) name=linux-arm64 ;; *) name=linuxx64 ;; esac
  dir=$([[ $name == linux-arm64 ]] && echo linux/instantclient || echo linux/instantclient)
  work=$(mktemp -d)
  trap 'rm -rf "${work:?}"' EXIT
  curl -fL --progress-bar -o "$work/client.zip" "https://download.oracle.com/otn_software/$dir/instantclient-basic-$name.zip"
  unzip -q "$work/client.zip" -d "$work/out"
  dest="$HOME/.config/rsdev/instantclient"
  mkdir -p "$dest"
  cp -a "$work"/out/instantclient*/. "$dest"
  sudo apt-get install -y libaio1t64 || sudo apt-get install -y libaio1
  [[ -e "$dest/libclntsh.so" ]]
)"#],
    },
];

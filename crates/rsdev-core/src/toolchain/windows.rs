//! Windows 10 et 11 : `winget`, npm, et les archives officielles pour ce que `winget` n'a pas. Les commandes sont en PowerShell.

use super::{
    Probe::{Home, Program, Runs, Sysroot},
    Tool,
};

pub const TOOLS: &[Tool] = &[
    Tool {
        id: "base",
        label: "Git et outils de construction de Microsoft",
        purpose: "Git, et l’éditeur de liens que Rust demande",
        probes: &[Program("git")],
        needs: &[],
        commands: &[
            r#"winget install --id Git.Git -e --accept-package-agreements --accept-source-agreements --disable-interactivity; Assert-Winget"#,
            r#"winget install --id Microsoft.VisualStudio.2022.BuildTools -e --accept-package-agreements --accept-source-agreements --override "--wait --passive --add Microsoft.VisualStudio.Workload.VCTools --includeRecommended"; Assert-Winget"#,
        ],
    },
    Tool {
        id: "sqlite",
        label: "SQLite",
        purpose: "Explorateur des bases SQLite",
        probes: &[Program("sqlite3")],
        needs: &[],
        commands: &[
            r#"winget install --id SQLite.SQLite -e --accept-package-agreements --accept-source-agreements --disable-interactivity; Assert-Winget"#,
        ],
    },
    Tool {
        id: "llvm",
        label: "LLVM",
        purpose: "C et C++ (clangd), débogueur natif (lldb-dap)",
        probes: &[Program("clangd"), Program("lldb-dap")],
        needs: &[],
        commands: &[
            r#"winget install --id LLVM.LLVM -e --accept-package-agreements --accept-source-agreements --disable-interactivity; Assert-Winget"#,
        ],
    },
    Tool {
        id: "rust",
        label: "Rust (rustup, cargo)",
        purpose: "Compiler, tester et déboguer les projets Rust",
        probes: &[Runs("rustc", &["--version"]), Runs("cargo", &["--version"])],
        needs: &["base"],
        commands: &[
            r#"winget install --id Rustlang.Rustup -e --accept-package-agreements --accept-source-agreements --disable-interactivity; Assert-Winget"#,
            r#"Update-Path; rustup default stable; Assert-Ok"#,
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
        commands: &[r#"rustup component add rust-analyzer clippy rustfmt rust-src; Assert-Ok"#],
    },
    Tool {
        id: "rust-coverage",
        label: "Couverture Rust (cargo-llvm-cov)",
        purpose: "Mesurer la couverture des tests Rust",
        probes: &[
            Runs("cargo", &["llvm-cov", "--version"]),
            Sysroot("llvm-cov.exe"),
        ],
        needs: &["rust"],
        commands: &[
            r#"rustup component add llvm-tools-preview; Assert-Ok"#,
            r#"cargo install --locked cargo-llvm-cov; Assert-Ok"#,
        ],
    },
    Tool {
        id: "node",
        label: "Node.js et npm",
        purpose: "JavaScript, TypeScript, Angular, React, Vue : exécuter, tester, déboguer",
        probes: &[Runs("node", &["--version"]), Program("npm")],
        needs: &[],
        commands: &[
            r#"winget install --id OpenJS.NodeJS.LTS -e --accept-package-agreements --accept-source-agreements --disable-interactivity; Assert-Winget"#,
        ],
    },
    Tool {
        id: "typescript",
        label: "Serveur TypeScript et JavaScript",
        purpose: "Complétion et erreurs des fichiers .ts, .tsx, .js, .jsx",
        probes: &[Program("typescript-language-server")],
        needs: &["node"],
        commands: &[r#"npm install -g typescript-language-server typescript@5; Assert-Ok"#],
    },
    Tool {
        id: "angular",
        label: "Serveur Angular",
        purpose: "Complétion dans les gabarits Angular",
        probes: &[Program("ngserver")],
        needs: &["node"],
        commands: &[r#"npm install -g @angular/language-server; Assert-Ok"#],
    },
    Tool {
        id: "vue",
        label: "Serveur Vue",
        purpose: "Complétion et erreurs des fichiers .vue",
        probes: &[Program("vue-language-server")],
        needs: &["node"],
        commands: &[r#"npm install -g @vue/language-server@2.2.10 typescript@5; Assert-Ok"#],
    },
    Tool {
        id: "svelte",
        label: "Serveur Svelte",
        purpose: "Complétion et erreurs des fichiers .svelte",
        probes: &[Program("svelteserver")],
        needs: &["node"],
        commands: &[r#"npm install -g svelte-language-server; Assert-Ok"#],
    },
    Tool {
        id: "js-tools",
        label: "Prettier, ESLint, Biome",
        purpose: "Formater et analyser JavaScript et TypeScript",
        probes: &[Program("prettier"), Program("eslint"), Program("biome")],
        needs: &["node"],
        commands: &[r#"npm install -g prettier eslint @biomejs/biome; Assert-Ok"#],
    },
    Tool {
        id: "packagers",
        label: "pnpm et Yarn",
        purpose: "Les projets qui les utilisent",
        probes: &[Program("pnpm"), Program("yarn")],
        needs: &["node"],
        commands: &[r#"npm install -g pnpm yarn; Assert-Ok"#],
    },
    Tool {
        id: "pyright",
        label: "Pyright",
        purpose: "Complétion et types du Python",
        probes: &[Program("pyright-langserver")],
        needs: &["node"],
        commands: &[r#"npm install -g pyright; Assert-Ok"#],
    },
    Tool {
        id: "bun",
        label: "Bun",
        purpose: "Les projets qui l’utilisent",
        probes: &[Program("bun")],
        needs: &[],
        commands: &[
            r#"winget install --id Oven-sh.Bun -e --accept-package-agreements --accept-source-agreements --disable-interactivity; Assert-Winget"#,
        ],
    },
    Tool {
        id: "python-tools",
        label: "Python, Ruff, Black, pytest et coverage",
        purpose: "Python et ses outils : format, analyse, tests, couverture",
        probes: &[
            Runs("python", &["-c", "import pytest, coverage"]),
            Runs("python", &["-m", "ruff", "--version"]),
            Runs("python", &["-m", "black", "--version"]),
        ],
        needs: &[],
        commands: &[
            r#"winget install --id Python.Python.3.13 -e --accept-package-agreements --accept-source-agreements --disable-interactivity; Assert-Winget"#,
            r#"Update-Path; python -m pip install --user ruff black pytest coverage; Assert-Ok"#,
        ],
    },
    Tool {
        id: "jdk",
        label: "Java (JDK Temurin)",
        purpose: "Compiler, tester et déboguer le Java",
        probes: &[Runs("java", &["-version"]), Runs("javac", &["-version"])],
        needs: &[],
        commands: &[
            r#"winget install --id EclipseAdoptium.Temurin.21.JDK -e --accept-package-agreements --accept-source-agreements --disable-interactivity; Assert-Winget"#,
        ],
    },
    Tool {
        id: "jdtls",
        label: "Serveur Java (jdtls)",
        purpose: "Complétion et erreurs du Java",
        probes: &[Program("jdtls")],
        needs: &["jdk", "node"],
        commands: &[
            r#"New-Item -ItemType Directory -Force "$env:LOCALAPPDATA\RSDev\tools\jdtls", "$env:APPDATA\npm" | Out-Null; $tar = Join-Path $env:TEMP "jdtls.tar.gz"; Invoke-WebRequest -UseBasicParsing -Uri "https://download.eclipse.org/jdtls/snapshots/jdt-language-server-latest.tar.gz" -OutFile $tar; tar -xzf $tar -C "$env:LOCALAPPDATA\RSDev\tools\jdtls"; Assert-Ok; Remove-Item $tar"#,
            r#"Set-Content -Path "$env:APPDATA\npm\jdtls.cmd" -Value "@echo off`r`ncall `"$env:LOCALAPPDATA\RSDev\tools\jdtls\bin\jdtls.bat`" %*""#,
        ],
    },
    Tool {
        id: "kotlin",
        label: "Serveur Kotlin",
        purpose: "Complétion et erreurs du Kotlin",
        probes: &[Program("kotlin-language-server")],
        needs: &["jdk", "node"],
        commands: &[
            r#"$zip = Join-Path $env:TEMP "kiln-outil.zip"; Invoke-WebRequest -UseBasicParsing -Uri "https://github.com/fwcd/kotlin-language-server/releases/latest/download/server.zip" -OutFile $zip; New-Item -ItemType Directory -Force "$env:LOCALAPPDATA\RSDev\tools\kotlin", "$env:APPDATA\npm" | Out-Null; Expand-Archive -Force $zip "$env:LOCALAPPDATA\RSDev\tools\kotlin"; Remove-Item $zip"#,
            r#"Set-Content -Path "$env:APPDATA\npm\kotlin-language-server.cmd" -Value "@echo off`r`ncall `"$env:LOCALAPPDATA\RSDev\tools\kotlin\server\bin\kotlin-language-server.bat`" %*""#,
        ],
    },
    Tool {
        id: "go",
        label: "Go, gopls et Delve",
        purpose: "Compiler, compléter et déboguer le Go",
        probes: &[Runs("go", &["version"]), Program("gopls"), Program("dlv")],
        needs: &[],
        commands: &[
            r#"winget install --id GoLang.Go -e --accept-package-agreements --accept-source-agreements --disable-interactivity; Assert-Winget"#,
            r#"Update-Path; go install golang.org/x/tools/gopls@latest; Assert-Ok; go install github.com/go-delve/delve/cmd/dlv@latest; Assert-Ok"#,
        ],
    },
    Tool {
        id: "dotnet",
        label: ".NET",
        purpose: "Lancer les services .NET",
        probes: &[Runs("dotnet", &["--version"])],
        needs: &[],
        commands: &[
            r#"winget install --id Microsoft.DotNet.SDK.8 -e --accept-package-agreements --accept-source-agreements --disable-interactivity; Assert-Winget"#,
        ],
    },
    Tool {
        id: "maven",
        label: "Maven et Gradle",
        purpose: "Construire les projets Java et Kotlin sans « wrapper »",
        probes: &[Program("mvn"), Program("gradle")],
        needs: &["jdk", "node"],
        commands: &[
            r#"$zip = Join-Path $env:TEMP "kiln-outil.zip"; Invoke-WebRequest -UseBasicParsing -Uri "https://archive.apache.org/dist/maven/maven-3/3.9.9/binaries/apache-maven-3.9.9-bin.zip" -OutFile $zip; New-Item -ItemType Directory -Force "$env:LOCALAPPDATA\RSDev\tools", "$env:APPDATA\npm" | Out-Null; Expand-Archive -Force $zip "$env:LOCALAPPDATA\RSDev\tools"; Remove-Item $zip"#,
            r#"Set-Content -Path "$env:APPDATA\npm\mvn.cmd" -Value "@echo off`r`ncall `"$env:LOCALAPPDATA\RSDev\tools\apache-maven-3.9.9\bin\mvn.cmd`" %*""#,
            r#"$zip = Join-Path $env:TEMP "kiln-outil.zip"; Invoke-WebRequest -UseBasicParsing -Uri "https://services.gradle.org/distributions/gradle-8.14-bin.zip" -OutFile $zip; New-Item -ItemType Directory -Force "$env:LOCALAPPDATA\RSDev\tools", "$env:APPDATA\npm" | Out-Null; Expand-Archive -Force $zip "$env:LOCALAPPDATA\RSDev\tools"; Remove-Item $zip"#,
            r#"Set-Content -Path "$env:APPDATA\npm\gradle.cmd" -Value "@echo off`r`ncall `"$env:LOCALAPPDATA\RSDev\tools\gradle-8.14\bin\gradle.bat`" %*""#,
        ],
    },
    Tool {
        id: "gh",
        label: "GitHub CLI",
        purpose: "Panneau GitHub et mises à jour depuis un dépôt privé (puis « gh auth login »)",
        probes: &[Program("gh")],
        needs: &[],
        commands: &[
            r#"winget install --id GitHub.cli -e --accept-package-agreements --accept-source-agreements --disable-interactivity; Assert-Winget"#,
        ],
    },
    Tool {
        id: "docker",
        label: "Docker Desktop",
        purpose: "Panneau Docker et services (à ouvrir une fois après l’installation)",
        probes: &[Program("docker")],
        needs: &[],
        commands: &[
            r#"winget install --id Docker.DockerDesktop -e --accept-package-agreements --accept-source-agreements --disable-interactivity; Assert-Winget"#,
        ],
    },
    Tool {
        id: "kubectl",
        label: "kubectl",
        purpose: "Panneau Kubernetes",
        probes: &[Program("kubectl")],
        needs: &[],
        commands: &[
            r#"winget install --id Kubernetes.kubectl -e --accept-package-agreements --accept-source-agreements --disable-interactivity; Assert-Winget"#,
        ],
    },
    Tool {
        id: "oracle",
        label: "Oracle Instant Client",
        purpose: "Explorateur de bases Oracle (licence d’Oracle à accepter)",
        probes: &[Home("AppData/Roaming/RSDev/instantclient/oci.dll")],
        needs: &[],
        commands: &[
            r#"$answer = Read-Host "L'Instant Client appartient à Oracle (https://www.oracle.com/downloads/licenses/instant-client-lic.html). Acceptez-vous cette licence ? (o/n)"
if ($answer -notmatch '^[oO]') { throw "licence refusée" }
$zip = Join-Path $env:TEMP "instantclient.zip"
Invoke-WebRequest -UseBasicParsing -Uri "https://download.oracle.com/otn_software/nt/instantclient/instantclient-basic-windows.zip" -OutFile $zip
$out = Join-Path $env:TEMP "instantclient"
Expand-Archive -Force $zip $out
$dest = "$env:APPDATA\RSDev\instantclient"
New-Item -ItemType Directory -Force $dest | Out-Null
Copy-Item -Recurse -Force "$out\instantclient*\*" $dest
Remove-Item -Recurse -Force $zip, $out"#,
        ],
    },
];

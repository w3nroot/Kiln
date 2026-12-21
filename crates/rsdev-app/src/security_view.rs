//! La fenêtre Sécurité : dépendances, failles connues, mises à jour, audit du code et de l'infrastructure.
//!
//! L'inventaire et l'audit du code se font sur le disque, à l'ouverture. Les failles (OSV.dev) et les mises à jour
//! (registres des paquets) passent par le réseau : elles ne se lancent que sur un clic, et le bouton dit ce qu'il envoie.

use std::path::{Path, PathBuf};

use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Selectable as _, Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use lsp_types::{Diagnostic, DiagnosticSeverity, NumberOrString, Position, Range};
use rsdev_core::{
    security::{
        self, Category, Finding, Severity,
        deps::{self, Dependency},
        history::{self, Leak},
        ignore::{self, Ignored},
        licenses::{self, Kind, Licenses},
        osv::{self, Vulnerability},
        sarif, sbom,
        updates::{self, Update},
    },
    task::Task as Command,
};

use crate::appearance::icon;

/// Un constat du code ou d'un secret (par opposition à l'infrastructure et aux licences).
fn is_code(finding: &Finding) -> bool {
    matches!(finding.category, Category::Code | Category::Secret)
}

/// Au-delà, la liste des dépendances est tronquée à l'écran (le rapport les compte toutes).
const MAX_ROWS: usize = 400;

pub enum SecurityEvent {
    /// Aller à un emplacement (ligne et colonne à partir de 0).
    Open(PathBuf, (u32, u32)),
    /// Lancer une commande (mise à jour d'une dépendance).
    Run(Command),
    Notice(String),
    /// Les constats ont changé (analyse finie, constat écarté ou rétabli) : les éditeurs ouverts les redessinent.
    Changed,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Vulnerabilities,
    Dependencies,
    Licenses,
    Updates,
    Code,
    Infrastructure,
    History,
}

/// Une ligne de liste, avec ce que le volet de détail montrera quand on la choisit.
struct Row {
    color: Hsla,
    title: String,
    note: String,
    open: Option<(PathBuf, (u32, u32))>,
    action: Option<Command>,
    detail: Vec<String>,
    url: Option<String>,
    /// La clé qui permet d'ignorer ce constat (aucune pour une dépendance ou une mise à jour).
    key: Option<String>,
}

pub struct Security {
    dir: PathBuf,
    tab: Tab,
    selected: Option<usize>,
    dependencies: Vec<Dependency>,
    licenses: Licenses,
    findings: Vec<Finding>,
    vulnerabilities: Option<Vec<Vulnerability>>,
    updates: Option<Vec<Update>>,
    scanned: bool,
    scanning: Option<Task<()>>,
    looking: Option<Task<()>>,
    checking: Option<Task<()>>,
    reading_history: Option<Task<()>>,
    leaks: Option<Vec<Leak>>,
    ignored: Ignored,
    show_ignored: bool,
    error: Option<SharedString>,
}

impl EventEmitter<SecurityEvent> for Security {}

impl Default for Security {
    fn default() -> Self {
        Self {
            dir: PathBuf::new(),
            tab: Tab::Vulnerabilities,
            selected: None,
            dependencies: Vec::new(),
            licenses: Licenses::new(),
            findings: Vec::new(),
            vulnerabilities: None,
            updates: None,
            scanned: false,
            scanning: None,
            looking: None,
            checking: None,
            reading_history: None,
            leaks: None,
            ignored: Ignored::default(),
            show_ignored: false,
            error: None,
        }
    }
}

/// Ce que la palette peut demander au panneau Sécurité.
#[derive(Clone, Copy)]
pub enum SecurityCommand {
    Rescan,
    Vulnerabilities,
    Updates,
    Report,
    Sbom,
    Sarif,
    History,
    Notices,
}

impl Security {
    pub fn set_project(&mut self, dir: PathBuf) {
        let ignored = Ignored::load(&dir);
        *self = Self {
            dir,
            ignored,
            ..Self::default()
        };
    }

    /// À l'ouverture du panneau : l'inventaire et l'audit local, une seule fois par projet.
    pub fn open(&mut self, cx: &mut Context<Self>) {
        if !self.scanned && self.scanning.is_none() && !self.dir.as_os_str().is_empty() {
            self.scan(cx);
        }
    }

    fn scan(&mut self, cx: &mut Context<Self>) {
        let dir = self.dir.clone();
        let work = cx.background_spawn(async move {
            let dependencies = deps::scan(&dir);
            let found = licenses::scan(&dir, &dependencies);
            (dependencies, found, security::audit(&dir))
        });
        self.ignored = Ignored::load(&self.dir);
        self.error = None;
        self.scanning = Some(cx.spawn(async move |this, cx| {
            let (dependencies, found, findings) = work.await;
            this.update(cx, |this, cx| {
                this.dependencies = dependencies;
                this.licenses = found;
                this.findings = findings;
                this.scanned = true;
                this.scanning = None;
                this.selected = None;
                cx.emit(SecurityEvent::Changed);
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    fn look_for_vulnerabilities(&mut self, cx: &mut Context<Self>) {
        let dependencies = self.dependencies.clone();
        let work = cx.background_spawn(async move { osv::scan(&dependencies) });
        self.error = None;
        self.tab = Tab::Vulnerabilities;
        self.selected = None;
        self.looking = Some(cx.spawn(async move |this, cx| {
            let result = work.await;
            this.update(cx, |this, cx| {
                this.looking = None;
                match result {
                    Ok(found) => this.vulnerabilities = Some(found),
                    Err(error) => this.error = Some(error.into()),
                }
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    fn check_updates(&mut self, cx: &mut Context<Self>) {
        let dependencies = self.dependencies.clone();
        let work = cx.background_spawn(async move { updates::check(&dependencies, false) });
        self.error = None;
        self.tab = Tab::Updates;
        self.selected = None;
        self.checking = Some(cx.spawn(async move |this, cx| {
            let found = work.await;
            this.update(cx, |this, cx| {
                this.checking = None;
                this.updates = Some(found);
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    /// Une commande de la palette : le panneau s'ouvre sur son résultat.
    pub fn command(&mut self, command: SecurityCommand, cx: &mut Context<Self>) {
        self.open(cx);
        match command {
            SecurityCommand::Rescan => self.scan(cx),
            SecurityCommand::Vulnerabilities => self.look_for_vulnerabilities(cx),
            SecurityCommand::Updates => self.check_updates(cx),
            SecurityCommand::Report => self.copy_report(cx),
            SecurityCommand::Sbom => self.export_sbom(cx),
            SecurityCommand::Sarif => self.export_sarif(cx),
            SecurityCommand::History => self.scan_history(cx),
            SecurityCommand::Notices => self.export_notices(cx),
        }
    }

    /// Écrit `THIRD_PARTY_LICENSES.md` à la racine : les composants livrés, regroupés par licence.
    fn export_notices(&mut self, cx: &mut Context<Self>) {
        let name = self
            .dir
            .file_name()
            .map_or_else(|| "projet".to_owned(), |n| n.to_string_lossy().into_owned());
        let text = licenses::notices(&name, &self.dependencies, &self.licenses);
        let message = match std::fs::write(self.dir.join("THIRD_PARTY_LICENSES.md"), text) {
            Ok(()) => "Licences tierces écrites dans THIRD_PARTY_LICENSES.md".to_owned(),
            Err(error) => format!("Impossible d'écrire THIRD_PARTY_LICENSES.md : {error}"),
        };
        cx.emit(SecurityEvent::Notice(message));
    }

    fn copy_report(&mut self, cx: &mut Context<Self>) {
        let name = self
            .dir
            .file_name()
            .map_or_else(|| "projet".to_owned(), |n| n.to_string_lossy().into_owned());
        let vulnerabilities: Vec<Vulnerability> = self
            .vulnerabilities
            .iter()
            .flatten()
            .filter(|v| !self.ignored.contains(&ignore::vulnerability_key(v)))
            .cloned()
            .collect();
        let findings: Vec<Finding> = self
            .findings
            .iter()
            .filter(|f| !self.ignored.contains(&ignore::finding_key(f)))
            .cloned()
            .collect();
        let text = security::report(
            &name,
            &self.dependencies,
            &vulnerabilities,
            self.updates.as_deref().unwrap_or_default(),
            &findings,
        );
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        cx.emit(SecurityEvent::Notice(
            "Rapport de sécurité copié dans le presse-papiers".into(),
        ));
    }

    fn set_tab(&mut self, tab: Tab, cx: &mut Context<Self>) {
        self.tab = tab;
        self.selected = None;
        cx.notify();
    }

    fn color(severity: Severity, cx: &App) -> Hsla {
        match severity {
            Severity::Critical | Severity::High => cx.theme().danger,
            Severity::Medium => cx.theme().yellow,
            Severity::Low | Severity::Info => cx.theme().muted_foreground,
        }
    }

    fn finding_row(&self, finding: &Finding, cx: &App) -> Row {
        let place = if finding.line == 0 {
            finding.path.display().to_string()
        } else {
            format!("{}:{}", finding.path.display(), finding.line)
        };
        let mut detail = vec![finding.advice.clone()];
        if !finding.snippet.is_empty() {
            detail.push(format!("→ {}", finding.snippet));
        }
        detail.push(format!(
            "Règle {} · {}",
            finding.rule,
            finding.category.label()
        ));
        Row {
            color: Self::color(finding.severity, cx),
            title: finding.title.clone(),
            note: format!("{} · {place}", finding.severity.label()),
            open: Some((
                self.dir.join(&finding.path),
                (finding.line.saturating_sub(1) as u32, 0),
            )),
            action: None,
            detail,
            url: None,
            key: Some(ignore::finding_key(finding)),
        }
    }

    /// Les lignes de l'onglet, avec la mention « ignoré » quand on les montre malgré tout.
    fn rows(&self, cx: &App) -> Vec<Row> {
        let mut rows = self.raw_rows(cx);
        for row in &mut rows {
            if row.key.as_ref().is_some_and(|k| self.ignored.contains(k)) {
                row.note = format!("ignoré · {}", row.note);
                row.color = cx.theme().muted_foreground;
            }
        }
        rows
    }

    fn raw_rows(&self, cx: &App) -> Vec<Row> {
        match self.tab {
            Tab::Vulnerabilities => self
                .vulnerabilities
                .iter()
                .flatten()
                .filter(|v| self.visible(&ignore::vulnerability_key(v)))
                .map(|v| {
                    let mut detail = vec![v.summary.clone()];
                    if let Some(score) = v.score {
                        detail.push(format!("Note CVSS {score:.1} — {}", v.severity.label()));
                    }
                    detail.push(match &v.fixed {
                        Some(fixed) => format!(
                            "Corrigée à partir de la version {fixed} (le projet utilise {}).",
                            v.dependency.version
                        ),
                        None => "Aucun correctif publié pour le moment.".to_owned(),
                    });
                    detail.push(format!(
                        "{} · déclarée dans {}",
                        v.aliases.join(", "),
                        v.dependency.source.display()
                    ));
                    Row {
                        color: Self::color(v.severity, cx),
                        title: format!("{} {} — {}", v.dependency.name, v.dependency.version, v.name()),
                        note: match &v.fixed {
                            Some(fixed) => format!("{} · corrigée en {fixed}", v.severity.label()),
                            None => format!("{} · sans correctif", v.severity.label()),
                        },
                        open: None,
                        action: None,
                        detail,
                        url: Some(v.url.clone()),
                        key: Some(ignore::vulnerability_key(v)),
                    }
                })
                .collect(),
            Tab::Dependencies => {
                let mut sorted: Vec<&Dependency> = self.dependencies.iter().collect();
                sorted.sort_by_key(|d| (!d.direct, d.dev, d.ecosystem, d.name.clone()));
                sorted
                    .into_iter()
                    .take(MAX_ROWS)
                    .map(|d| Row {
                        color: cx.theme().muted_foreground,
                        title: format!("{} {}", d.name, d.version),
                        note: format!(
                            "{} · {}{}",
                            d.ecosystem.label(),
                            if d.direct { "directe" } else { "indirecte" },
                            if d.dev { " · développement" } else { "" }
                        ),
                        open: Some((self.dir.join(&d.source), (0, 0))),
                        action: None,
                        detail: vec![format!("Lue dans {}", d.source.display())],
                        url: None,
                        key: None,
                    })
                    .collect()
            }
            Tab::Licenses => {
                let flagged: std::collections::BTreeMap<String, &Finding> = self
                    .findings
                    .iter()
                    .filter(|f| f.category == Category::License)
                    .filter_map(|f| Some((f.snippet.split(" — ").next()?.to_owned(), f)))
                    .collect();
                let mut rows: Vec<(Kind, &Dependency, Option<&String>)> = self
                    .dependencies
                    .iter()
                    .map(|d| {
                        let license = self.licenses.get(&licenses::key(d));
                        (license.map_or(Kind::Other, |l| licenses::classify(l)), d, license)
                    })
                    .collect();
                // Le plus contraignant d'abord, puis les licences lues avant celles qu'on ne sait pas lire.
                rows.sort_by(|a, b| {
                    (b.2.is_some(), b.0, &a.1.name).cmp(&(a.2.is_some(), a.0, &b.1.name))
                });
                rows.into_iter()
                    .filter(|(_, d, _)| {
                        flagged
                            .get(&format!("{} {}", d.name, d.version))
                            .is_none_or(|f| self.visible(&ignore::finding_key(f)))
                    })
                    .take(MAX_ROWS)
                    .map(|(kind, d, license)| {
                        let finding = flagged.get(&format!("{} {}", d.name, d.version));
                        let mut detail = vec![match license {
                            Some(license) => format!("Licence : {license} ({})", kind.label()),
                            None => "Licence non lue : Kiln lit celles de npm (verrou ou node_modules) et des crates (sources téléchargées par Cargo), pas celles de Go, Python ni Maven.".to_owned(),
                        }];
                        if let Some(finding) = finding {
                            detail.push(finding.advice.clone());
                        }
                        Row {
                            color: match kind {
                                Kind::Strong => cx.theme().yellow,
                                _ => cx.theme().muted_foreground,
                            },
                            title: format!("{} {}", d.name, d.version),
                            note: match license {
                                Some(license) => format!("{license} · {}", kind.label()),
                                None => "licence non lue".to_owned(),
                            },
                            open: Some((self.dir.join(&d.source), (0, 0))),
                            action: None,
                            detail,
                            url: None,
                            key: finding.map(|f| ignore::finding_key(f)),
                        }
                    })
                    .collect()
            }
            Tab::Updates => self
                .updates
                .iter()
                .flatten()
                .map(|u| {
                    let command = updates::command_in(&self.dir, u);
                    Row {
                        color: match u.bump {
                            updates::Bump::Major => cx.theme().yellow,
                            _ => cx.theme().muted_foreground,
                        },
                        title: format!("{} {} → {}", u.dependency.name, u.dependency.version, u.latest),
                        note: format!("{} · {}", u.dependency.ecosystem.label(), u.bump.label()),
                        open: Some((self.dir.join(&u.dependency.source), (0, 0))),
                        detail: vec![match &command {
                            Some(command) => format!("Commande : {}", command.label),
                            None => "Cette montée de version se fait à la main (version majeure d'une crate, ou Maven) : modifiez le fichier de déclaration.".to_owned(),
                        }],
                        action: command,
                        url: None,
                        key: None,
                    }
                })
                .collect(),
            Tab::Code => self
                .findings
                .iter()
                .filter(|f| is_code(f))
                .filter(|f| self.visible(&ignore::finding_key(f)))
                .map(|f| self.finding_row(f, cx))
                .collect(),
            Tab::Infrastructure => self
                .findings
                .iter()
                .filter(|f| !is_code(f) && f.category != Category::License)
                .filter(|f| self.visible(&ignore::finding_key(f)))
                .map(|f| self.finding_row(f, cx))
                .collect(),
            Tab::History => self
                .leaks
                .iter()
                .flatten()
                .filter(|l| self.visible(&ignore::finding_key(&l.finding)))
                .map(|leak| {
                    let mut row = self.finding_row(&leak.finding, cx);
                    row.note = format!(
                        "{} · {} · {}",
                        leak.finding.severity.label(),
                        leak.finding.path.display(),
                        leak.commit
                    );
                    row.detail.insert(
                        0,
                        format!(
                            "Ajouté le {} par le commit {} « {} ». Le secret reste lisible dans l'historique même une fois supprimé du code : révoquez-le, puis réécrivez l'historique (git filter-repo) si le dépôt a été partagé.",
                            leak.date, leak.commit, leak.subject
                        ),
                    );
                    // Le fichier a pu changer depuis : la ligne d'alors n'est plus celle d'aujourd'hui.
                    row.open = None;
                    row
                })
                .collect(),
        }
    }

    /// Les constats qui comptent : ceux qu'on n'a pas écartés.
    fn active_findings(&self, code: bool) -> usize {
        self.findings
            .iter()
            .filter(|f| f.category != Category::License)
            .filter(|f| is_code(f) == code)
            .filter(|f| !self.ignored.contains(&ignore::finding_key(f)))
            .count()
    }

    fn active_vulnerabilities(&self) -> Option<usize> {
        self.vulnerabilities.as_ref().map(|list| {
            list.iter()
                .filter(|v| !self.ignored.contains(&ignore::vulnerability_key(v)))
                .count()
        })
    }

    fn active_leaks(&self) -> Option<usize> {
        self.leaks.as_ref().map(|list| {
            list.iter()
                .filter(|l| !self.ignored.contains(&ignore::finding_key(&l.finding)))
                .count()
        })
    }

    fn count(&self, tab: Tab) -> Option<usize> {
        match tab {
            Tab::Vulnerabilities => self.active_vulnerabilities(),
            Tab::Dependencies => Some(self.dependencies.len()),
            Tab::Licenses => Some(
                self.findings
                    .iter()
                    .filter(|f| f.category == Category::License)
                    .filter(|f| !self.ignored.contains(&ignore::finding_key(f)))
                    .count(),
            ),
            Tab::Updates => self.updates.as_ref().map(Vec::len),
            Tab::Code => Some(self.active_findings(true)),
            Tab::Infrastructure => Some(self.active_findings(false)),
            Tab::History => self.active_leaks(),
        }
    }

    /// Une clé d'ignorés est montrée quand on ne l'a pas écartée, ou quand on a demandé à voir les écartées.
    fn visible(&self, key: &str) -> bool {
        self.show_ignored || !self.ignored.contains(key)
    }

    fn toggle_ignore(&mut self, key: String, cx: &mut Context<Self>) {
        if self.ignored.contains(&key) {
            self.ignored.remove(&key);
        } else {
            self.ignored.add(key);
        }
        if let Err(error) = self.ignored.save(&self.dir) {
            cx.emit(SecurityEvent::Notice(format!(
                "Impossible d'écrire {} : {error}",
                ignore::path(&self.dir).display()
            )));
        }
        self.selected = None;
        cx.emit(SecurityEvent::Changed);
        cx.notify();
    }

    /// Refait l'analyse locale après un enregistrement, si le projet a déjà été analysé.
    pub fn rescan(&mut self, cx: &mut Context<Self>) {
        if self.scanned && self.scanning.is_none() {
            self.scan(cx);
        }
    }

    /// Les constats d'un fichier, à souligner dans son éditeur : une ligne par constat (la première pour un constat
    /// qui vise le fichier entier). Les constats écartés, les licences (qui visent un verrou) et les simples
    /// informations n'y sont pas.
    pub fn marks(&self, path: &Path, text: &str) -> Vec<Diagnostic> {
        let Ok(relative) = path.strip_prefix(&self.dir) else {
            return Vec::new();
        };
        self.findings
            .iter()
            .filter(|f| {
                f.path == relative
                    && f.category != Category::License
                    && f.severity != Severity::Info
            })
            .filter(|f| !self.ignored.contains(&ignore::finding_key(f)))
            .map(|f| {
                let line = f.line.saturating_sub(1);
                let width = text.lines().nth(line).map_or(0, |l| l.chars().count());
                Diagnostic {
                    range: Range::new(
                        Position::new(line as u32, 0),
                        Position::new(line as u32, width as u32),
                    ),
                    severity: Some(match f.severity {
                        Severity::Critical | Severity::High => DiagnosticSeverity::ERROR,
                        Severity::Medium => DiagnosticSeverity::WARNING,
                        _ => DiagnosticSeverity::INFORMATION,
                    }),
                    code: Some(NumberOrString::String(f.rule.to_owned())),
                    source: Some("Kiln sécurité".to_owned()),
                    message: format!("{}\n{}", f.title, f.advice),
                    ..Diagnostic::default()
                }
            })
            .collect()
    }

    fn export_sbom(&mut self, cx: &mut Context<Self>) {
        let name = self
            .dir
            .file_name()
            .map_or_else(|| "projet".to_owned(), |n| n.to_string_lossy().into_owned());
        let text = sbom::cyclonedx(&name, &self.dependencies, &self.licenses, &sbom::now());
        let file = self.dir.join("sbom.cdx.json");
        let message = match std::fs::write(&file, text) {
            Ok(()) => format!(
                "SBOM CycloneDX écrit dans sbom.cdx.json ({} composants)",
                self.dependencies.len()
            ),
            Err(error) => format!("Impossible d'écrire sbom.cdx.json : {error}"),
        };
        cx.emit(SecurityEvent::Notice(message));
    }

    /// Écrit `kiln-security.sarif` à la racine : les constats du code et de l'infrastructure, et les failles déjà
    /// cherchées, sans ceux que l'équipe a écartés.
    fn export_sarif(&mut self, cx: &mut Context<Self>) {
        let vulnerabilities: Vec<Vulnerability> = self
            .vulnerabilities
            .iter()
            .flatten()
            .filter(|v| !self.ignored.contains(&ignore::vulnerability_key(v)))
            .cloned()
            .collect();
        let findings: Vec<Finding> = self
            .findings
            .iter()
            .filter(|f| !self.ignored.contains(&ignore::finding_key(f)))
            .cloned()
            .collect();
        let text = sarif::sarif(&findings, &vulnerabilities);
        let message = match std::fs::write(self.dir.join("kiln-security.sarif"), text) {
            Ok(()) => format!(
                "SARIF écrit dans kiln-security.sarif ({} constats, {} failles)",
                findings.len(),
                vulnerabilities.len()
            ),
            Err(error) => format!("Impossible d'écrire kiln-security.sarif : {error}"),
        };
        cx.emit(SecurityEvent::Notice(message));
    }

    fn scan_history(&mut self, cx: &mut Context<Self>) {
        let dir = self.dir.clone();
        let work = cx.background_spawn(async move { history::scan(&dir, 1_000) });
        self.error = None;
        self.tab = Tab::History;
        self.selected = None;
        self.reading_history = Some(cx.spawn(async move |this, cx| {
            let result = work.await;
            this.update(cx, |this, cx| {
                this.reading_history = None;
                match result {
                    Ok(found) => this.leaks = Some(found),
                    Err(error) => this.error = Some(error.into()),
                }
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    /// Ce que dit l'onglet quand il n'a rien à lister : l'icône, le constat et ce qu'on peut faire.
    fn empty_message(&self) -> (&'static str, &'static str, &'static str) {
        match (self.tab, self.scanned) {
            (_, false) => (
                "refresh-cw",
                "Analyse en cours…",
                "Les dépendances et le code sont lus sur le disque.",
            ),
            (Tab::Vulnerabilities, _) if self.vulnerabilities.is_none() => (
                "shield-x",
                "Failles pas encore cherchées",
                "« Chercher les failles » envoie à api.osv.dev le nom, l'écosystème et la version de chaque dépendance, rien d'autre.",
            ),
            (Tab::Vulnerabilities, _) => (
                "shield-check",
                "Aucune faille connue",
                "Aucune dépendance n'a d'avis de sécurité publié.",
            ),
            (Tab::Updates, _) if self.updates.is_none() => (
                "circle-arrow-up",
                "Mises à jour pas encore cherchées",
                "« Mises à jour » demande aux registres (crates.io, npm, PyPI, proxy Go, Maven Central) la dernière version de chaque dépendance directe.",
            ),
            (Tab::Updates, _) => (
                "circle-check",
                "Tout est à jour",
                "Toutes les dépendances directes sont à leur dernière version.",
            ),
            (Tab::Licenses, _) => (
                "file-text",
                "Aucune licence à lire",
                "Aucune dépendance dont lire la licence.",
            ),
            (Tab::Dependencies, _) => (
                "package",
                "Aucune dépendance trouvée",
                "Cargo, npm, Yarn, Go, Python et Maven sont lus.",
            ),
            (Tab::History, _) if self.leaks.is_none() => (
                "clock-arrow-left",
                "Historique pas encore analysé",
                "« Historique Git » relit les lignes ajoutées de chaque commit pour y chercher des secrets. Tout reste en local, rien n'est envoyé.",
            ),
            (Tab::History, _) => (
                "shield-check",
                "Aucun secret dans l'historique",
                "Les 1 000 derniers commits ont été relus.",
            ),
            (Tab::Code, _) => (
                "shield-check",
                "Rien à signaler dans le code",
                "Aucun secret ni motif risqué n'a été trouvé.",
            ),
            (Tab::Infrastructure, _) => (
                "shield-check",
                "Rien à signaler",
                "Aucun Dockerfile, fichier compose ou workflow à signaler.",
            ),
        }
    }
}

impl Render for Security {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let busy = self.scanning.is_some()
            || self.looking.is_some()
            || self.checking.is_some()
            || self.reading_history.is_some();
        let critical = self
            .vulnerabilities
            .iter()
            .flatten()
            .filter(|v| {
                v.severity <= Severity::High
                    && !self.ignored.contains(&ignore::vulnerability_key(v))
            })
            .count()
            + self
                .findings
                .iter()
                .filter(|f| {
                    f.severity <= Severity::High && !self.ignored.contains(&ignore::finding_key(f))
                })
                .count();
        let summary = if busy {
            "Analyse…".to_owned()
        } else {
            format!(
                "{} dépendance(s) · {} faille(s) · {} mise(s) à jour · {} constat(s)",
                self.dependencies.len(),
                self.active_vulnerabilities().unwrap_or(0),
                self.updates.as_ref().map_or(0, Vec::len),
                self.findings
                    .iter()
                    .filter(|f| !self.ignored.contains(&ignore::finding_key(f)))
                    .count()
            )
        };
        let toolbar = h_flex()
            .flex_shrink_0()
            .px_2()
            .py_1()
            .gap_1()
            .border_b_1()
            .border_color(cx.theme().border)
            .child(
                Button::new("sec-scan")
                    .icon(icon("refresh-cw"))
                    .label("Analyser")
                    .xsmall()
                    .ghost()
                    .tooltip("Relit les dépendances et réaudite le code (sur le disque, sans réseau)")
                    .disabled(self.scanning.is_some())
                    .on_click(cx.listener(|this, _, _, cx| this.scan(cx))),
            )
            .child(
                Button::new("sec-vulns")
                    .icon(icon("shield-x"))
                    .label("Chercher les failles")
                    .xsmall()
                    .ghost()
                    .tooltip("Interroge api.osv.dev : envoie le nom, l'écosystème et la version de chaque dépendance")
                    .disabled(self.looking.is_some() || self.dependencies.is_empty())
                    .on_click(cx.listener(|this, _, _, cx| this.look_for_vulnerabilities(cx))),
            )
            .child(
                Button::new("sec-updates")
                    .icon(icon("circle-arrow-up"))
                    .label("Mises à jour")
                    .xsmall()
                    .ghost()
                    .tooltip("Interroge les registres de paquets : envoie le nom de chaque dépendance directe")
                    .disabled(self.checking.is_some() || self.dependencies.is_empty())
                    .on_click(cx.listener(|this, _, _, cx| this.check_updates(cx))),
            )
            .child(
                Button::new("sec-report")
                    .icon(icon("copy"))
                    .label("Copier le rapport")
                    .xsmall()
                    .ghost()
                    .disabled(!self.scanned)
                    .on_click(cx.listener(|this, _, _, cx| this.copy_report(cx))),
            )
            .child(
                Button::new("sec-sbom")
                    .icon(icon("file-braces"))
                    .label("Exporter le SBOM")
                    .xsmall()
                    .ghost()
                    .tooltip("Écrit sbom.cdx.json (CycloneDX 1.5) à la racine du projet")
                    .disabled(self.dependencies.is_empty())
                    .on_click(cx.listener(|this, _, _, cx| this.export_sbom(cx))),
            )
            .child(
                Button::new("sec-sarif")
                    .icon(icon("file-braces"))
                    .label("SARIF")
                    .xsmall()
                    .ghost()
                    .tooltip("Écrit kiln-security.sarif (SARIF 2.1.0, lu par GitHub Code Scanning et GitLab) ; en CI : kiln-audit --format sarif")
                    .disabled(!self.scanned)
                    .on_click(cx.listener(|this, _, _, cx| this.export_sarif(cx))),
            )
            .child(
                Button::new("sec-history")
                    .icon(icon("clock-arrow-left"))
                    .label("Historique Git")
                    .xsmall()
                    .ghost()
                    .tooltip("Cherche des secrets dans les anciens commits (en local, rien n'est envoyé)")
                    .disabled(self.reading_history.is_some())
                    .on_click(cx.listener(|this, _, _, cx| this.scan_history(cx))),
            )
            .when(!self.ignored.is_empty(), |d| {
                d.child(
                    Button::new("sec-show-ignored")
                        .icon(icon("eye-off"))
                        .label(format!("Ignorés ({})", self.ignored.len()))
                        .xsmall()
                        .ghost()
                        .selected(self.show_ignored)
                        .tooltip("Montrer ou cacher les constats écartés (.kiln/security-ignore.json)")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.show_ignored = !this.show_ignored;
                            this.selected = None;
                            cx.notify();
                        })),
                )
            })
            .child(div().flex_1())
            .when(critical > 0 && !busy, |d| {
                d.child(div().size(px(8.)).rounded_full().bg(cx.theme().danger))
            })
            .child(div().text_xs().child(summary));

        let tabs = h_flex()
            .flex_shrink_0()
            .px_2()
            .border_b_1()
            .border_color(cx.theme().border)
            .children(
                [
                    (Tab::Vulnerabilities, "Failles"),
                    (Tab::Dependencies, "Dépendances"),
                    (Tab::Licenses, "Licences"),
                    (Tab::Updates, "Mises à jour"),
                    (Tab::Code, "Code et secrets"),
                    (Tab::Infrastructure, "Docker et CI"),
                    (Tab::History, "Historique Git"),
                ]
                .into_iter()
                .enumerate()
                .map(|(ix, (tab, label))| {
                    let text = match self.count(tab) {
                        Some(n) => format!("{label} ({n})"),
                        None => label.to_owned(),
                    };
                    crate::widgets::section_tab(("sec-tab", ix), text, self.tab == tab, cx)
                        .on_click(cx.listener(move |this, _, _, cx| this.set_tab(tab, cx)))
                }),
            );

        let rows = self.rows(cx);
        let truncated = self.tab == Tab::Dependencies && self.dependencies.len() > MAX_ROWS;
        let detail = self.selected.and_then(|ix| rows.get(ix)).map(|row| {
            (
                row.title.clone(),
                row.detail.clone(),
                row.url.clone(),
                row.action.clone(),
                row.key
                    .clone()
                    .map(|key| (self.ignored.contains(&key), key)),
            )
        });
        let list = if rows.is_empty() {
            v_flex()
                .id("sec-list")
                .flex_1()
                .h_full()
                .p_3()
                .text_color(cx.theme().muted_foreground)
                .child(match &self.error {
                    Some(error) => div().p_3().child(error.clone()).into_any_element(),
                    None => {
                        let (glyph, title, hint) = self.empty_message();
                        crate::widgets::empty_state(glyph, title, hint, cx).into_any_element()
                    }
                })
                .into_any_element()
        } else {
            v_flex()
                .id("sec-list")
                .flex_1()
                .min_w_0()
                .h_full()
                .overflow_y_scroll()
                .p_1()
                .children(rows.iter().enumerate().map(|(ix, row)| {
                    let open = row.open.clone();
                    h_flex()
                        .id(("sec-row", ix))
                        .h(px(26.))
                        .flex_shrink_0()
                        .px_2()
                        .gap_2()
                        .rounded_md()
                        .hover(|d| d.bg(cx.theme().accent))
                        .when(self.selected == Some(ix), |d| d.bg(cx.theme().list_active))
                        .child(
                            div()
                                .size(px(8.))
                                .flex_shrink_0()
                                .rounded_full()
                                .bg(row.color),
                        )
                        .child(div().flex_1().min_w_0().truncate().child(row.title.clone()))
                        .child(
                            div()
                                .flex_shrink_0()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child(row.note.clone()),
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.selected = Some(ix);
                            if let Some((path, at)) = open.clone()
                                && path.is_file()
                            {
                                cx.emit(SecurityEvent::Open(path, at));
                            }
                            cx.notify();
                        }))
                }))
                .when(truncated, |d| {
                    d.child(
                        div()
                            .p_2()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(format!(
                                "… {} autres dépendances (toutes figurent dans le rapport)",
                                self.dependencies.len() - MAX_ROWS
                            )),
                    )
                })
                .into_any_element()
        };

        let side = detail.map(|(title, lines, url, action, key)| {
            v_flex()
                .id("sec-detail")
                .w(px(380.))
                .h_full()
                .flex_shrink_0()
                .overflow_y_scroll()
                .gap_2()
                .p_3()
                .border_l_1()
                .border_color(cx.theme().border)
                .child(div().font_weight(FontWeight::SEMIBOLD).child(title))
                .children(lines.into_iter().map(|line| div().child(line)))
                .child(
                    h_flex()
                        .gap_1()
                        .when_some(url, |d, url| {
                            d.child(
                                Button::new("sec-open-url")
                                    .icon(icon("external-link"))
                                    .label("Ouvrir la fiche")
                                    .xsmall()
                                    .on_click(cx.listener(move |_, _, _, cx| cx.open_url(&url))),
                            )
                        })
                        .when_some(key, |d, (ignored, key)| {
                            d.child(
                                Button::new("sec-ignore")
                                    .icon(icon(if ignored { "eye" } else { "eye-off" }))
                                    .label(if ignored { "Ne plus ignorer" } else { "Ignorer" })
                                    .xsmall()
                                    .tooltip("Écarte ce constat (faux positif ou risque accepté) : la liste est dans .kiln/security-ignore.json, à versionner")
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.toggle_ignore(key.clone(), cx)
                                    })),
                            )
                        })
                        .when_some(action, |d, action| {
                            d.child(
                                Button::new("sec-update")
                                    .icon(icon("circle-arrow-up"))
                                    .label("Mettre à jour")
                                    .xsmall()
                                    .on_click(cx.listener(move |_, _, _, cx| {
                                        cx.emit(SecurityEvent::Run(action.clone()))
                                    })),
                            )
                        }),
                )
        });

        v_flex()
            .size_full()
            .text_sm()
            .child(toolbar)
            .child(tabs)
            .child(h_flex().flex_1().min_h_0().child(list).children(side))
    }
}

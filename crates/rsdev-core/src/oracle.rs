//! Un serveur Oracle : lecture dans une transaction en lecture seule, écriture sur demande.
//!
//! Le pilote a besoin du client Oracle (Instant Client) : Kiln le cherche dans
//! `~/Library/Application Support/RSDev/instantclient`, par un lien dans `~/lib` que l'installation pose.
//! Chaque requête ouvre sa connexion. Les guillemets doubles servent d'identifiants, comme pour les autres bases.

use std::{fmt, time::Duration};

use ::oracle::Connection;

use crate::database::{Grid, MAX_ROWS, Table, first_word, quote, split};

const MAX_CELL: usize = 2000;
/// Les seules instructions de lecture.
const READS: [&str; 2] = ["select", "with"];

/// Une adresse `oracle://utilisateur:mot-de-passe@hôte:1521/service`. Elle ne s'affiche jamais avec son mot de passe.
#[derive(Clone, PartialEq, Eq)]
pub struct Url {
    user: String,
    password: String,
    host: String,
    port: u16,
    service: String,
}

impl fmt::Debug for Url {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "Url({})", self.label())
    }
}

impl Url {
    pub fn parse(text: &str) -> Option<Self> {
        let rest = text.trim().strip_prefix("oracle://")?;
        let rest = rest.split(['?', ';']).next()?;
        let (credentials, place) = rest.rsplit_once('@').unwrap_or(("", rest));
        let (user, password) = credentials.split_once(':').unwrap_or((credentials, ""));
        let (hostport, service) = place.split_once('/').unwrap_or((place, ""));
        let (host, port) = match hostport.rsplit_once(':') {
            Some((host, port)) => (host, port.parse().ok()?),
            None => (hostport, 1521),
        };
        if host.is_empty() || service.is_empty() {
            return None;
        }
        Some(Self {
            user: decode(user),
            password: decode(password),
            host: host.to_owned(),
            port,
            service: decode(service),
        })
    }

    /// `utilisateur@serveur:port/service`, sans le mot de passe.
    pub fn label(&self) -> String {
        let user = if self.user.is_empty() {
            String::new()
        } else {
            format!("{}@", self.user)
        };
        format!("{user}{}:{}/{}", self.host, self.port, self.service)
    }

    fn connect(&self) -> Result<Connection, String> {
        load_client();
        let address = format!(
            "//{}:{}/{}?connect_timeout=5",
            self.host, self.port, self.service
        );
        let connection =
            Connection::connect(&self.user, &self.password, address).map_err(|e| describe(&e))?;
        connection
            .set_call_timeout(Some(Duration::from_secs(15)))
            .ok();
        Ok(connection)
    }

    pub fn query(&self, sql: &str) -> Result<Grid, String> {
        let sql = sql.trim().trim_end_matches(';').trim_end();
        if !READS.contains(&first_word(sql).as_str()) {
            return Err(format!(
                "Lecture seule : {}",
                READS.join(", ").to_uppercase()
            ));
        }
        if split(sql).len() > 1 {
            return Err("Une seule instruction à la fois en lecture".into());
        }
        // Une table créée à l'instant est plus récente que la transaction (ORA-01466) : une seconde plus tard, elle se lit.
        let mut result = self.read_once(sql);
        if result.as_ref().is_err_and(|e| e.contains("ORA-01466")) {
            std::thread::sleep(Duration::from_millis(1500));
            result = self.read_once(sql);
        }
        result
    }

    fn read_once(&self, sql: &str) -> Result<Grid, String> {
        let connection = self.connect()?;
        // Même un `WITH … ` qui voudrait écrire serait refusé par le serveur.
        connection
            .execute("SET TRANSACTION READ ONLY", &[])
            .map_err(|e| describe(&e))?;
        let result = read(&connection, sql);
        connection.rollback().ok();
        result
    }

    /// Écrit : les instructions forment une transaction, validée si toutes réussissent.
    /// Oracle valide de lui-même une instruction de définition (`CREATE`, `DROP`…) : elle n'est pas annulable.
    pub fn execute(&self, sql: &str) -> Result<String, String> {
        let connection = self.connect()?;
        let mut changes = 0;
        for statement in split(sql) {
            let statement = statement.trim().trim_end_matches(';').trim_end();
            match connection.execute(statement, &[]) {
                Ok(done) => changes += done.row_count().unwrap_or(0),
                Err(error) => {
                    connection.rollback().ok();
                    return Err(describe(&error));
                }
            }
        }
        connection.commit().map_err(|e| describe(&e))?;
        Ok(crate::database::describe_changes(changes))
    }

    pub fn tables(&self) -> Result<Vec<Table>, String> {
        let grid = self.query("SELECT table_name FROM user_tables ORDER BY table_name")?;
        Ok(grid
            .rows
            .into_iter()
            .filter_map(|row| row.into_iter().next())
            .map(|name| {
                let ident = quote(&name);
                Table {
                    select: format!(
                        "SELECT * FROM {ident} FETCH FIRST {} ROWS ONLY",
                        MAX_ROWS + 1
                    ),
                    ident,
                    escape_backslash: false,
                    national: false,
                    name,
                }
            })
            .collect())
    }

    pub fn primary_key(&self, table: &Table) -> Result<Vec<String>, String> {
        let sql = format!(
            "SELECT k.column_name FROM user_constraints c \
             JOIN user_cons_columns k ON k.constraint_name = c.constraint_name \
             WHERE c.constraint_type = 'P' AND c.table_name = '{}' ORDER BY k.position",
            table.name.replace('\'', "''")
        );
        Ok(self
            .query(&sql)?
            .rows
            .into_iter()
            .filter_map(|row| row.into_iter().next())
            .collect())
    }
}

/// Le dossier où l'installation met l'Instant Client.
pub fn client_dir() -> Option<std::path::PathBuf> {
    let dir = crate::platform::data_dir()?.join("instantclient");
    let library = if cfg!(windows) {
        "oci.dll"
    } else if cfg!(target_os = "macos") {
        "libclntsh.dylib"
    } else {
        "libclntsh.so"
    };
    dir.join(library).exists().then_some(dir)
}

/// Charge le client Oracle depuis son dossier, une fois : le lien de `~/lib` n'est pas cherché par tous les processus.
fn load_client() {
    // Un client installé pendant que Kiln tourne est pris à la connexion suivante.
    static LOADED: std::sync::Mutex<bool> = std::sync::Mutex::new(false);
    let mut loaded = LOADED.lock().unwrap_or_else(|e| e.into_inner());
    if !*loaded
        && let Some(dir) = client_dir()
        && let Ok(params) = ::oracle::InitParams::new().oracle_client_lib_dir(dir)
    {
        params.init().ok();
        *loaded = true;
    }
}

fn read(connection: &Connection, sql: &str) -> Result<Grid, String> {
    let rows = connection.query(sql, &[]).map_err(|e| describe(&e))?;
    let columns: Vec<String> = rows
        .column_info()
        .iter()
        .map(|c| c.name().to_owned())
        .collect();
    let mut grid = Grid {
        columns,
        ..Grid::default()
    };
    for row in rows {
        let row = row.map_err(|e| describe(&e))?;
        if grid.rows.len() == MAX_ROWS {
            grid.truncated = true;
            break;
        }
        grid.rows.push(
            (0..grid.columns.len())
                .map(|i| match row.get::<_, Option<String>>(i) {
                    Ok(Some(text)) => text.chars().take(MAX_CELL).collect(),
                    Ok(None) => "NULL".into(),
                    // Un binaire (BLOB, RAW) ne se montre pas en texte.
                    Err(_) => "<binaire>".into(),
                })
                .collect(),
        );
    }
    Ok(grid)
}

/// Un message d'erreur lisible, avec la marche à suivre quand le client Oracle manque.
fn describe(error: &::oracle::Error) -> String {
    let text = error.to_string();
    if text.contains("DPI-1047") || text.contains("DPI-1050") {
        return "Le client Oracle (Instant Client) est introuvable : installez-le dans \
                ~/Library/Application Support/RSDev/instantclient et liez libclntsh.dylib dans ~/lib ({})"
            .replace("{}", text.lines().next().unwrap_or_default());
    }
    text
}

fn decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let hex = |b: u8| char::from(b).to_digit(16);
        match (
            bytes[i],
            bytes.get(i + 1).and_then(|b| hex(*b)),
            bytes.get(i + 2).and_then(|b| hex(*b)),
        ) {
            (b'%', Some(high), Some(low)) => {
                out.push((high * 16 + low) as u8);
                i += 3;
            }
            (byte, ..) => {
                out.push(byte);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn urls_are_recognised_and_never_show_their_password() {
        let url = Url::parse("oracle://ada:s%40cret@db.local:1522/FREEPDB1").unwrap();
        assert_eq!(url.label(), "ada@db.local:1522/FREEPDB1");
        assert_eq!(url.password, "s@cret");
        assert!(!format!("{url:?}").contains("cret"));
        assert_eq!(Url::parse("oracle://u:p@h/S").unwrap().port, 1521);
        assert!(Url::parse("oracle://u:p@h").is_none());
        assert!(Url::parse("postgres://u@h/d").is_none());
    }

    #[test]
    fn writes_are_refused_on_the_read_path() {
        let url = Url::parse("oracle://u:p@127.0.0.1:1/S").unwrap();
        assert!(
            url.query("DELETE FROM t")
                .unwrap_err()
                .contains("Lecture seule")
        );
        assert!(url.query("SELECT 1 FROM dual; SELECT 2 FROM dual").is_err());
    }

    /// Contre un vrai serveur : `RSDEV_TEST_ORACLE=oracle://utilisateur:mot-de-passe@hôte:port/service`.
    #[test]
    fn oracle_reads_and_writes_when_a_server_is_given() {
        let Ok(address) = std::env::var("RSDEV_TEST_ORACLE") else {
            return;
        };
        let url = Url::parse(&address).expect("adresse Oracle");
        url.execute(
            "CREATE TABLE kiln_essai (id NUMBER PRIMARY KEY, nom VARCHAR2(40), age NUMBER)",
        )
        .unwrap();
        let outcome = (|| -> Result<(), String> {
            let tables = url.tables()?;
            let table = tables
                .iter()
                .find(|t| t.name == "KILN_ESSAI")
                .ok_or("table absente")?;
            assert_eq!(url.primary_key(table)?, ["ID"]);
            url.execute("INSERT INTO kiln_essai VALUES (1, 'Ada', 36); INSERT INTO kiln_essai VALUES (2, 'Alan', 41)")?;
            let grid = url.query(&table.select)?;
            assert_eq!(grid.columns, ["ID", "NOM", "AGE"]);
            assert_eq!(grid.rows, [["1", "Ada", "36"], ["2", "Alan", "41"]]);
            // Tout ou rien : la seconde instruction échoue, la première est annulée.
            assert!(
                url.execute("INSERT INTO kiln_essai VALUES (3, 'Grace', 85); INSERT INTO kiln_essai VALUES (3, 'Doublon', 1)")
                    .is_err()
            );
            assert_eq!(
                url.query("SELECT COUNT(*) FROM kiln_essai")?.rows[0][0],
                "2"
            );
            assert_eq!(
                url.execute("UPDATE kiln_essai SET age = 42 WHERE id = 2")?,
                "Exécuté, 1 ligne modifiée"
            );
            url.execute("UPDATE kiln_essai SET nom = NULL WHERE id = 1")?;
            let grid = url.query("SELECT nom, age FROM kiln_essai ORDER BY id")?;
            assert_eq!(grid.rows, [["NULL", "36"], ["Alan", "42"]]);
            // La lecture seule refuse d'écrire, même par un WITH.
            assert!(url.query("DELETE FROM kiln_essai").is_err());
            url.execute("DELETE FROM kiln_essai WHERE id = 1")?;
            Ok(())
        })();
        url.execute("DROP TABLE kiln_essai").ok();
        outcome.unwrap();
    }
}

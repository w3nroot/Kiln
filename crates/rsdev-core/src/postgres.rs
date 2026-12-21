//! Lire un serveur PostgreSQL, sans jamais l'écrire.
//!
//! Chaque requête ouvre sa connexion, dans une transaction en lecture seule qui n'est jamais validée.
//! Le serveur lui-même refuse qu'une préparation contienne deux instructions.

use std::{fmt, str::FromStr as _, time::Duration};

use ::postgres::{Client, Config, NoTls, SimpleQueryMessage, config::Host, config::SslMode};

use crate::database::{Grid, MAX_ROWS, Table};

const MAX_CELL: usize = 2000;
/// Les seules instructions acceptées : `COPY … TO PROGRAM`, par exemple, passe la lecture seule.
const READS: [&str; 6] = ["select", "with", "values", "table", "show", "explain"];

/// Une adresse `postgres://`. Elle peut porter un mot de passe : elle ne s'affiche jamais.
#[derive(Clone, PartialEq, Eq)]
pub struct Url(String);

impl fmt::Debug for Url {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "Url({})", self.label())
    }
}

impl Url {
    pub fn parse(text: &str) -> Option<Self> {
        let text = text.trim();
        if !text.starts_with("postgres://") && !text.starts_with("postgresql://") {
            return None;
        }
        // Des outils ajoutent leurs propres paramètres (`schema=…`) : la bibliothèque les refuserait.
        let url = match text.split_once('?') {
            None => text.to_owned(),
            Some((base, query)) => {
                let kept: Vec<&str> = query
                    .split('&')
                    .filter(|p| {
                        ["sslmode=", "host=", "port=", "connect_timeout="]
                            .iter()
                            .any(|k| p.starts_with(k))
                    })
                    .collect();
                match kept.is_empty() {
                    true => base.to_owned(),
                    false => format!("{base}?{}", kept.join("&")),
                }
            }
        };
        Config::from_str(&url).is_ok().then_some(Self(url))
    }

    /// `utilisateur@serveur:port/base`, sans le mot de passe.
    pub fn label(&self) -> String {
        let Ok(config) = Config::from_str(&self.0) else {
            return "adresse illisible".into();
        };
        let host = match config.get_hosts().first() {
            Some(Host::Tcp(host)) => host.clone(),
            #[cfg(unix)]
            Some(Host::Unix(path)) => path.display().to_string(),
            None => "localhost".into(),
        };
        let port = config.get_ports().first().copied().unwrap_or(5432);
        let user = config
            .get_user()
            .map(|u| format!("{u}@"))
            .unwrap_or_default();
        let base = config.get_dbname().unwrap_or_default();
        format!("{user}{host}:{port}/{base}")
    }

    fn connect(&self) -> Result<Client, String> {
        let mut config = Config::from_str(&self.0).map_err(|e| describe(&e))?;
        config.connect_timeout(Duration::from_secs(5));
        let local = config.get_hosts().iter().all(|host| match host {
            Host::Tcp(host) => matches!(host.as_str(), "localhost" | "127.0.0.1" | "::1"),
            #[cfg(unix)]
            Host::Unix(_) => true,
        });
        // Hors du poste, le chiffrement est exigé et le certificat vérifié.
        if local {
            config.ssl_mode(SslMode::Disable);
            return config.connect(NoTls).map_err(|e| describe(&e));
        }
        config.ssl_mode(SslMode::Require);
        let connector = native_tls::TlsConnector::new().map_err(|e| e.to_string())?;
        config
            .connect(postgres_native_tls::MakeTlsConnector::new(connector))
            .map_err(|e| describe(&e))
    }

    fn session(&self) -> Result<Client, String> {
        let mut client = self.connect()?;
        client
            .batch_execute("SET statement_timeout = 15000; BEGIN READ ONLY")
            .map_err(|e| describe(&e))?;
        Ok(client)
    }

    pub fn query(&self, sql: &str) -> Result<Grid, String> {
        let sql = sql.trim().trim_end_matches(';').trim_end();
        // Commentaires, tabulations et parenthèses de tête compris.
        let first = crate::database::first_word(sql);
        if !READS.contains(&first.as_str()) {
            return Err(format!(
                "Lecture seule : {}",
                READS.join(", ").to_uppercase()
            ));
        }
        let mut client = self.session()?;
        // Une seule instruction, sinon le serveur refuse ici.
        let statement = client.prepare(sql).map_err(|e| describe(&e))?;
        let columns = statement
            .columns()
            .iter()
            .map(|c| c.name().to_owned())
            .collect();
        // Un curseur ne rapporte que les lignes montrées, quelle que soit la taille du résultat.
        let cursor = !matches!(first.as_str(), "show" | "explain");
        let messages = if cursor {
            client
                .simple_query(&format!("DECLARE rsdev NO SCROLL CURSOR FOR {sql}"))
                .and_then(|_| client.simple_query(&format!("FETCH {} FROM rsdev", MAX_ROWS + 1)))
        } else {
            client.simple_query(sql)
        }
        .map_err(|e| describe(&e))?;
        let mut grid = Grid {
            columns,
            ..Grid::default()
        };
        for message in messages {
            let SimpleQueryMessage::Row(row) = message else {
                continue;
            };
            if grid.rows.len() == MAX_ROWS {
                grid.truncated = true;
                break;
            }
            let cells = (0..row.len()).map(|i| {
                let text = row.get(i).unwrap_or("NULL");
                text.chars().take(MAX_CELL).collect()
            });
            grid.rows.push(cells.collect());
        }
        Ok(grid)
    }

    /// Écrit : les instructions forment une seule transaction, validée si toutes réussissent.
    pub fn execute(&self, sql: &str) -> Result<String, String> {
        let mut client = self.connect()?;
        client
            .batch_execute("SET statement_timeout = 15000; BEGIN")
            .map_err(|e| describe(&e))?;
        let messages = match client.simple_query(sql) {
            Ok(messages) => messages,
            Err(error) => {
                client.batch_execute("ROLLBACK").ok();
                return Err(describe(&error));
            }
        };
        client.batch_execute("COMMIT").map_err(|e| describe(&e))?;
        let changes = messages
            .iter()
            .map(|m| match m {
                SimpleQueryMessage::CommandComplete(n) => *n,
                _ => 0,
            })
            .sum();
        Ok(crate::database::describe_changes(changes))
    }

    pub fn tables(&self) -> Result<Vec<Table>, String> {
        let grid = self.query(
            "SELECT table_schema, table_name FROM information_schema.tables \
             WHERE table_schema NOT IN ('pg_catalog', 'information_schema') ORDER BY 1, 2",
        )?;
        let quote = |name: &str| format!("\"{}\"", name.replace('"', "\"\""));
        Ok(grid
            .rows
            .iter()
            .filter_map(|row| {
                let (schema, name) = (row.first()?, row.get(1)?);
                Some(Table {
                    ident: format!("{}.{}", quote(schema), quote(name)),
                    escape_backslash: false,
                    national: false,
                    name: match schema.as_str() {
                        "public" => name.clone(),
                        _ => format!("{schema}.{name}"),
                    },
                    select: format!(
                        "SELECT * FROM {}.{} LIMIT {}",
                        quote(schema),
                        quote(name),
                        MAX_ROWS + 1
                    ),
                })
            })
            .collect())
    }
}

fn describe(error: &::postgres::Error) -> String {
    match error.as_db_error() {
        Some(db) => db.message().to_owned(),
        None => match std::error::Error::source(error) {
            Some(source) => format!("{error} : {source}"),
            None => error.to_string(),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{net::TcpListener, path::PathBuf, process::Command};

    /// Un serveur jetable, arrêté à la fin du test.
    struct Cluster {
        data: PathBuf,
        _dir: tempfile::TempDir,
        url: Url,
    }

    impl Drop for Cluster {
        fn drop(&mut self) {
            Command::new("pg_ctl")
                .args(["stop", "-m", "immediate", "-D"])
                .arg(&self.data)
                .output()
                .ok();
        }
    }

    fn cluster() -> Option<Cluster> {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("data");
        let init = Command::new("initdb")
            .env("LC_ALL", "C")
            .args([
                "-U",
                "essai",
                "--auth=trust",
                "--encoding=UTF8",
                "--locale=C",
                "-D",
            ])
            .arg(&data)
            .output()
            .ok()?;
        assert!(init.status.success());
        let port = TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let options = format!("-p {port} -h 127.0.0.1 -c unix_socket_directories=''");
        let start = Command::new("pg_ctl")
            .env("LC_ALL", "C")
            .args(["start", "-w", "-o", &options, "-D"])
            .arg(&data)
            .arg("-l")
            .arg(dir.path().join("journal"))
            .status()
            .unwrap();
        assert!(start.success());
        let url = Url::parse(&format!("postgres://essai@127.0.0.1:{port}/postgres")).unwrap();
        Some(Cluster {
            data,
            _dir: dir,
            url,
        })
    }

    #[test]
    fn a_server_is_read_and_never_written() {
        // Sans serveur installé sur le poste, rien à essayer.
        let Some(cluster) = cluster() else { return };
        let url = &cluster.url;
        url.connect()
            .unwrap()
            .batch_execute(
                "CREATE TABLE \"A b\"(n int, t text); INSERT INTO \"A b\" VALUES (1, NULL); \
                 CREATE TABLE grande AS SELECT generate_series(1, 2000) AS n;",
            )
            .unwrap();
        let tables = url.tables().unwrap();
        assert_eq!(tables[0].name, "A b");
        let grid = url.query(&tables[0].select).unwrap();
        assert_eq!(
            (grid.columns, grid.rows),
            (
                vec!["n".into(), "t".into()],
                vec![vec!["1".to_owned(), "NULL".to_owned(),]]
            )
        );
        let big = url.query("select * from grande;").unwrap();
        assert!(big.truncated && big.rows.len() == MAX_ROWS);
        assert_eq!(
            url.query("show transaction_read_only").unwrap().rows[0][0],
            "on"
        );

        for forbidden in [
            "delete from grande",
            "copy (select 1) to program 'true'",
            "select 1; drop table grande",
            "select 1; commit; drop table grande",
            "with x as (delete from grande returning *) select * from x",
            "explain analyze delete from grande",
        ] {
            assert!(url.query(forbidden).is_err(), "{forbidden}");
        }
        let count = url.query("select count(*) from grande").unwrap();
        assert_eq!(count.rows[0][0], "2000");
    }
}

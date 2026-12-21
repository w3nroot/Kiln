//! Un serveur SQL Server : lecture dans une transaction toujours annulée, écriture sur demande.
//!
//! Chaque requête ouvre sa connexion (le client `tiberius` est asynchrone : un petit exécuteur local suffit).
//! Le serveur n'a pas de transaction en lecture seule : une lecture tourne donc entre `BEGIN` et `ROLLBACK`,
//! et seules `SELECT`, `WITH`, `VALUES` et `EXPLAIN`-like sont acceptées, une instruction à la fois.

use std::{fmt, time::Duration};

use chrono::{DateTime, FixedOffset, NaiveDate, NaiveDateTime, NaiveTime};
use futures::TryStreamExt as _;
use tiberius::{AuthMethod, Client, ColumnData, Config, EncryptionLevel, FromSql as _};
use tokio::net::TcpStream;
use tokio_util::compat::TokioAsyncWriteCompatExt as _;

use crate::database::{Grid, MAX_ROWS, Table, first_word, quote, split};

const MAX_CELL: usize = 2000;
const READS: [&str; 3] = ["select", "with", "values"];

/// Une adresse `sqlserver://`. Elle peut porter un mot de passe : elle ne s'affiche jamais.
#[derive(Clone, PartialEq, Eq)]
pub struct Url {
    user: String,
    password: String,
    host: String,
    port: u16,
    database: String,
}

impl fmt::Debug for Url {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "Url({})", self.label())
    }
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
            (b'%', Some(h), Some(l)) => {
                out.push((h * 16 + l) as u8);
                i += 3;
            }
            (b, ..) => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

impl Url {
    /// `sqlserver://utilisateur:mot-de-passe@serveur:1433/base` (ou `mssql://`).
    pub fn parse(text: &str) -> Option<Self> {
        let text = text.trim();
        let rest = text
            .strip_prefix("sqlserver://")
            .or_else(|| text.strip_prefix("mssql://"))?;
        let rest = rest.split(['?', ';']).next()?;
        let (credentials, place) = match rest.rsplit_once('@') {
            Some((credentials, place)) => (credentials, place),
            None => ("", rest),
        };
        let (user, password) = credentials.split_once(':').unwrap_or((credentials, ""));
        let (hostport, database) = place.split_once('/').unwrap_or((place, ""));
        let (host, port) = match hostport.rsplit_once(':') {
            Some((host, port)) => (host, port.parse().ok()?),
            None => (hostport, 1433),
        };
        if host.is_empty() {
            return None;
        }
        Some(Self {
            user: decode(user),
            password: decode(password),
            host: host.to_owned(),
            port,
            database: decode(database),
        })
    }

    /// `utilisateur@serveur:port/base`, sans le mot de passe.
    pub fn label(&self) -> String {
        let user = if self.user.is_empty() {
            String::new()
        } else {
            format!("{}@", self.user)
        };
        format!("{user}{}:{}/{}", self.host, self.port, self.database)
    }

    fn config(&self) -> Config {
        let mut config = Config::new();
        config.host(&self.host);
        config.port(self.port);
        if !self.database.is_empty() {
            config.database(&self.database);
        }
        config.authentication(AuthMethod::sql_server(&self.user, &self.password));
        config.application_name("Kiln");
        if matches!(self.host.as_str(), "localhost" | "127.0.0.1" | "::1") {
            // Le certificat d'un serveur local est auto-signé et la boucle locale ne sort pas du poste :
            // pas de TLS. Hors du poste, le chiffrement est exigé et le certificat vérifié.
            config.encryption(EncryptionLevel::NotSupported);
        } else {
            config.encryption(EncryptionLevel::Required);
        }
        config
    }

    fn run<T>(
        &self,
        work: impl AsyncFnOnce(&mut Client<tokio_util::compat::Compat<TcpStream>>) -> Result<T, String>,
    ) -> Result<T, String> {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|e| e.to_string())?;
        runtime.block_on(async {
            let config = self.config();
            let tcp = tokio::time::timeout(
                Duration::from_secs(5),
                TcpStream::connect(config.get_addr()),
            )
            .await
            .map_err(|_| "connexion trop longue".to_owned())?
            .map_err(|e| e.to_string())?;
            tcp.set_nodelay(true).ok();
            let mut client = Client::connect(config, tcp.compat_write())
                .await
                .map_err(|e| e.to_string())?;
            work(&mut client).await
        })
    }

    pub fn query(&self, sql: &str) -> Result<Grid, String> {
        let sql = sql.trim().trim_end_matches(';').trim_end();
        let first = first_word(sql);
        if !READS.contains(&first.as_str()) {
            return Err(format!(
                "Lecture seule : {}",
                READS.join(", ").to_uppercase()
            ));
        }
        if split(sql).len() > 1 {
            return Err("Une seule instruction à la fois en lecture".into());
        }
        self.run(async |client| {
            client
                .simple_query("SET NOCOUNT ON; BEGIN TRANSACTION")
                .await
                .map_err(|e| e.to_string())?
                .into_results()
                .await
                .map_err(|e| e.to_string())?;
            let result = read(client, sql).await;
            // Quoi qu'il arrive, rien n'est gardé.
            if let Ok(stream) = client.simple_query("ROLLBACK").await {
                stream.into_results().await.ok();
            }
            result
        })
    }

    /// Écrit : les instructions forment une transaction, validée si toutes réussissent.
    pub fn execute(&self, sql: &str) -> Result<String, String> {
        let statements = split(sql);
        self.run(async |client| {
            client
                .simple_query("SET NOCOUNT OFF; SET XACT_ABORT ON; BEGIN TRANSACTION")
                .await
                .map_err(|e| e.to_string())?
                .into_results()
                .await
                .map_err(|e| e.to_string())?;
            let mut changes = 0;
            for statement in &statements {
                match client.execute(statement.as_str(), &[]).await {
                    Ok(done) => changes += done.total(),
                    Err(error) => {
                        if let Ok(stream) = client.simple_query("IF @@TRANCOUNT > 0 ROLLBACK").await
                        {
                            stream.into_results().await.ok();
                        }
                        return Err(error.to_string());
                    }
                }
            }
            client
                .simple_query("COMMIT")
                .await
                .map_err(|e| e.to_string())?
                .into_results()
                .await
                .map_err(|e| e.to_string())?;
            Ok(crate::database::describe_changes(changes))
        })
    }

    pub fn tables(&self) -> Result<Vec<Table>, String> {
        let grid = self.query(
            "SELECT table_schema, table_name FROM information_schema.tables \
             WHERE table_type = 'BASE TABLE' ORDER BY 1, 2",
        )?;
        Ok(grid
            .rows
            .iter()
            .filter(|row| row.len() == 2)
            .map(|row| {
                let (schema, name) = (&row[0], &row[1]);
                let ident = format!("{}.{}", quote(schema), quote(name));
                Table {
                    name: if schema == "dbo" {
                        name.clone()
                    } else {
                        format!("{schema}.{name}")
                    },
                    select: format!("SELECT TOP ({}) * FROM {ident}", MAX_ROWS + 1),
                    ident,
                    escape_backslash: false,
                    national: true,
                }
            })
            .collect())
    }

    pub fn primary_key(&self, table: &Table) -> Result<Vec<String>, String> {
        let name = table.name.rsplit('.').next().unwrap_or(&table.name);
        let sql = format!(
            "SELECT k.column_name FROM information_schema.table_constraints c \
             JOIN information_schema.key_column_usage k \
               ON k.constraint_name = c.constraint_name AND k.table_schema = c.table_schema \
             WHERE c.constraint_type = 'PRIMARY KEY' AND k.table_name = '{}' \
             ORDER BY k.ordinal_position",
            name.replace('\'', "''")
        );
        Ok(self
            .query(&sql)?
            .rows
            .into_iter()
            .filter_map(|row| row.into_iter().next())
            .collect())
    }
}

async fn read(
    client: &mut Client<tokio_util::compat::Compat<TcpStream>>,
    sql: &str,
) -> Result<Grid, String> {
    let mut stream = client.simple_query(sql).await.map_err(|e| e.to_string())?;
    let columns = stream
        .columns()
        .await
        .map_err(|e| e.to_string())?
        .map(|columns| columns.iter().map(|c| c.name().to_owned()).collect())
        .unwrap_or_default();
    let mut grid = Grid {
        columns,
        ..Grid::default()
    };
    let mut rows = stream.into_row_stream();
    while let Some(row) = rows.try_next().await.map_err(|e| e.to_string())? {
        if grid.rows.len() == MAX_ROWS {
            grid.truncated = true;
            break;
        }
        grid.rows
            .push(row.into_iter().map(|cell| show(&cell)).collect());
    }
    Ok(grid)
}

/// Une valeur de colonne, comme on la montre dans la grille.
fn show(value: &ColumnData<'static>) -> String {
    fn some<T: ToString>(value: &Option<T>) -> String {
        value.as_ref().map_or_else(|| "NULL".into(), T::to_string)
    }
    let text = match value {
        ColumnData::U8(v) => some(v),
        ColumnData::I16(v) => some(v),
        ColumnData::I32(v) => some(v),
        ColumnData::I64(v) => some(v),
        ColumnData::F32(v) => some(v),
        ColumnData::F64(v) => some(v),
        ColumnData::Bit(v) => some(&v.map(u8::from)),
        ColumnData::String(v) => some(&v.as_deref()),
        ColumnData::Guid(v) => some(v),
        ColumnData::Numeric(v) => some(v),
        ColumnData::Binary(Some(bytes)) => {
            let hex: String = bytes.iter().take(64).map(|b| format!("{b:02x}")).collect();
            format!("0x{hex}")
        }
        ColumnData::Binary(None) => "NULL".into(),
        ColumnData::Xml(Some(xml)) => xml.to_string(),
        ColumnData::Xml(None) => "NULL".into(),
        ColumnData::DateTime(_) | ColumnData::SmallDateTime(_) | ColumnData::DateTime2(_) => {
            NaiveDateTime::from_sql(value).ok().flatten().map_or_else(
                || "NULL".into(),
                |d| d.format("%Y-%m-%d %H:%M:%S").to_string(),
            )
        }
        ColumnData::Date(_) => NaiveDate::from_sql(value)
            .ok()
            .flatten()
            .map_or_else(|| "NULL".into(), |d| d.to_string()),
        ColumnData::Time(_) => NaiveTime::from_sql(value)
            .ok()
            .flatten()
            .map_or_else(|| "NULL".into(), |d| d.format("%H:%M:%S").to_string()),
        ColumnData::DateTimeOffset(_) => DateTime::<FixedOffset>::from_sql(value)
            .ok()
            .flatten()
            .map_or_else(
                || "NULL".into(),
                |d| d.format("%Y-%m-%d %H:%M:%S %:z").to_string(),
            ),
    };
    text.chars().take(MAX_CELL).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_are_read_and_passwords_stay_hidden() {
        let url = Url::parse("sqlserver://sa:p%40ss@db.example:1444/shop").unwrap();
        assert_eq!(url.label(), "sa@db.example:1444/shop");
        assert_eq!(url.password, "p@ss");
        assert!(!format!("{url:?}").contains("p@ss"));
        assert_eq!(Url::parse("mssql://u:x@h/b").unwrap().label(), "u@h:1433/b");
        assert!(Url::parse("mysql://x@y/z").is_none());
        assert!(Url::parse("sqlserver://").is_none());
    }

    #[test]
    fn values_are_shown_like_a_grid_cell() {
        assert_eq!(show(&ColumnData::I32(None)), "NULL");
        assert_eq!(show(&ColumnData::I32(Some(7))), "7");
        assert_eq!(show(&ColumnData::Bit(Some(true))), "1");
        assert_eq!(show(&ColumnData::String(Some("l'été".into()))), "l'été");
        assert_eq!(
            show(&ColumnData::Binary(Some(vec![1, 255].into()))),
            "0x01ff"
        );
    }
}

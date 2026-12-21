//! Un serveur MySQL ou MariaDB : lecture dans une transaction en lecture seule, écriture sur demande.
//!
//! Chaque requête ouvre sa connexion. Les guillemets doubles servent d'identifiants (`ANSI_QUOTES`), comme pour
//! les autres bases : les requêtes générées par l'explorateur sont les mêmes partout.

use std::{fmt, time::Duration};

use ::mysql::{Conn, Opts, OptsBuilder, SslOpts, Value, prelude::Queryable as _};

use crate::database::{Grid, MAX_ROWS, Table, first_word, quote, split};

const MAX_CELL: usize = 2000;
/// Les seules instructions de lecture.
const READS: [&str; 7] = [
    "select", "with", "values", "table", "show", "explain", "describe",
];

/// Une adresse `mysql://`. Elle peut porter un mot de passe : elle ne s'affiche jamais.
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
        if !text.starts_with("mysql://") && !text.starts_with("mariadb://") {
            return None;
        }
        // La bibliothèque ne connaît que `mysql://` ; elle refuse les paramètres inconnus des autres outils.
        let url = text.replacen("mariadb://", "mysql://", 1);
        let url = url.split('?').next().unwrap_or(&url).to_owned();
        Opts::from_url(&url).is_ok().then_some(Self(url))
    }

    /// `utilisateur@serveur:port/base`, sans le mot de passe.
    pub fn label(&self) -> String {
        let Ok(opts) = Opts::from_url(&self.0) else {
            return "adresse illisible".into();
        };
        let user = opts.get_user().map(|u| format!("{u}@")).unwrap_or_default();
        format!(
            "{user}{}:{}/{}",
            opts.get_ip_or_hostname(),
            opts.get_tcp_port(),
            opts.get_db_name().unwrap_or_default()
        )
    }

    fn connect(&self, read_only: bool) -> Result<Conn, String> {
        let opts = Opts::from_url(&self.0).map_err(|e| e.to_string())?;
        let host = opts.get_ip_or_hostname().to_string();
        let local = matches!(host.as_str(), "localhost" | "127.0.0.1" | "::1");
        let mut init = vec!["SET SESSION sql_mode = CONCAT(@@sql_mode, ',ANSI_QUOTES')".to_owned()];
        init.push("SET SESSION max_execution_time = 15000".into());
        if read_only {
            init.push("SET SESSION TRANSACTION READ ONLY".into());
        }
        let mut builder = OptsBuilder::from_opts(opts)
            .tcp_connect_timeout(Some(Duration::from_secs(5)))
            .init(init);
        // Hors du poste, le chiffrement est exigé et le certificat vérifié.
        if !local {
            builder = builder.ssl_opts(Some(SslOpts::default()));
        }
        Conn::new(builder).map_err(|e| e.to_string())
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
        let mut conn = self.connect(true)?;
        conn.query_drop("START TRANSACTION READ ONLY")
            .map_err(|e| e.to_string())?;
        let mut result = conn.query_iter(sql).map_err(|e| e.to_string())?;
        let columns = result
            .columns()
            .as_ref()
            .iter()
            .map(|c| c.name_str().into_owned())
            .collect();
        let mut grid = Grid {
            columns,
            ..Grid::default()
        };
        for row in result.by_ref() {
            let row = row.map_err(|e| e.to_string())?;
            if grid.rows.len() == MAX_ROWS {
                grid.truncated = true;
                break;
            }
            grid.rows.push(row.unwrap().iter().map(show).collect());
        }
        drop(result);
        conn.query_drop("ROLLBACK").ok();
        Ok(grid)
    }

    /// Écrit : les instructions forment une transaction, validée si toutes réussissent. Une instruction de
    /// structure (`CREATE`, `DROP`…) valide d'elle-même chez MySQL : elle ne s'annule pas.
    pub fn execute(&self, sql: &str) -> Result<String, String> {
        let mut conn = self.connect(false)?;
        conn.query_drop("START TRANSACTION")
            .map_err(|e| e.to_string())?;
        let mut changes = 0;
        for statement in split(sql) {
            let done = conn.query_iter(&statement).map(|result| {
                let changed = result.affected_rows();
                drop(result);
                changed
            });
            match done {
                Ok(changed) => changes += changed,
                Err(error) => {
                    conn.query_drop("ROLLBACK").ok();
                    return Err(error.to_string());
                }
            }
        }
        conn.query_drop("COMMIT").map_err(|e| e.to_string())?;
        Ok(crate::database::describe_changes(changes))
    }

    pub fn tables(&self) -> Result<Vec<Table>, String> {
        let grid = self.query(
            "SELECT table_name FROM information_schema.tables \
             WHERE table_schema = DATABASE() ORDER BY 1",
        )?;
        Ok(grid
            .rows
            .iter()
            .filter_map(|row| row.first())
            .map(|name| Table {
                name: name.clone(),
                ident: quote(name),
                select: format!("SELECT * FROM {} LIMIT {}", quote(name), MAX_ROWS + 1),
                escape_backslash: true,
                national: false,
            })
            .collect())
    }

    pub fn primary_key(&self, table: &Table) -> Result<Vec<String>, String> {
        let sql = format!(
            "SELECT column_name FROM information_schema.key_column_usage \
             WHERE table_schema = DATABASE() AND table_name = '{}' AND constraint_name = 'PRIMARY' \
             ORDER BY ordinal_position",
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

/// Une valeur de colonne, comme on la montre dans la grille.
fn show(value: &Value) -> String {
    let text = match value {
        Value::NULL => return "NULL".into(),
        Value::Bytes(bytes) => String::from_utf8_lossy(bytes).into_owned(),
        Value::Int(n) => n.to_string(),
        Value::UInt(n) => n.to_string(),
        Value::Float(n) => n.to_string(),
        Value::Double(n) => n.to_string(),
        Value::Date(y, mo, d, 0, 0, 0, 0) => format!("{y:04}-{mo:02}-{d:02}"),
        Value::Date(y, mo, d, h, mi, s, _) => {
            format!("{y:04}-{mo:02}-{d:02} {h:02}:{mi:02}:{s:02}")
        }
        Value::Time(negative, days, h, mi, s, _) => {
            let hours = *days * 24 + u32::from(*h);
            format!(
                "{}{hours:02}:{mi:02}:{s:02}",
                if *negative { "-" } else { "" }
            )
        }
    };
    text.chars().take(MAX_CELL).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_are_read_and_passwords_stay_hidden() {
        let url = Url::parse("mysql://bob:secret@db.example:3307/shop?ssl-mode=required").unwrap();
        assert_eq!(url.label(), "bob@db.example:3307/shop");
        assert!(!format!("{url:?}").contains("secret"));
        assert_eq!(Url::parse("mariadb://u@h/b").unwrap().label(), "u@h:3306/b");
        assert!(Url::parse("postgres://x@y/z").is_none());
        assert!(Url::parse("pas une adresse").is_none());
    }

    #[test]
    fn values_are_shown_like_a_grid_cell() {
        assert_eq!(show(&Value::NULL), "NULL");
        assert_eq!(
            show(&Value::Bytes(b"l'\xc3\xa9t\xc3\xa9".to_vec())),
            "l'été"
        );
        assert_eq!(show(&Value::Date(2026, 1, 2, 0, 0, 0, 0)), "2026-01-02");
        assert_eq!(
            show(&Value::Date(2026, 1, 2, 3, 4, 5, 0)),
            "2026-01-02 03:04:05"
        );
        assert_eq!(show(&Value::Time(true, 1, 2, 3, 4, 0)), "-26:03:04");
    }
}

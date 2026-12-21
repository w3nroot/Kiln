//! Lire une base : SQLite par la commande `sqlite3` du système, PostgreSQL par [`crate::postgres`].
//! Elle ne s'écrit que par [`Source::execute`], que l'interface n'appelle qu'en mode écriture.

use std::{
    io::Read as _,
    path::{Path, PathBuf},
    process::Stdio,
};

use crate::{mongo, mssql, mysql, oracle, postgres::Url};

/// Au-delà, les lignes suivantes ne sont pas montrées.
pub const MAX_ROWS: usize = 500;
const MAX_BYTES: u64 = 4 * 1024 * 1024;

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Grid {
    pub columns: Vec<String>,
    pub rows: Vec<Vec<String>>,
    /// Le résultat a été coupé.
    pub truncated: bool,
}

impl Grid {
    /// Le tableau en CSV (RFC 4180) : virgules, guillemets doublés, lignes séparées par `\r\n`. `NULL` devient un
    /// champ vide, ce qui le confond avec une chaîne vide : le CSV n'a pas d'autre moyen de le dire.
    pub fn to_csv(&self) -> String {
        fn field(value: &str) -> String {
            if value.contains([',', '"', '\n', '\r']) {
                format!("\"{}\"", value.replace('"', "\"\""))
            } else {
                value.to_owned()
            }
        }
        let mut out = String::new();
        let mut line = |cells: &[String], null: bool| {
            let fields: Vec<String> = cells
                .iter()
                .map(|c| {
                    if null && c == "NULL" {
                        String::new()
                    } else {
                        field(c)
                    }
                })
                .collect();
            out.push_str(&fields.join(","));
            out.push_str("\r\n");
        };
        line(&self.columns, false);
        for row in &self.rows {
            line(row, true);
        }
        out
    }

    /// Le tableau en JSON : un tableau d'objets, une clé par colonne. `NULL` devient `null`. Un texte est un nombre
    /// seulement s'il se relit à l'identique (`42` oui ; `007`, `1.50` et `+3` restent des textes).
    pub fn to_json(&self) -> String {
        fn value(text: &str) -> serde_json::Value {
            if text == "NULL" {
                return serde_json::Value::Null;
            }
            if let Ok(n) = text.parse::<i64>()
                && n.to_string() == text
            {
                return n.into();
            }
            if let Ok(f) = text.parse::<f64>()
                && f.is_finite()
                && f.to_string() == text
                && let Some(number) = serde_json::Number::from_f64(f)
            {
                return serde_json::Value::Number(number);
            }
            text.into()
        }
        let rows: Vec<serde_json::Value> = self
            .rows
            .iter()
            .map(|row| {
                let mut object = serde_json::Map::new();
                for (column, cell) in self.columns.iter().zip(row) {
                    object.insert(column.clone(), value(cell));
                }
                object.into()
            })
            .collect();
        serde_json::to_string_pretty(&rows).unwrap_or_else(|_| "[]".into())
    }
}

/// Une table et la requête qui montre son contenu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Table {
    pub name: String,
    pub select: String,
    /// Le nom complet, entre guillemets, tel qu'on l'écrit dans une requête.
    pub ident: String,
    /// Le serveur lit `\` comme un échappement dans une chaîne (MySQL) : il faut alors le doubler.
    pub escape_backslash: bool,
    /// Le serveur veut `N'…'` pour les chaînes Unicode (SQL Server).
    pub national: bool,
}

/// Une clé étrangère : `from_table.from_column` référence `to_table.to_column`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Relation {
    pub from_table: String,
    pub from_column: String,
    pub to_table: String,
    pub to_column: String,
}

/// Où poser une table dans le diagramme : `layer` est la colonne (de gauche à droite : les tables que personne ne
/// référence d'abord), `row` la ligne dans cette colonne.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Placed {
    pub table: String,
    pub layer: usize,
    pub row: usize,
}

/// Dispose les tables en colonnes selon les références : une table est à droite de celles qui la référencent (les
/// tables « de référence », comme `pays`, se retrouvent donc au fond). Un cycle est coupé sans boucler, et une table
/// sans relation va dans la première colonne. Les tables voisines restent ensemble : dans une colonne, l'ordre suit la
/// première table qui les référence.
pub fn layout(tables: &[String], relations: &[Relation]) -> Vec<Placed> {
    let known = |name: &str| tables.iter().any(|t| t == name);
    let edges: Vec<(&str, &str)> = relations
        .iter()
        .filter(|r| r.from_table != r.to_table && known(&r.from_table) && known(&r.to_table))
        .map(|r| (r.from_table.as_str(), r.to_table.as_str()))
        .collect();
    // La couche d'une table : 1 + la plus grande couche de celles qui la référencent ; les cycles sont coupés en
    // ignorant une arête qui reviendrait sur une table en cours de visite.
    fn depth<'a>(
        table: &'a str,
        edges: &[(&'a str, &'a str)],
        visiting: &mut Vec<&'a str>,
        memo: &mut std::collections::HashMap<&'a str, usize>,
    ) -> usize {
        if let Some(&d) = memo.get(table) {
            return d;
        }
        visiting.push(table);
        let mut best = 0;
        for &(from, to) in edges {
            if to == table && !visiting.contains(&from) {
                best = best.max(depth(from, edges, visiting, memo) + 1);
            }
        }
        visiting.pop();
        memo.insert(table, best);
        best
    }
    let mut memo = std::collections::HashMap::new();
    let mut placed: Vec<Placed> = tables
        .iter()
        .map(|t| Placed {
            table: t.clone(),
            layer: depth(t, &edges, &mut Vec::new(), &mut memo),
            row: 0,
        })
        .collect();
    // L'ordre dans une colonne : d'après la position de la première table qui référence celle-ci, puis le nom.
    let order = |name: &str| {
        edges
            .iter()
            .find(|(_, to)| *to == name)
            .and_then(|(from, _)| tables.iter().position(|t| t == from))
            .unwrap_or(usize::MAX)
    };
    let layers = placed.iter().map(|p| p.layer).max().map_or(0, |m| m + 1);
    for layer in 0..layers {
        let mut members: Vec<usize> = (0..placed.len())
            .filter(|&i| placed[i].layer == layer)
            .collect();
        members.sort_by(|&a, &b| {
            (order(&placed[a].table), &placed[a].table)
                .cmp(&(order(&placed[b].table), &placed[b].table))
        });
        for (row, &i) in members.iter().enumerate() {
            placed[i].row = row;
        }
    }
    placed
}

/// Ce que l'explorateur sait lire.
#[derive(Debug, Clone)]
pub enum Source {
    Sqlite(PathBuf),
    Postgres(Url),
    Mysql(mysql::Url),
    Mssql(mssql::Url),
    Mongo(mongo::Url),
    Oracle(oracle::Url),
}

impl Source {
    pub fn name(&self) -> String {
        match self {
            Source::Sqlite(path) => path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default(),
            Source::Postgres(url) => url.label(),
            Source::Mysql(url) => url.label(),
            Source::Mssql(url) => url.label(),
            Source::Mongo(url) => url.label(),
            Source::Oracle(url) => url.label(),
        }
    }

    /// Une adresse `postgres://`, `mysql://`, `mariadb://` ou `sqlserver://`.
    pub fn parse(text: &str) -> Option<Self> {
        Url::parse(text)
            .map(Source::Postgres)
            .or_else(|| mysql::Url::parse(text).map(Source::Mysql))
            .or_else(|| mssql::Url::parse(text).map(Source::Mssql))
            .or_else(|| mongo::Url::parse(text).map(Source::Mongo))
            .or_else(|| oracle::Url::parse(text).map(Source::Oracle))
    }

    /// Une base de documents (MongoDB) : on n'y écrit pas du SQL, et ses lectures ne commencent pas par `select`.
    pub fn is_document_store(&self) -> bool {
        matches!(self, Source::Mongo(_))
    }

    pub fn tables(&self) -> Result<Vec<Table>, String> {
        match self {
            Source::Sqlite(path) => Ok(tables(path)?
                .into_iter()
                .map(|name| Table {
                    select: select_all(&name),
                    ident: quote(&name),
                    escape_backslash: false,
                    national: false,
                    name,
                })
                .collect()),
            Source::Postgres(url) => url.tables(),
            Source::Mysql(url) => url.tables(),
            Source::Mssql(url) => url.tables(),
            Source::Mongo(url) => url.tables(),
            Source::Oracle(url) => url.tables(),
        }
    }

    pub fn query(&self, sql: &str) -> Result<Grid, String> {
        match self {
            Source::Sqlite(path) => query(path, sql),
            Source::Postgres(url) => url.query(sql),
            Source::Mysql(url) => url.query(sql),
            Source::Mssql(url) => url.query(sql),
            Source::Mongo(url) => url.query(sql),
            Source::Oracle(url) => url.query(sql),
        }
    }

    /// Les clés étrangères de la base : qui référence quoi. Une base de documents n'en a pas.
    pub fn relations(&self) -> Result<Vec<Relation>, String> {
        let sql = match self {
            Source::Sqlite(_) => {
                "SELECT m.name, p.\"from\", p.\"table\", COALESCE(p.\"to\", '') \
                 FROM sqlite_master m JOIN pragma_foreign_key_list(m.name) p \
                 WHERE m.type = 'table' ORDER BY m.name, p.id, p.seq"
            }
            Source::Postgres(_) => {
                "SELECT cl.relname, att.attname, cf.relname, attf.attname \
                 FROM pg_constraint c \
                 JOIN pg_class cl ON cl.oid = c.conrelid \
                 JOIN pg_class cf ON cf.oid = c.confrelid \
                 JOIN LATERAL unnest(c.conkey, c.confkey) AS k(a, b) ON true \
                 JOIN pg_attribute att ON att.attrelid = c.conrelid AND att.attnum = k.a \
                 JOIN pg_attribute attf ON attf.attrelid = c.confrelid AND attf.attnum = k.b \
                 WHERE c.contype = 'f' \
                   AND cl.relnamespace NOT IN (SELECT oid FROM pg_namespace \
                        WHERE nspname IN ('pg_catalog', 'information_schema')) \
                 ORDER BY cl.relname, c.conname"
            }
            Source::Mysql(_) => {
                "SELECT table_name, column_name, referenced_table_name, referenced_column_name \
                 FROM information_schema.key_column_usage \
                 WHERE table_schema = DATABASE() AND referenced_table_name IS NOT NULL \
                 ORDER BY table_name, constraint_name, ordinal_position"
            }
            Source::Mssql(_) => {
                "SELECT tp.name, cp.name, tr.name, cr.name \
                 FROM sys.foreign_key_columns fkc \
                 JOIN sys.tables tp ON tp.object_id = fkc.parent_object_id \
                 JOIN sys.columns cp ON cp.object_id = fkc.parent_object_id AND cp.column_id = fkc.parent_column_id \
                 JOIN sys.tables tr ON tr.object_id = fkc.referenced_object_id \
                 JOIN sys.columns cr ON cr.object_id = fkc.referenced_object_id AND cr.column_id = fkc.referenced_column_id \
                 ORDER BY tp.name, fkc.constraint_object_id, fkc.constraint_column_id"
            }
            Source::Oracle(_) => {
                "SELECT a.table_name, a.column_name, p.table_name, b.column_name \
                 FROM user_cons_columns a \
                 JOIN user_constraints c ON a.constraint_name = c.constraint_name \
                 JOIN user_constraints p ON c.r_constraint_name = p.constraint_name \
                 JOIN user_cons_columns b ON b.constraint_name = p.constraint_name AND b.position = a.position \
                 WHERE c.constraint_type = 'R' ORDER BY a.table_name, a.constraint_name, a.position"
            }
            Source::Mongo(_) => return Ok(Vec::new()),
        };
        Ok(self
            .query(sql)?
            .rows
            .into_iter()
            .filter_map(|row| {
                let mut cells = row.into_iter();
                Some(Relation {
                    from_table: cells.next()?,
                    from_column: cells.next()?,
                    to_table: cells.next()?,
                    to_column: cells.next().unwrap_or_default(),
                })
            })
            .collect())
    }

    /// Les colonnes de la clé primaire d'une table, dans l'ordre : sans elle, une ligne ne s'adresse pas.
    pub fn primary_key(&self, table: &Table) -> Result<Vec<String>, String> {
        let sql = match self {
            Source::Mysql(url) => return url.primary_key(table),
            Source::Mssql(url) => return url.primary_key(table),
            Source::Mongo(url) => return url.primary_key(table),
            Source::Oracle(url) => return url.primary_key(table),
            Source::Sqlite(_) => format!(
                "SELECT name FROM pragma_table_info('{}') WHERE pk > 0 ORDER BY pk",
                table.name.replace('\'', "''")
            ),
            Source::Postgres(_) => format!(
                "SELECT a.attname FROM pg_index i JOIN pg_attribute a ON a.attrelid = i.indrelid \
                 AND a.attnum = ANY(i.indkey) WHERE i.indrelid = '{}'::regclass AND i.indisprimary \
                 ORDER BY array_position(i.indkey::int2[], a.attnum)",
                table.ident.replace('\'', "''")
            ),
        };
        Ok(self
            .query(&sql)?
            .rows
            .into_iter()
            .filter_map(|row| row.into_iter().next())
            .collect())
    }

    /// Écrit : exécute les instructions d'un seul bloc (tout ou rien) et dit ce qui a changé.
    pub fn execute(&self, sql: &str) -> Result<String, String> {
        if let Source::Mongo(url) = self {
            return url.execute(sql);
        }
        check_write(sql)?;
        match self {
            Source::Sqlite(path) => execute(path, sql),
            Source::Postgres(url) => url.execute(sql),
            Source::Mysql(url) => url.execute(sql),
            Source::Mssql(url) => url.execute(sql),
            Source::Mongo(url) => url.execute(sql),
            Source::Oracle(url) => url.execute(sql),
        }
    }
}

pub fn quote(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

fn literal(value: &str, table: &Table) -> String {
    if value == "NULL" {
        return "NULL".into();
    }
    let value = match table.escape_backslash {
        true => value.replace('\\', "\\\\"),
        false => value.to_owned(),
    };
    let prefix = if table.national { "N" } else { "" };
    format!("{prefix}'{}'", value.replace('\'', "''"))
}

/// La condition qui désigne une ligne par sa clé primaire.
fn row_condition(
    columns: &[String],
    row: &[String],
    keys: &[String],
    table: &Table,
) -> Result<String, String> {
    if keys.is_empty() {
        return Err("Cette table n'a pas de clé primaire : modifiez-la en SQL".into());
    }
    let mut conditions = Vec::new();
    for key in keys {
        let at = columns
            .iter()
            .position(|c| c == key)
            .ok_or_else(|| format!("La colonne « {key} » de la clé n'est pas affichée"))?;
        conditions.push(format!("{} = {}", quote(key), literal(&row[at], table)));
    }
    Ok(conditions.join(" AND "))
}

/// Le `DELETE` d'une ligne repérée par sa clé primaire.
pub fn delete_row(
    table: &Table,
    columns: &[String],
    row: &[String],
    keys: &[String],
) -> Result<String, String> {
    Ok(format!(
        "DELETE FROM {} WHERE {}",
        table.ident,
        row_condition(columns, row, keys, table)?
    ))
}

/// L'`INSERT` d'une ligne : une colonne laissée vide (`None`) prend sa valeur par défaut.
pub fn insert_row(table: &Table, columns: &[String], values: &[Option<String>]) -> String {
    let given: Vec<(&String, &String)> = columns
        .iter()
        .zip(values)
        .filter_map(|(c, v)| v.as_ref().map(|v| (c, v)))
        .collect();
    if given.is_empty() {
        return format!("INSERT INTO {} DEFAULT VALUES", table.ident);
    }
    format!(
        "INSERT INTO {} ({}) VALUES ({})",
        table.ident,
        given
            .iter()
            .map(|(c, _)| quote(c))
            .collect::<Vec<_>>()
            .join(", "),
        given
            .iter()
            .map(|(_, v)| literal(v, table))
            .collect::<Vec<_>>()
            .join(", ")
    )
}

/// Le plus de lignes qu'un import de CSV accepte d'un coup (le tout forme une seule transaction).
pub const IMPORT_LIMIT: usize = 20_000;

/// Lit un CSV (RFC 4180 : champs entre guillemets, `""` pour un guillemet, sauts de ligne dans un champ). Le séparateur
/// est celui que la première ligne utilise le plus parmi `,`, `;` et la tabulation. Renvoie la ligne de titres, puis les
/// lignes de données ; les lignes tout à fait vides sont ignorées.
pub fn parse_csv(text: &str) -> Result<(Vec<String>, Vec<Vec<String>>), String> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let first = text.lines().next().unwrap_or_default();
    let separator = [',', ';', '\t']
        .into_iter()
        .max_by_key(|s| first.matches(*s).count())
        .filter(|s| first.contains(*s))
        .unwrap_or(',');
    let mut rows: Vec<Vec<String>> = Vec::new();
    let mut row: Vec<String> = Vec::new();
    let mut field = String::new();
    let mut quoted = false;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if quoted {
            match c {
                '"' if chars.peek() == Some(&'"') => {
                    chars.next();
                    field.push('"');
                }
                '"' => quoted = false,
                c => field.push(c),
            }
            continue;
        }
        match c {
            '"' if field.is_empty() => quoted = true,
            c if c == separator => row.push(std::mem::take(&mut field)),
            '\r' => {}
            '\n' => {
                row.push(std::mem::take(&mut field));
                rows.push(std::mem::take(&mut row));
            }
            c => field.push(c),
        }
    }
    if quoted {
        return Err("Un champ entre guillemets n'est pas refermé".into());
    }
    if !field.is_empty() || !row.is_empty() {
        row.push(field);
        rows.push(row);
    }
    rows.retain(|r| !(r.len() == 1 && r[0].is_empty()));
    let mut rows = rows.into_iter();
    let header = rows.next().ok_or("Le fichier CSV est vide")?;
    let header: Vec<String> = header.into_iter().map(|h| h.trim().to_owned()).collect();
    if header.iter().any(String::is_empty) {
        return Err("Une colonne de la ligne de titres n'a pas de nom".into());
    }
    Ok((header, rows.collect()))
}

/// Les `INSERT` d'un CSV dans `table` : les titres doivent être des colonnes de la table (`columns`), sans tenir compte
/// de la casse ; une colonne de la table absente du CSV prend sa valeur par défaut ; une cellule vide devient `NULL`.
/// Toutes les lignes forment un seul bloc à passer à `Source::execute`.
pub fn import_sql(
    table: &Table,
    columns: &[String],
    header: &[String],
    rows: &[Vec<String>],
) -> Result<String, String> {
    if rows.is_empty() {
        return Err("Le CSV n'a aucune ligne de données".into());
    }
    if rows.len() > IMPORT_LIMIT {
        return Err(format!(
            "Le CSV a {} lignes : l'import en accepte {IMPORT_LIMIT} au plus",
            rows.len()
        ));
    }
    let mut names = Vec::new();
    for title in header {
        let name = columns
            .iter()
            .find(|c| c.eq_ignore_ascii_case(title))
            .ok_or_else(|| format!("« {title} » n'est pas une colonne de {}", table.name))?;
        if names.contains(name) {
            return Err(format!("La colonne « {title} » est en double dans le CSV"));
        }
        names.push(name.clone());
    }
    let mut statements = Vec::new();
    for (ix, row) in rows.iter().enumerate() {
        if row.len() != header.len() {
            return Err(format!(
                "Ligne {} : {} cellule(s) au lieu de {}",
                ix + 2,
                row.len(),
                header.len()
            ));
        }
        let values: Vec<Option<String>> = row
            .iter()
            .map(|cell| {
                Some(if cell.is_empty() {
                    "NULL".to_owned()
                } else {
                    cell.clone()
                })
            })
            .collect();
        statements.push(insert_row(table, &names, &values));
    }
    Ok(statements.join(";\n"))
}

/// L'`UPDATE` qui change une cellule d'une ligne repérée par sa clé primaire.
/// Les valeurs sont celles de la grille : « NULL » désigne l'absence de valeur.
pub fn update_cell(
    table: &Table,
    columns: &[String],
    row: &[String],
    keys: &[String],
    column: usize,
    value: &str,
) -> Result<String, String> {
    let name = columns.get(column).ok_or("colonne inconnue")?;
    let condition = row_condition(columns, row, keys, table)?;
    Ok(format!(
        "UPDATE {} SET {} = {} WHERE {}",
        table.ident,
        quote(name),
        literal(value, table),
        condition
    ))
}

const FILES: [&str; 4] = [
    ".env",
    ".env.local",
    ".env.development",
    ".env.development.local",
];

/// Une adresse de serveur trouvée dans les fichiers d'environnement du projet.
#[derive(Debug, Clone)]
pub struct Found {
    pub name: String,
    pub file: &'static str,
    pub source: Source,
}

/// Les adresses `postgres://`, `mysql://`, `mariadb://` et `sqlserver://` des fichiers `.env` du projet.
pub fn found_in(root: &Path) -> Vec<Found> {
    let mut found: Vec<Found> = Vec::new();
    for file in FILES {
        let Ok(text) = std::fs::read_to_string(root.join(file)) else {
            continue;
        };
        for line in text.lines() {
            let line = line.trim();
            let line = line.strip_prefix("export ").unwrap_or(line);
            let Some((name, value)) = line.split_once('=') else {
                continue;
            };
            let value = value.trim().trim_matches(['"', '\'']);
            let Some(source) = Source::parse(value).filter(|_| !name.starts_with('#')) else {
                continue;
            };
            if !found.iter().any(|f| f.source.name() == source.name()) {
                found.push(Found {
                    name: name.trim().to_owned(),
                    file,
                    source,
                });
            }
        }
    }
    found
}

/// Une instruction d'un texte SQL : son texte tel quel, et les mots de son code au premier niveau, en minuscules (hors
/// commentaires, chaînes, identifiants entre guillemets et parenthèses).
struct Statement {
    text: String,
    words: Vec<String>,
    /// Le premier mot du code, même entre parenthèses (« (SELECT 1) »).
    first: String,
}

/// Découpe `sql` en instructions aux points-virgules du code : ni ceux des chaînes (`'…'`, `"…"`, `` `…` ``, `[…]`,
/// `$$…$$`), ni ceux des commentaires (`-- …`, `/* … */`) ne comptent, et une apostrophe dans un commentaire n'ouvre pas
/// de chaîne. Une instruction faite seulement de commentaires est écartée.
fn statements(sql: &str) -> Vec<Statement> {
    let chars: Vec<char> = sql.chars().collect();
    let mut statements = Vec::new();
    let (mut text, mut word, mut words, mut first) =
        (String::new(), String::new(), Vec::new(), String::new());
    let mut depth = 0usize;
    let mut has_code = false;
    let mut i = 0;
    // Termine le mot en cours ; seuls ceux du premier niveau sont gardés.
    let flush = |word: &mut String, words: &mut Vec<String>, first: &mut String, depth: usize| {
        if word.is_empty() {
            return;
        }
        let lower = word.to_lowercase();
        if first.is_empty() {
            *first = lower.clone();
        }
        if depth == 0 {
            words.push(lower);
        }
        word.clear();
    };
    while i < chars.len() {
        let c = chars[i];
        let next = chars.get(i + 1).copied();
        // Un passage à recopier tel quel, sans code : commentaire ou chaîne, jusqu'à `close` (inclus).
        let skip_to = |from: usize, close: &[char]| -> usize {
            let mut j = from;
            while j < chars.len() {
                if chars[j..].starts_with(close) {
                    return j + close.len();
                }
                j += 1;
            }
            chars.len()
        };
        let end = match (c, next) {
            ('-', Some('-')) => Some(skip_to(i + 2, &['\n'])),
            ('/', Some('*')) => Some(skip_to(i + 2, &['*', '/'])),
            ('\'' | '"' | '`', _) => Some(skip_to(i + 1, &[c])),
            ('[', _) => Some(skip_to(i + 1, &[']'])),
            ('$', _) => {
                // `$tag$…$tag$` (PostgreSQL) ; `$1` est un paramètre.
                let tag: String = chars[i + 1..]
                    .iter()
                    .take_while(|c| c.is_alphanumeric() || **c == '_')
                    .collect();
                let after = i + 1 + tag.chars().count();
                (chars.get(after) == Some(&'$') && !tag.starts_with(|c: char| c.is_ascii_digit()))
                    .then(|| {
                        let delimiter: Vec<char> = format!("${tag}$").chars().collect();
                        skip_to(after + 1, &delimiter)
                    })
            }
            _ => None,
        };
        if let Some(end) = end {
            flush(&mut word, &mut words, &mut first, depth);
            // Une chaîne est du code ; un commentaire non.
            has_code |= !matches!((c, next), ('-', Some('-')) | ('/', Some('*')));
            text.extend(&chars[i..end]);
            i = end;
            continue;
        }
        if c == ';' && depth == 0 {
            flush(&mut word, &mut words, &mut first, depth);
            if has_code {
                statements.push(Statement {
                    text: std::mem::take(&mut text),
                    words: std::mem::take(&mut words),
                    first: std::mem::take(&mut first),
                });
            }
            has_code = false;
            i += 1;
            continue;
        }
        if c.is_alphanumeric() || c == '_' {
            word.push(c);
        } else {
            flush(&mut word, &mut words, &mut first, depth);
            match c {
                '(' => depth += 1,
                ')' => depth = depth.saturating_sub(1),
                _ => {}
            }
        }
        has_code |= !c.is_whitespace();
        text.push(c);
        i += 1;
    }
    flush(&mut word, &mut words, &mut first, depth);
    if has_code {
        statements.push(Statement { text, words, first });
    }
    statements
}

/// Le premier mot de l'instruction, en minuscules, après les commentaires et les parenthèses.
pub fn first_word(sql: &str) -> String {
    statements(sql)
        .into_iter()
        .next()
        .map(|s| s.first)
        .unwrap_or_default()
}

/// L'instruction ne fait que lire.
pub fn is_read(sql: &str) -> bool {
    matches!(
        first_word(sql).as_str(),
        "select" | "with" | "values" | "table" | "show" | "explain" | "pragma"
    )
}

/// Ce qu'on refuse d'écrire sans confirmation : effacer ou modifier toute une table d'un coup. Seul compte un `WHERE`
/// de l'instruction elle-même : pas celui d'une sous-requête, d'une chaîne ou d'un commentaire.
pub fn check_write(sql: &str) -> Result<(), String> {
    for statement in statements(sql) {
        let words = &statement.words;
        // Après un `WITH`, les requêtes nommées sont entre parenthèses : le verbe est le premier qui suit.
        let verb = match words.first().map(String::as_str) {
            Some("with") => words.iter().find(|w| {
                matches!(
                    w.as_str(),
                    "select" | "insert" | "update" | "delete" | "merge"
                )
            }),
            first => first.and_then(|_| words.first()),
        };
        let Some(verb) = verb.filter(|v| matches!(v.as_str(), "update" | "delete")) else {
            continue;
        };
        if !words.iter().any(|w| w == "where") {
            return Err(format!(
                "{} sans WHERE touche toutes les lignes : ajoutez WHERE true si c'est voulu",
                verb.to_uppercase()
            ));
        }
    }
    Ok(())
}

/// Les instructions d'un texte, séparées par des points-virgules hors des chaînes et des commentaires.
pub(crate) fn split(sql: &str) -> Vec<String> {
    statements(sql).into_iter().map(|s| s.text).collect()
}

/// SQLite : toutes les instructions dans une transaction, puis le nombre de lignes touchées.
fn execute(database: &Path, sql: &str) -> Result<String, String> {
    let sql = sql.trim();
    if sql.starts_with('.') {
        return Err("Seul le SQL est accepté".into());
    }
    let script = format!("BEGIN;\n{sql}\n;\nSELECT total_changes();\nCOMMIT;");
    let output = sqlite(
        database,
        &["-batch", "-safe", "-bail", "-ascii", "-noheader"],
        &script,
    )?
    .wait_with_output()
    .map_err(|e| e.to_string())?;
    if !output.status.success() {
        // En cas d'erreur, la transaction n'est pas validée : rien n'a changé.
        return Err(String::from_utf8_lossy(&output.stderr).trim().to_owned());
    }
    let printed = text(&output.stdout);
    let changes = printed
        .split(['\u{1e}', '\u{1f}', '\n'])
        .find(|s| !s.trim().is_empty())
        .and_then(|s| s.trim().parse::<u64>().ok())
        .unwrap_or(0);
    Ok(describe_changes(changes))
}

pub fn describe_changes(changes: u64) -> String {
    match changes {
        0 => "Exécuté, aucune ligne modifiée".into(),
        1 => "Exécuté, 1 ligne modifiée".into(),
        n => format!("Exécuté, {n} lignes modifiées"),
    }
}

/// `sqlite3 <options> <base> <sql>`, et ce qu'il faut écrire sur son entrée. Sous Windows, `sqlite3.exe` lit ses
/// arguments dans l'ancien encodage du système : les accents y sont détruits. La requête passe alors par l'entrée
/// standard, et la base par une adresse `file:` tout en ASCII.
fn sqlite(database: &Path, options: &[&str], sql: &str) -> Result<std::process::Child, String> {
    let mut command = crate::platform::command("sqlite3");
    command
        .args(options)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let input = if cfg!(windows) {
        // Lue ligne à ligne, une ligne qui commence par un point serait une commande de sqlite3.
        if sql.lines().any(|l| l.starts_with('.')) {
            return Err("Seul le SQL est accepté".into());
        }
        let uri = crate::lsp::uri::from_path(database).replacen("file://", "file:", 1);
        command.arg(uri).stdin(Stdio::piped());
        Some(format!("{sql}\n;\n"))
    } else {
        command.arg(database).arg(sql).stdin(Stdio::null());
        None
    };
    let mut child = command.spawn().map_err(|e| format!("sqlite3 : {e}"))?;
    if let (Some(input), Some(mut stdin)) = (input, child.stdin.take()) {
        // À part : sqlite3 peut écrire ses résultats avant d'avoir tout lu.
        std::thread::spawn(move || std::io::Write::write_all(&mut stdin, input.as_bytes()));
    }
    Ok(child)
}

/// Sous Windows, sqlite3 écrit « \r\n » pour chaque retour à la ligne des valeurs.
fn text(output: &[u8]) -> String {
    let text = String::from_utf8_lossy(output);
    if cfg!(windows) {
        text.replace("\r\n", "\n")
    } else {
        text.into_owned()
    }
}

/// L'extension d'un fichier de base SQLite.
pub fn is_database(path: &Path) -> bool {
    path.extension()
        .is_some_and(|e| e == "db" || e == "sqlite" || e == "sqlite3")
}

pub fn query(database: &Path, sql: &str) -> Result<Grid, String> {
    let sql = sql.trim();
    // Une commande « .shell » ou « .open » ne passe pas par SQL.
    if sql.starts_with('.') {
        return Err("Seul le SQL est accepté".into());
    }
    let mut child = sqlite(
        database,
        &[
            "-batch",
            "-safe",
            "-readonly",
            "-ascii",
            "-header",
            "-nullvalue",
            "NULL",
        ],
        sql,
    )?;
    let mut output = Vec::new();
    let mut errors = String::new();
    if let Some(stdout) = child.stdout.take() {
        stdout
            .take(MAX_BYTES)
            .read_to_end(&mut output)
            .map_err(|e| e.to_string())?;
    }
    let cut = output.len() as u64 == MAX_BYTES;
    if cut {
        // Ne pas attendre un résultat sans fin.
        child.kill().ok();
    } else if let Some(mut stderr) = child.stderr.take() {
        stderr.read_to_string(&mut errors).ok();
    }
    let status = child.wait().map_err(|e| e.to_string())?;
    if !status.success() && !cut {
        return Err(errors.trim().to_owned());
    }
    Ok(parse(&text(&output), cut))
}

/// Le mode `-ascii` sépare les champs par U+001F et les lignes par U+001E.
fn parse(output: &str, cut: bool) -> Grid {
    let mut lines = output
        .split_terminator('\u{1e}')
        .map(|line| line.split('\u{1f}').map(str::to_owned).collect());
    let columns = lines.next().unwrap_or_default();
    let rows: Vec<Vec<String>> = lines.by_ref().take(MAX_ROWS).collect();
    let truncated = cut || lines.next().is_some();
    Grid {
        columns,
        rows,
        truncated,
    }
}

/// Les tables et les vues de la base.
pub fn tables(database: &Path) -> Result<Vec<String>, String> {
    let sql = "SELECT name FROM sqlite_master WHERE type IN ('table','view') \
               AND name NOT LIKE 'sqlite_%' ORDER BY name";
    Ok(query(database, sql)?
        .rows
        .into_iter()
        .filter_map(|row| row.into_iter().next())
        .collect())
}

/// La requête qui montre le contenu d'une table.
pub fn select_all(table: &str) -> String {
    format!(
        "SELECT * FROM \"{}\" LIMIT {}",
        table.replace('"', "\"\""),
        MAX_ROWS + 1
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn database() -> (tempfile::TempDir, std::path::PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("essai.db");
        let sql = "CREATE TABLE \"a b\"(id INTEGER, nom TEXT); \
                   INSERT INTO \"a b\" VALUES (1, 'un,\ndeux'), (2, NULL);";
        let status = sqlite(&path, &[], sql).unwrap().wait().unwrap();
        assert!(status.success());
        (dir, path)
    }

    #[test]
    fn tables_are_listed_and_read() {
        let (_dir, path) = database();
        assert_eq!(tables(&path).unwrap(), ["a b"]);
        let grid = query(&path, &select_all("a b")).unwrap();
        assert_eq!(grid.columns, ["id", "nom"]);
        assert_eq!(grid.rows, [["1", "un,\ndeux"], ["2", "NULL"]]);
        assert!(!grid.truncated);
    }

    #[test]
    fn writing_is_atomic_and_counted() {
        let (_dir, path) = database();
        let source = Source::Sqlite(path.clone());
        let done = source
            .execute("INSERT INTO \"a b\" VALUES (3, 'trois'); UPDATE \"a b\" SET nom = 'x' WHERE id = 1")
            .unwrap();
        assert_eq!(done, "Exécuté, 2 lignes modifiées");
        // Une erreur au milieu annule tout.
        assert!(
            source
                .execute(
                    "INSERT INTO \"a b\" VALUES (4, 'quatre'); INSERT INTO inconnue VALUES (1)"
                )
                .is_err()
        );
        let rows = query(&path, &select_all("a b")).unwrap().rows;
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0], ["1", "x"]);
    }

    #[test]
    fn a_cell_is_updated_through_its_key() {
        let (_dir, path) = database();
        let source = Source::Sqlite(path);
        let table = source.tables().unwrap().remove(0);
        // Sans clé primaire, la ligne ne s'adresse pas.
        assert!(source.primary_key(&table).unwrap().is_empty());
        source
            .execute("CREATE TABLE cle(a INT, b INT, t TEXT, PRIMARY KEY (b, a)); INSERT INTO cle VALUES (1, 2, 'x'), (1, 3, 'y')")
            .unwrap();
        let table = source
            .tables()
            .unwrap()
            .into_iter()
            .find(|t| t.name == "cle")
            .unwrap();
        let keys = source.primary_key(&table).unwrap();
        assert_eq!(keys, ["b", "a"]);
        let grid = source.query(&table.select).unwrap();
        let sql = update_cell(&table, &grid.columns, &grid.rows[1], &keys, 2, "l'été").unwrap();
        assert_eq!(
            sql,
            "UPDATE \"cle\" SET \"t\" = 'l''été' WHERE \"b\" = '3' AND \"a\" = '1'"
        );
        source.execute(&sql).unwrap();
        let rows = source.query(&table.select).unwrap().rows;
        assert_eq!(rows, [["1", "2", "x"], ["1", "3", "l'été"]]);
        let sql = update_cell(&table, &grid.columns, &grid.rows[0], &keys, 2, "NULL").unwrap();
        source.execute(&sql).unwrap();
        assert_eq!(source.query(&table.select).unwrap().rows[0][2], "NULL");
    }

    #[test]
    fn rows_are_inserted_and_deleted() {
        let (_dir, path) = database();
        let source = Source::Sqlite(path);
        source
            .execute("CREATE TABLE p(id INTEGER PRIMARY KEY, nom TEXT NOT NULL DEFAULT 'sans nom', age INT)")
            .unwrap();
        let table = source
            .tables()
            .unwrap()
            .into_iter()
            .find(|t| t.name == "p")
            .unwrap();
        let columns: Vec<String> = ["id", "nom", "age"].map(String::from).to_vec();
        let sql = insert_row(&table, &columns, &[None, None, None]);
        assert_eq!(sql, "INSERT INTO \"p\" DEFAULT VALUES");
        source.execute(&sql).unwrap();
        let sql = insert_row(
            &table,
            &columns,
            &[None, Some("l'une".into()), Some("NULL".into())],
        );
        assert_eq!(
            sql,
            "INSERT INTO \"p\" (\"nom\", \"age\") VALUES ('l''une', NULL)"
        );
        source.execute(&sql).unwrap();
        let grid = source.query(&table.select).unwrap();
        assert_eq!(
            grid.rows,
            [["1", "sans nom", "NULL"], ["2", "l'une", "NULL"]]
        );
        let keys = source.primary_key(&table).unwrap();
        let sql = delete_row(&table, &grid.columns, &grid.rows[0], &keys).unwrap();
        assert_eq!(sql, "DELETE FROM \"p\" WHERE \"id\" = '1'");
        source.execute(&sql).unwrap();
        assert_eq!(source.query(&table.select).unwrap().rows.len(), 1);
        assert!(delete_row(&table, &grid.columns, &grid.rows[0], &[]).is_err());
    }

    /// Contre un vrai serveur, seulement si `RSDEV_TEST_POSTGRES` en donne l'adresse : la base doit contenir
    /// `enfant(parent_id)` qui référence `parent(id)`, et `double(a, b)` qui référence `cle(b, a)` en deux colonnes.
    #[test]
    fn postgres_relations_when_a_server_is_given() {
        let Ok(address) = std::env::var("RSDEV_TEST_POSTGRES") else {
            return;
        };
        let source = Source::Postgres(Url::parse(&address).expect("adresse"));
        let relations = source.relations().unwrap();
        assert!(relations.contains(&Relation {
            from_table: "enfant".into(),
            from_column: "parent_id".into(),
            to_table: "parent".into(),
            to_column: "id".into(),
        }));
        assert_eq!(
            relations
                .iter()
                .filter(|r| r.from_table == "double")
                .count(),
            2
        );
    }

    /// Contre un vrai serveur, seulement si `RSDEV_TEST_POSTGRES` en donne l'adresse : la base doit contenir
    /// les tables `personnes(id serial, nom, age)` et `cle(a, b, t)` à clé composée (b, a).
    #[test]
    fn postgres_writes_when_a_server_is_given() {
        let Ok(address) = std::env::var("RSDEV_TEST_POSTGRES") else {
            return;
        };
        let source = Source::Postgres(Url::parse(&address).expect("adresse"));
        let tables = source.tables().unwrap();
        let find = |name: &str| tables.iter().find(|t| t.name == name).unwrap().clone();
        let people = find("personnes");
        assert_eq!(source.primary_key(&people).unwrap(), ["id"]);
        assert_eq!(source.primary_key(&find("cle")).unwrap(), ["b", "a"]);
        // Une erreur au milieu annule tout.
        assert!(
            source
                .execute(
                    "INSERT INTO personnes(nom) VALUES ('fantome'); INSERT INTO inconnue VALUES (1)"
                )
                .is_err()
        );
        let before = source.query(&people.select).unwrap().rows.len();
        // Ajouter, modifier une cellule, supprimer.
        let columns = source.query(&people.select).unwrap().columns;
        let sql = insert_row(
            &people,
            &columns,
            &[None, Some("Grace".into()), Some("85".into())],
        );
        assert_eq!(source.execute(&sql).unwrap(), "Exécuté, 1 ligne modifiée");
        let grid = source.query(&people.select).unwrap();
        assert_eq!(grid.rows.len(), before + 1);
        let keys = source.primary_key(&people).unwrap();
        let last = grid.rows.last().unwrap();
        assert_eq!(last[1], "Grace");
        let sql = update_cell(&people, &grid.columns, last, &keys, 2, "86").unwrap();
        source.execute(&sql).unwrap();
        assert_eq!(
            source.query(&people.select).unwrap().rows.last().unwrap()[2],
            "86"
        );
        let sql = update_cell(&people, &grid.columns, last, &keys, 2, "NULL").unwrap();
        source.execute(&sql).unwrap();
        assert_eq!(
            source.query(&people.select).unwrap().rows.last().unwrap()[2],
            "NULL"
        );
        let sql = delete_row(&people, &grid.columns, last, &keys).unwrap();
        source.execute(&sql).unwrap();
        assert_eq!(source.query(&people.select).unwrap().rows.len(), before);
        // Une table à clé composée.
        let cle = find("cle");
        let grid = source.query(&cle.select).unwrap();
        let keys = source.primary_key(&cle).unwrap();
        let sql = update_cell(&cle, &grid.columns, &grid.rows[0], &keys, 2, "l'été").unwrap();
        source.execute(&sql).unwrap();
        assert_eq!(source.query(&cle.select).unwrap().rows[0][2], "l'été");
    }

    /// Contre un vrai serveur, seulement si `RSDEV_TEST_MYSQL` en donne l'adresse : la base doit contenir
    /// `personnes(id auto_increment, nom, age)` et `cle(a, b, t)` à clé composée (b, a).
    #[test]
    fn mssql_reads_and_writes_when_a_server_is_given() {
        let Ok(address) = std::env::var("RSDEV_TEST_MSSQL") else {
            return;
        };
        let source = Source::parse(&address).expect("adresse");
        assert!(matches!(source, Source::Mssql(_)));
        let tables = source.tables().unwrap();
        let find = |name: &str| tables.iter().find(|t| t.name == name).unwrap().clone();
        let people = find("personnes");
        assert_eq!(source.primary_key(&people).unwrap(), ["id"]);
        assert_eq!(source.primary_key(&find("cle")).unwrap(), ["b", "a"]);
        // Lecture seule : une écriture par `query` est refusée, et rien n'est gardé.
        assert!(source.query("DELETE FROM personnes WHERE id = 1").is_err());
        assert!(source.query("SELECT 1; DROP TABLE personnes").is_err());
        let before = source.query(&people.select).unwrap().rows.len();
        assert!(
            source
                .query("WITH c AS (SELECT * FROM personnes) DELETE FROM c")
                .is_err()
                || source.query(&people.select).unwrap().rows.len() == before,
            "une écriture déguisée en WITH ne doit rien garder"
        );
        assert_eq!(
            source.query("SELECT 'a;b' AS x;").unwrap().rows[0][0],
            "a;b"
        );
        // Une erreur au milieu annule tout.
        assert!(
            source
                .execute("INSERT INTO personnes(nom) VALUES (N'fantome'); INSERT INTO inconnue VALUES (1)")
                .is_err()
        );
        assert_eq!(source.query(&people.select).unwrap().rows.len(), before);
        let columns = source.query(&people.select).unwrap().columns;
        assert_eq!(columns, ["id", "nom", "age"]);
        let sql = insert_row(
            &people,
            &columns,
            &[None, Some("Gr\\ace l'été œ".into()), Some("85".into())],
        );
        assert_eq!(source.execute(&sql).unwrap(), "Exécuté, 1 ligne modifiée");
        let grid = source.query(&people.select).unwrap();
        let keys = source.primary_key(&people).unwrap();
        let last = grid.rows.last().unwrap();
        assert_eq!(last[1], "Gr\\ace l'été œ", "Unicode et antislash survivent");
        let sql = update_cell(&people, &grid.columns, last, &keys, 2, "NULL").unwrap();
        source.execute(&sql).unwrap();
        assert_eq!(
            source.query(&people.select).unwrap().rows.last().unwrap()[2],
            "NULL"
        );
        let sql = delete_row(&people, &grid.columns, last, &keys).unwrap();
        source.execute(&sql).unwrap();
        assert_eq!(source.query(&people.select).unwrap().rows.len(), before);
        let cle = find("cle");
        let grid = source.query(&cle.select).unwrap();
        let keys = source.primary_key(&cle).unwrap();
        let sql = update_cell(&cle, &grid.columns, &grid.rows[0], &keys, 2, "l'été").unwrap();
        source.execute(&sql).unwrap();
        assert_eq!(source.query(&cle.select).unwrap().rows[0][2], "l'été");
    }

    #[test]
    fn mysql_reads_and_writes_when_a_server_is_given() {
        let Ok(address) = std::env::var("RSDEV_TEST_MYSQL") else {
            return;
        };
        let source = Source::parse(&address).expect("adresse");
        assert!(matches!(source, Source::Mysql(_)));
        let tables = source.tables().unwrap();
        let find = |name: &str| tables.iter().find(|t| t.name == name).unwrap().clone();
        let people = find("personnes");
        assert_eq!(source.primary_key(&people).unwrap(), ["id"]);
        assert_eq!(source.primary_key(&find("cle")).unwrap(), ["b", "a"]);
        // Lecture seule : une écriture par `query` est refusée.
        assert!(source.query("DELETE FROM personnes WHERE id = 1").is_err());
        assert!(source.query("SELECT 1; DROP TABLE personnes").is_err());
        assert!(
            source
                .query("SELECT 1; COMMIT; DROP TABLE personnes")
                .is_err()
        );
        assert_eq!(
            source.query("SELECT 'a;b' AS x;").unwrap().rows[0][0],
            "a;b"
        );
        // Une erreur au milieu annule tout (la table `personnes` n'a pas de DDL ici).
        let before = source.query(&people.select).unwrap().rows.len();
        assert!(
            source
                .execute(
                    "INSERT INTO personnes(nom) VALUES ('fantome'); INSERT INTO inconnue VALUES (1)"
                )
                .is_err()
        );
        assert_eq!(source.query(&people.select).unwrap().rows.len(), before);
        let columns = source.query(&people.select).unwrap().columns;
        let sql = insert_row(
            &people,
            &columns,
            &[None, Some("Gr\\ace l'été".into()), Some("85".into())],
        );
        assert_eq!(source.execute(&sql).unwrap(), "Exécuté, 1 ligne modifiée");
        let grid = source.query(&people.select).unwrap();
        let keys = source.primary_key(&people).unwrap();
        let last = grid.rows.last().unwrap();
        assert_eq!(last[1], "Gr\\ace l'été", "l'antislash survit à l'écriture");
        let sql = update_cell(&people, &grid.columns, last, &keys, 2, "NULL").unwrap();
        source.execute(&sql).unwrap();
        assert_eq!(
            source.query(&people.select).unwrap().rows.last().unwrap()[2],
            "NULL"
        );
        let sql = delete_row(&people, &grid.columns, last, &keys).unwrap();
        source.execute(&sql).unwrap();
        assert_eq!(source.query(&people.select).unwrap().rows.len(), before);
        let cle = find("cle");
        let grid = source.query(&cle.select).unwrap();
        let keys = source.primary_key(&cle).unwrap();
        let sql = update_cell(&cle, &grid.columns, &grid.rows[0], &keys, 2, "l'été").unwrap();
        source.execute(&sql).unwrap();
        assert_eq!(source.query(&cle.select).unwrap().rows[0][2], "l'été");
    }

    #[test]
    fn a_grid_exports_to_csv_and_json() {
        let grid = Grid {
            columns: vec!["id".into(), "nom".into(), "note".into(), "prix".into()],
            rows: vec![
                vec![
                    "1".into(),
                    "Ada, \"la comtesse\"".into(),
                    "NULL".into(),
                    "1.5".into(),
                ],
                vec![
                    "007".into(),
                    "ligne\nsuivante".into(),
                    "ok".into(),
                    "1.50".into(),
                ],
            ],
            truncated: false,
        };
        assert_eq!(
            grid.to_csv(),
            "id,nom,note,prix\r\n1,\"Ada, \"\"la comtesse\"\"\",,1.5\r\n007,\"ligne\nsuivante\",ok,1.50\r\n"
        );
        let json: serde_json::Value = serde_json::from_str(&grid.to_json()).unwrap();
        assert_eq!(json[0]["id"], 1);
        assert_eq!(json[0]["nom"], "Ada, \"la comtesse\"");
        assert!(json[0]["note"].is_null());
        assert_eq!(json[0]["prix"], 1.5);
        assert_eq!(json[1]["id"], "007");
        assert_eq!(json[1]["prix"], "1.50");
        assert_eq!(Grid::default().to_json(), "[]");
    }

    #[test]
    fn mass_changes_need_a_where() {
        assert!(check_write("DELETE FROM t").is_err());
        assert!(check_write("update t set a = 1; select 1").is_err());
        assert!(check_write("DELETE FROM t WHERE id = 1").is_ok());
        assert!(check_write("DELETE FROM t WHERE true").is_ok());
        assert!(check_write("INSERT INTO t VALUES (';delete')").is_ok());
        assert!(is_read(" (SELECT 1)") && is_read("pragma x") && !is_read("drop table t"));
    }

    #[test]
    fn only_the_statement_own_where_counts() {
        // Le WHERE d'une sous-requête, d'une chaîne ou d'un commentaire ne protège pas la table.
        assert!(check_write("UPDATE t SET a = (SELECT max(x) FROM y WHERE y.k = 1)").is_err());
        assert!(check_write("UPDATE t SET note = 'where'").is_err());
        assert!(check_write("DELETE FROM t -- keep where").is_err());
        assert!(check_write("DELETE FROM t /* where */").is_err());
        assert!(check_write("WITH x AS (SELECT 1 WHERE true) DELETE FROM t").is_err());
        assert!(check_write("WITH x AS (SELECT 1) DELETE FROM t WHERE id IN (SELECT 1)").is_ok());
        assert!(check_write("UPDATE t SET a = 1 WHERE id = (SELECT 1)").is_ok());
        // Une mise à jour en cas de doublon n'est pas un UPDATE de toute la table.
        assert!(
            check_write("INSERT INTO t VALUES (1) ON CONFLICT (id) DO UPDATE SET a = 2").is_ok()
        );
    }

    #[test]
    fn comments_and_quotes_do_not_change_the_split() {
        // L'apostrophe du commentaire n'ouvre pas de chaîne : le second DELETE reste une instruction à part.
        let sql = "-- l'ancien code\nDELETE FROM t WHERE id = 1; DELETE FROM u";
        assert_eq!(split(sql).len(), 2);
        assert!(check_write(sql).is_err());
        assert_eq!(split("SELECT 1; -- fin\n").len(), 1);
        assert_eq!(split("SELECT 1; /* a;b */ SELECT 2").len(), 2);
        assert_eq!(split("SELECT `a;b`, [c;d], 'e;f', \"g;h\" FROM t").len(), 1);
        assert_eq!(
            split("CREATE FUNCTION f() RETURNS int AS $$ SELECT 1; $$ LANGUAGE sql; SELECT $1")
                .len(),
            2
        );
        assert_eq!(split("SELECT 'l''été; ici'").len(), 1);
        // Une lecture précédée d'un commentaire reste une lecture.
        assert!(is_read("-- les clients\nSELECT * FROM clients"));
        assert!(is_read("/* note */ (SELECT 1)"));
        assert_eq!(first_word("  \n-- a\n/* b */ Update t"), "update");
    }

    #[test]
    fn nothing_can_be_written_or_run() {
        let (_dir, path) = database();
        assert!(query(&path, "DELETE FROM \"a b\"").is_err());
        assert!(query(&path, " .shell echo").is_err());
        assert!(query(&path, "SELECT 1;\n.shell echo").is_err());
        assert_eq!(query(&path, &select_all("a b")).unwrap().rows.len(), 2);
    }

    #[test]
    fn addresses_come_from_env_files_without_showing_passwords() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join(".env"),
            "# DATABASE_URL=postgres://x@y/z\nAUTRE=1\n\
             export DATABASE_URL=\"postgresql://bob:secret@db.example:6000/shop?schema=public\"\n\
             MYSQL_URL='mysql://root:hunter2@127.0.0.1:3307/app'\n",
        )
        .unwrap();
        let found = found_in(dir.path());
        let names: Vec<String> = found.iter().map(|f| f.source.name()).collect();
        assert_eq!(
            names,
            ["bob@db.example:6000/shop", "root@127.0.0.1:3307/app"]
        );
        let shown = format!("{found:?}");
        assert!(!shown.contains("secret") && !shown.contains("hunter2"));
    }

    #[test]
    fn a_csv_is_read_with_quotes_separators_and_line_breaks() {
        let (header, rows) = parse_csv("\u{feff}nom;age;note\r\nAda;36;\"a; b\"\r\n\"Al \"\"X\"\"\";41;\"ligne 1\nligne 2\"\r\n\r\n").unwrap();
        assert_eq!(header, ["nom", "age", "note"]);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0], ["Ada", "36", "a; b"]);
        assert_eq!(rows[1], ["Al \"X\"", "41", "ligne 1\nligne 2"]);
        // La virgule et la tabulation sont reconnues aussi.
        assert_eq!(parse_csv("a,b\n1,2").unwrap().0, ["a", "b"]);
        assert_eq!(parse_csv("a\tb\n1\t2").unwrap().1[0], ["1", "2"]);
        // Sans retour à la ligne final.
        assert_eq!(parse_csv("a,b\n1,2").unwrap().1.len(), 1);
        assert!(parse_csv("").is_err());
        assert!(parse_csv("a,b\n\"1,2").is_err());
        assert!(parse_csv("a,\n1,2").is_err());
    }

    #[test]
    fn a_csv_becomes_inserts_checked_against_the_tables_columns() {
        let table = Table {
            name: "personnes".into(),
            select: "SELECT * FROM \"personnes\"".into(),
            ident: "\"personnes\"".into(),
            escape_backslash: false,
            national: false,
        };
        let columns = vec!["id".to_owned(), "nom".to_owned(), "age".to_owned()];
        let (header, rows) = parse_csv("NOM,age\nO'Brien,\nAda,36").unwrap();
        let sql = import_sql(&table, &columns, &header, &rows).unwrap();
        assert_eq!(
            sql,
            "INSERT INTO \"personnes\" (\"nom\", \"age\") VALUES ('O''Brien', NULL);\nINSERT INTO \"personnes\" (\"nom\", \"age\") VALUES ('Ada', '36')"
        );
        // Une colonne inconnue, une ligne trop courte, un doublon, rien à importer.
        let (h, r) = parse_csv("nom,inconnue\nA,B").unwrap();
        assert!(
            import_sql(&table, &columns, &h, &r)
                .unwrap_err()
                .contains("inconnue")
        );
        let (h, r) = parse_csv("nom,age\nA").unwrap();
        assert!(
            import_sql(&table, &columns, &h, &r)
                .unwrap_err()
                .contains("Ligne 2")
        );
        let (h, r) = parse_csv("nom,NOM\nA,B").unwrap();
        assert!(
            import_sql(&table, &columns, &h, &r)
                .unwrap_err()
                .contains("double")
        );
        assert!(import_sql(&table, &columns, &["nom".into()], &[]).is_err());
    }

    #[test]
    fn an_imported_csv_lands_in_sqlite_in_one_block() {
        let dir = std::env::temp_dir().join(format!("kiln-csv-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("t.db");
        let _ = std::fs::remove_file(&file);
        let source = Source::Sqlite(file);
        source
            .execute("CREATE TABLE p (id INTEGER PRIMARY KEY, nom TEXT, age INTEGER)")
            .unwrap();
        let table = Table {
            name: "p".into(),
            select: "SELECT * FROM \"p\"".into(),
            ident: "\"p\"".into(),
            escape_backslash: false,
            national: false,
        };
        let columns = vec!["id".to_owned(), "nom".to_owned(), "age".to_owned()];
        let (h, r) = parse_csv("nom;age\nAda;36\n\"Al; \"\"B\"\"\";\n").unwrap();
        let sql = import_sql(&table, &columns, &h, &r).unwrap();
        source.execute(&sql).unwrap();
        let grid = source
            .query("SELECT id, nom, age FROM p ORDER BY id")
            .unwrap();
        assert_eq!(grid.rows.len(), 2);
        assert_eq!(grid.rows[0][1], "Ada");
        assert_eq!(grid.rows[1][1], "Al; \"B\"");
        assert_eq!(grid.rows[1][2], "NULL");
    }

    #[test]
    fn tables_are_laid_out_in_columns_by_references() {
        let tables: Vec<String> = ["commandes", "lignes", "clients", "pays", "seul"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        let rel = |a: &str, b: &str| Relation {
            from_table: a.into(),
            from_column: "x".into(),
            to_table: b.into(),
            to_column: "id".into(),
        };
        // lignes -> commandes -> clients -> pays ; une table sans relation ; une auto-référence ignorée.
        let relations = vec![
            rel("lignes", "commandes"),
            rel("commandes", "clients"),
            rel("clients", "pays"),
            rel("clients", "clients"),
            rel("absente", "pays"),
        ];
        let placed = layout(&tables, &relations);
        let layer = |t: &str| placed.iter().find(|p| p.table == t).unwrap().layer;
        assert_eq!(layer("lignes"), 0);
        assert_eq!(layer("seul"), 0);
        assert_eq!(layer("commandes"), 1);
        assert_eq!(layer("clients"), 2);
        assert_eq!(layer("pays"), 3);
        // Deux tables d'une même colonne n'ont pas la même ligne.
        let first: Vec<usize> = placed
            .iter()
            .filter(|p| p.layer == 0)
            .map(|p| p.row)
            .collect();
        assert_eq!(first.len(), 2);
        assert_ne!(first[0], first[1]);
        // Un cycle ne fait pas boucler.
        let cycle = layout(
            &["a".to_owned(), "b".to_owned()],
            &[rel("a", "b"), rel("b", "a")],
        );
        assert_eq!(cycle.len(), 2);
    }

    #[test]
    fn foreign_keys_are_read_from_sqlite() {
        let dir = std::env::temp_dir().join(format!("kiln-fk-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("fk.db");
        let _ = std::fs::remove_file(&file);
        let source = Source::Sqlite(file);
        source
            .execute(
                "CREATE TABLE pays (id INTEGER PRIMARY KEY, nom TEXT); \
                 CREATE TABLE clients (id INTEGER PRIMARY KEY, pays_id INTEGER REFERENCES pays(id)); \
                 CREATE TABLE commandes (id INTEGER PRIMARY KEY, client_id INTEGER, \
                   FOREIGN KEY (client_id) REFERENCES clients(id))",
            )
            .unwrap();
        let relations = source.relations().unwrap();
        assert_eq!(relations.len(), 2);
        assert!(relations.contains(&Relation {
            from_table: "clients".into(),
            from_column: "pays_id".into(),
            to_table: "pays".into(),
            to_column: "id".into(),
        }));
        assert!(
            relations
                .iter()
                .any(|r| r.from_table == "commandes" && r.to_table == "clients")
        );
    }
}

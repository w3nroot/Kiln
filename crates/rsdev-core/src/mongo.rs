//! Un serveur MongoDB, en lecture seule : les collections se parcourent comme des tables, et la zone de requête
//! comprend `db.collection.find({filtre}).limit(n)`.
//!
//! Chaque requête ouvre sa connexion. Les colonnes sont les clés de premier niveau des documents rencontrés ;
//! une valeur imbriquée s'affiche en JSON.

use std::{fmt, time::Duration};

use mongodb::{
    bson::{Bson, Document},
    options::ClientOptions,
    sync::Client,
};

use crate::database::{Grid, MAX_ROWS, Table};

const MAX_CELL: usize = 2000;
const MAX_COLUMNS: usize = 60;

/// Une adresse `mongodb://` ou `mongodb+srv://`. Elle peut porter un mot de passe : elle ne s'affiche jamais.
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
        let rest = text
            .strip_prefix("mongodb://")
            .or_else(|| text.strip_prefix("mongodb+srv://"))?;
        (!rest.is_empty() && !rest.contains(char::is_whitespace)).then(|| Self(text.to_owned()))
    }

    /// `utilisateur@serveur/base`, sans le mot de passe.
    pub fn label(&self) -> String {
        let rest = self.0.split_once("://").map_or("", |(_, rest)| rest);
        let (credentials, place) = rest.rsplit_once('@').unwrap_or(("", rest));
        let user = credentials.split(':').next().filter(|u| !u.is_empty());
        let place = place.split('?').next().unwrap_or(place);
        match user {
            Some(user) => format!("{user}@{place}"),
            None => place.to_owned(),
        }
    }

    /// La base de l'adresse, sinon `test`.
    fn database_name(&self) -> String {
        let rest = self.0.split_once("://").map_or("", |(_, rest)| rest);
        let place = rest.rsplit_once('@').map_or(rest, |(_, place)| place);
        place
            .split('?')
            .next()
            .and_then(|p| p.split_once('/'))
            .map(|(_, name)| name.to_owned())
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| "test".into())
    }

    fn connect(&self) -> Result<Client, String> {
        let mut options = ClientOptions::parse(&self.0)
            .run()
            .map_err(|e| e.to_string())?;
        options.connect_timeout = Some(Duration::from_secs(5));
        options.server_selection_timeout = Some(Duration::from_secs(5));
        Client::with_options(options).map_err(|e| e.to_string())
    }

    pub fn tables(&self) -> Result<Vec<Table>, String> {
        let client = self.connect()?;
        let mut names = client
            .database(&self.database_name())
            .list_collection_names()
            .run()
            .map_err(|e| e.to_string())?;
        names.sort();
        Ok(names
            .into_iter()
            .filter(|name| !name.starts_with("system."))
            .map(|name| Table {
                select: format!("db.{name}.find({{}})"),
                ident: name.clone(),
                escape_backslash: false,
                national: false,
                name,
            })
            .collect())
    }

    /// Exécute `db.collection.find({filtre}).limit(n)` (ou le seul nom d'une collection).
    pub fn query(&self, text: &str) -> Result<Grid, String> {
        let find = Find::parse(text)?;
        let client = self.connect()?;
        let collection = client
            .database(&self.database_name())
            .collection::<Document>(&find.collection);
        let wanted = find.limit.unwrap_or(MAX_ROWS).min(MAX_ROWS);
        let cursor = collection
            .find(find.filter)
            .limit(i64::try_from(wanted + 1).unwrap_or(i64::MAX))
            .run()
            .map_err(|e| e.to_string())?;
        let mut documents = Vec::new();
        for document in cursor {
            documents.push(document.map_err(|e| e.to_string())?);
        }
        let truncated = documents.len() > wanted;
        documents.truncate(wanted);
        Ok(grid(&documents, truncated))
    }

    /// MongoDB reste en lecture seule dans Kiln.
    pub fn execute(&self, _: &str) -> Result<String, String> {
        Err("MongoDB est en lecture seule dans Kiln".into())
    }

    pub fn primary_key(&self, _: &Table) -> Result<Vec<String>, String> {
        Err("MongoDB est en lecture seule dans Kiln".into())
    }
}

/// Une lecture comprise : la collection, le filtre et le nombre de documents voulus.
#[derive(Debug, PartialEq)]
struct Find {
    collection: String,
    filter: Document,
    limit: Option<usize>,
}

impl Find {
    fn parse(text: &str) -> Result<Self, String> {
        let text = text.trim().trim_end_matches(';').trim();
        let text = text.strip_prefix("db.").unwrap_or(text);
        let Some((collection, call)) = text.split_once(".find(") else {
            // Le seul nom d'une collection.
            return if is_name(text) {
                Ok(Self {
                    collection: text.to_owned(),
                    filter: Document::new(),
                    limit: None,
                })
            } else {
                Err("écrivez db.collection.find({…}) ou le nom d'une collection".into())
            };
        };
        if !is_name(collection) {
            return Err(format!("nom de collection illisible : {collection}"));
        }
        let (arguments, rest) = balanced(call)?;
        let filter = if arguments.trim().is_empty() {
            Document::new()
        } else {
            let json: serde_json::Value = serde_json::from_str(arguments.trim())
                .map_err(|e| format!("filtre JSON illisible : {e}"))?;
            match Bson::try_from(json).map_err(|e| e.to_string())? {
                Bson::Document(document) => document,
                _ => return Err("le filtre doit être un objet".into()),
            }
        };
        let rest = rest.trim();
        let limit = match rest.strip_prefix(".limit(") {
            Some(tail) => {
                let (n, after) = balanced(tail)?;
                if !after.trim().is_empty() {
                    return Err(format!("reste illisible : {}", after.trim()));
                }
                Some(n.trim().parse().map_err(|_| "limit() veut un nombre")?)
            }
            None if rest.is_empty() => None,
            None => return Err(format!("reste illisible : {rest}")),
        };
        Ok(Self {
            collection: collection.to_owned(),
            filter,
            limit,
        })
    }
}

fn is_name(text: &str) -> bool {
    !text.is_empty()
        && text
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | '.'))
}

/// Le texte jusqu'à la parenthèse fermante qui équilibre celle déjà ouverte, et ce qui suit.
fn balanced(text: &str) -> Result<(&str, &str), String> {
    let (mut depth, mut quoted, mut escaped) = (1usize, false, false);
    for (index, c) in text.char_indices() {
        if quoted {
            match (escaped, c) {
                (true, _) => escaped = false,
                (false, '\\') => escaped = true,
                (false, '"') => quoted = false,
                _ => {}
            }
            continue;
        }
        match c {
            '"' => quoted = true,
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth == 0 {
                    return Ok((&text[..index], &text[index + 1..]));
                }
            }
            _ => {}
        }
    }
    Err("parenthèse non refermée".into())
}

fn grid(documents: &[Document], truncated: bool) -> Grid {
    let mut columns: Vec<String> = Vec::new();
    for document in documents {
        for key in document.keys() {
            if columns.len() < MAX_COLUMNS && !columns.contains(key) {
                columns.push(key.clone());
            }
        }
    }
    // `_id` d'abord, comme dans tous les outils MongoDB.
    if let Some(position) = columns.iter().position(|c| c == "_id") {
        let id = columns.remove(position);
        columns.insert(0, id);
    }
    let rows = documents
        .iter()
        .map(|document| {
            columns
                .iter()
                .map(|key| document.get(key).map(show).unwrap_or_default())
                .collect()
        })
        .collect();
    Grid {
        columns,
        rows,
        truncated,
    }
}

/// Une valeur pour la grille : le texte tel quel, le reste en JSON.
fn show(value: &Bson) -> String {
    let text = match value {
        Bson::String(text) => text.clone(),
        Bson::ObjectId(id) => id.to_hex(),
        Bson::Null => "NULL".into(),
        Bson::Int32(n) => n.to_string(),
        Bson::Int64(n) => n.to_string(),
        Bson::Double(n) => n.to_string(),
        Bson::Boolean(b) => b.to_string(),
        other => other.clone().into_relaxed_extjson().to_string(),
    };
    match text.char_indices().nth(MAX_CELL) {
        Some((end, _)) => format!("{}…", &text[..end]),
        None => text,
    }
}

#[cfg(test)]
mod tests {
    use mongodb::bson::doc;

    use super::*;

    #[test]
    fn urls_are_recognised_and_never_show_their_password() {
        let url = Url::parse("mongodb://ada:secret@db.local:27017/essai?authSource=admin").unwrap();
        assert_eq!(url.label(), "ada@db.local:27017/essai");
        assert!(!format!("{url:?}").contains("secret"));
        assert_eq!(url.database_name(), "essai");
        assert_eq!(
            Url::parse("mongodb://localhost").unwrap().database_name(),
            "test"
        );
        assert!(Url::parse("postgres://x").is_none());
        assert!(Url::parse("mongodb://").is_none());
    }

    #[test]
    fn find_calls_are_read() {
        let find = Find::parse(r#"db.gens.find({"nom": "Ada (1)"}).limit(5);"#).unwrap();
        assert_eq!(find.collection, "gens");
        assert_eq!(find.filter, doc! {"nom": "Ada (1)"});
        assert_eq!(find.limit, Some(5));
        let all = Find::parse("gens").unwrap();
        assert_eq!((all.collection.as_str(), all.limit), ("gens", None));
        assert_eq!(
            Find::parse("db.gens.find()").unwrap().filter,
            Document::new()
        );
        assert!(Find::parse("db.gens.find({").is_err());
        assert!(Find::parse("db.gens.drop()").is_err());
        assert!(Find::parse("db.gens.find({}).sort({a:1})").is_err());
    }

    #[test]
    fn documents_become_a_grid_with_id_first() {
        let grid = grid(
            &[
                doc! {"nom": "Ada", "_id": 1, "adresse": {"ville": "Londres"}},
                doc! {"_id": 2, "age": 41, "nom": "Alan"},
            ],
            false,
        );
        assert_eq!(grid.columns, ["_id", "nom", "adresse", "age"]);
        assert_eq!(grid.rows[0], ["1", "Ada", r#"{"ville":"Londres"}"#, ""]);
        assert_eq!(grid.rows[1], ["2", "Alan", "", "41"]);
    }

    /// Contre un vrai serveur : `RSDEV_TEST_MONGO=mongodb://…/base` (une base jetable où `gens` a trois documents).
    #[test]
    fn mongo_reads_when_a_server_is_given() {
        let Ok(address) = std::env::var("RSDEV_TEST_MONGO") else {
            return;
        };
        let url = Url::parse(&address).expect("adresse MongoDB");
        let tables = url.tables().unwrap();
        assert!(tables.iter().any(|t| t.name == "gens"), "{tables:?}");
        let all = url.query("db.gens.find({})").unwrap();
        assert_eq!(all.rows.len(), 3);
        assert_eq!(all.columns[0], "_id");
        let ville = all.columns.iter().position(|c| c == "adresse").unwrap();
        assert!(all.rows.iter().any(|r| r[ville].contains("Londres")));
        let one = url.query(r#"db.gens.find({"nom": "Alan"})"#).unwrap();
        assert_eq!(one.rows.len(), 1);
        let limited = url.query("gens").unwrap();
        assert_eq!(limited.rows.len(), 3);
        let two = url.query("db.gens.find({}).limit(2)").unwrap();
        assert_eq!((two.rows.len(), two.truncated), (2, true));
        assert!(url.query("db.gens.find({").is_err());
        assert!(url.execute("db.gens.deleteMany({})").is_err());
        assert_eq!(url.query("db.gens.find({})").unwrap().rows.len(), 3);
    }
}

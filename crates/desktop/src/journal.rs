//! What happened in front of the camera: a database on this computer, beside its pictures and
//! sounds.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use gtk::glib;
use rusqlite::types::{FromSql, FromSqlError, FromSqlResult, ToSqlOutput, ValueRef};
use rusqlite::{Connection, Row, ToSql, named_params, params};
use tapo_stream::cloud::{Movement, MovementKind};

use crate::i18n::tr;

pub type Result<T> = std::result::Result<T, Error>;
pub type Error = Box<dyn std::error::Error + Send + Sync>;

/// How long to wait for another Judas that is writing.
const PATIENCE: Duration = Duration::from_secs(5);

const SCHEMA: &str = "
    CREATE TABLE IF NOT EXISTS entries (
        id INTEGER PRIMARY KEY,
        time INTEGER NOT NULL,
        kind TEXT NOT NULL,
        text TEXT NOT NULL,
        -- The text without capitals and accents, to search in.
        words TEXT NOT NULL,
        picture TEXT,
        sound TEXT,
        battery INTEGER
    );
    CREATE INDEX IF NOT EXISTS entries_by_time ON entries (time);
    -- The window and `--events` can both receive the same movement.
    CREATE UNIQUE INDEX IF NOT EXISTS movements_once ON entries (time, kind)
        WHERE kind IN ('movement', 'animal', 'person');";

const MATCHES: &str = "
    FROM entries
    WHERE time >= :since
      AND (:kinds = '' OR instr(:kinds, kind) > 0)
      AND NOT EXISTS (SELECT 1 FROM json_each(:words) WHERE instr(words, value) = 0)";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Movement,
    Animal,
    Person,
    /// The camera was opened for a moment.
    Look,
    Note,
}

impl Kind {
    const ALL: [Self; 5] = [
        Self::Movement,
        Self::Animal,
        Self::Person,
        Self::Look,
        Self::Note,
    ];
    pub const MOVEMENTS: &[Self] = &[Self::Movement, Self::Animal, Self::Person];

    fn code(self) -> &'static str {
        match self {
            Self::Movement => "movement",
            Self::Animal => "animal",
            Self::Person => "person",
            Self::Look => "look",
            Self::Note => "note",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Movement => tr("Movement"),
            Self::Animal => tr("Animal"),
            Self::Person => tr("Person"),
            Self::Look => tr("Look"),
            Self::Note => tr("Note"),
        }
    }
}

impl From<MovementKind> for Kind {
    fn from(kind: MovementKind) -> Self {
        match kind {
            MovementKind::Unknown => Self::Movement,
            MovementKind::Pet => Self::Animal,
            MovementKind::Person => Self::Person,
        }
    }
}

impl ToSql for Kind {
    fn to_sql(&self) -> rusqlite::Result<ToSqlOutput<'_>> {
        Ok(self.code().into())
    }
}

impl FromSql for Kind {
    fn column_result(value: ValueRef<'_>) -> FromSqlResult<Self> {
        let code = value.as_str()?;
        Self::ALL
            .into_iter()
            .find(|kind| kind.code() == code)
            .ok_or(FromSqlError::InvalidType)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// In milliseconds since 1970.
    pub time: i64,
    pub kind: Kind,
    pub text: String,
    pub picture: Option<PathBuf>,
    pub sound: Option<PathBuf>,
    /// What was left in the camera's battery, in percent.
    pub battery: Option<u8>,
}

impl Entry {
    pub fn new(time: i64, kind: Kind) -> Self {
        Self {
            time,
            kind,
            text: String::new(),
            picture: None,
            sound: None,
            battery: None,
        }
    }

    fn read(row: &Row<'_>) -> rusqlite::Result<Self> {
        let path = |name| -> rusqlite::Result<_> {
            let path: Option<String> = row.get(name)?;
            Ok(path.map(PathBuf::from))
        };
        Ok(Self {
            time: row.get("time")?,
            kind: row.get("kind")?,
            text: row.get("text")?,
            picture: path("picture")?,
            sound: path("sound")?,
            battery: row.get("battery")?,
        })
    }
}

/// What to look for; everything by default.
#[derive(Debug, Clone, Default)]
pub struct Search {
    /// All of these words, in any order.
    pub text: String,
    /// One of these, or any when empty.
    pub kinds: &'static [Kind],
    pub since: i64,
}

/// Some of the entries, the newest first.
#[derive(Debug, PartialEq, Eq)]
pub struct Page {
    pub entries: Vec<Entry>,
    /// From 0.
    pub number: usize,
    /// At least 1, even when nothing was found.
    pub count: usize,
    pub total: usize,
}

pub struct Journal(Connection);

impl Journal {
    pub fn open() -> Result<Self> {
        let folder = folder();
        fs::create_dir_all(&folder)?;
        Self::with(Connection::open(folder.join("journal.db"))?)
    }

    fn with(connection: Connection) -> Result<Self> {
        connection.busy_timeout(PATIENCE)?;
        connection.execute_batch(SCHEMA)?;
        Ok(Self(connection))
    }

    /// Returns the entry's number.
    pub fn add(&self, entry: &Entry) -> Result<i64> {
        let path = |path: &Option<PathBuf>| path.as_ref().map(|path| path.display().to_string());
        self.0.execute(
            "INSERT INTO entries (time, kind, text, words, picture, sound, battery)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                entry.time,
                entry.kind,
                entry.text,
                fold(&entry.text),
                path(&entry.picture),
                path(&entry.sound),
                entry.battery,
            ],
        )?;
        Ok(self.0.last_insert_rowid())
    }

    /// Adds the movements that are not there yet.
    pub fn add_movements(&mut self, movements: &[Movement]) -> Result<()> {
        let transaction = self.0.transaction()?;
        for movement in movements {
            transaction.execute(
                "INSERT OR IGNORE INTO entries (time, kind, text, words) VALUES (?1, ?2, '', '')",
                params![movement.time, Kind::from(movement.kind)],
            )?;
        }
        Ok(transaction.commit()?)
    }

    /// Says what the entry `id` was about.
    pub fn describe(&self, id: i64, text: &str) -> Result<()> {
        let changed = self.0.execute(
            "UPDATE entries SET text = ?2, words = ?3 WHERE id = ?1",
            params![id, text, fold(text)],
        )?;
        if changed == 0 {
            return Err(format!("there is no entry {id}").into());
        }
        Ok(())
    }

    /// When the last known movement happened.
    pub fn last_movement(&self) -> Result<Option<i64>> {
        Ok(self.0.query_row(
            "SELECT max(time) FROM entries WHERE kind IN ('movement', 'animal', 'person')",
            [],
            |row| row.get(0),
        )?)
    }

    /// The page `number` of what was found, or the last one when there are fewer.
    pub fn page(&self, search: &Search, number: usize, size: usize) -> Result<Page> {
        let words = fold(&search.text);
        let words = serde_json::to_string(&words.split_whitespace().collect::<Vec<_>>())?;
        let kinds: Vec<_> = search.kinds.iter().map(|kind| kind.code()).collect();
        let kinds = kinds.join(" ");
        let total: usize = self.0.query_row(
            &format!("SELECT count(*) {MATCHES}"),
            named_params! { ":since": search.since, ":kinds": kinds, ":words": words },
            |row| row.get(0),
        )?;
        let count = total.div_ceil(size).max(1);
        let number = number.min(count - 1);
        let mut statement = self.0.prepare(&format!(
            "SELECT * {MATCHES} ORDER BY time DESC, id DESC LIMIT :size OFFSET :start"
        ))?;
        let entries = statement
            .query_map(
                named_params! {
                    ":since": search.since, ":kinds": kinds, ":words": words,
                    ":size": size, ":start": number * size,
                },
                Entry::read,
            )?
            .collect::<rusqlite::Result<_>>()?;
        Ok(Page {
            entries,
            number,
            count,
            total,
        })
    }
}

/// Where the pictures and sounds of the journal go.
pub fn media_folder() -> PathBuf {
    folder().join("media")
}

fn folder() -> PathBuf {
    glib::user_data_dir().join("judas")
}

/// `text` without capitals and accents, so that « poulette rentree » finds « Poulette rentrée ».
fn fold(text: &str) -> String {
    glib::normalize(text, glib::NormalizeMode::All)
        .chars()
        .filter(|letter| !('\u{300}'..='\u{36f}').contains(letter))
        .flat_map(char::to_lowercase)
        .collect()
}

/// Whether the file of an entry is still there.
pub fn existing(path: Option<&PathBuf>) -> Option<&Path> {
    path.map(PathBuf::as_path).filter(|path| path.exists())
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn journal() -> Journal {
        Journal::with(Connection::open_in_memory().unwrap()).unwrap()
    }

    fn note(time: i64, text: &str) -> Entry {
        Entry {
            text: text.to_owned(),
            ..Entry::new(time, Kind::Note)
        }
    }

    fn found(journal: &Journal, text: &str) -> Vec<i64> {
        let search = Search {
            text: text.to_owned(),
            ..Search::default()
        };
        let page = journal.page(&search, 0, 20).unwrap();
        page.entries.iter().map(|entry| entry.time).collect()
    }

    #[test]
    fn keeps_a_look_with_its_picture_and_sound() {
        let journal = journal();
        let mut look = Entry {
            picture: Some("/media/a.jpg".into()),
            sound: Some("/media/a.wav".into()),
            battery: Some(19),
            ..Entry::new(5, Kind::Look)
        };
        let id = journal.add(&look).unwrap();
        journal.describe(id, "Poulette est levée").unwrap();
        look.text = "Poulette est levée".to_owned();
        let page = journal.page(&Search::default(), 0, 20).unwrap();
        assert_eq!(page.entries, [look]);
        assert!(journal.describe(id + 1, "").is_err());
    }

    #[test]
    fn keeps_a_movement_only_once() {
        let mut journal = journal();
        assert_eq!(journal.last_movement().unwrap(), None);
        let movement = |time| Movement {
            time,
            kind: MovementKind::Unknown,
            title: String::new(),
        };
        journal.add_movements(&[movement(1), movement(2)]).unwrap();
        journal.add_movements(&[movement(2), movement(3)]).unwrap();
        journal.add(&note(9, "")).unwrap();
        assert_eq!(journal.last_movement().unwrap(), Some(3));
        assert_eq!(found(&journal, ""), [9, 3, 2, 1]);
    }

    #[test]
    fn finds_words_without_minding_accents_and_capitals() {
        let journal = journal();
        journal.add(&note(1, "Poulette est rentrée")).unwrap();
        journal.add(&note(2, "Cocotte est sortie à 100 %")).unwrap();
        assert_eq!(found(&journal, "RENTREE poulette"), [1]);
        assert_eq!(found(&journal, "est"), [2, 1]);
        assert_eq!(found(&journal, "%"), [2]);
        assert!(found(&journal, "poulette sortie").is_empty());
    }

    #[test]
    fn filters_by_kind_and_date() {
        let journal = journal();
        for (time, kind) in [(1, Kind::Look), (2, Kind::Animal), (3, Kind::Look)] {
            journal.add(&Entry::new(time, kind)).unwrap();
        }
        let times = |kinds, since| {
            let search = Search {
                kinds,
                since,
                ..Search::default()
            };
            let page = journal.page(&search, 0, 20).unwrap();
            page.entries
                .iter()
                .map(|entry| entry.time)
                .collect::<Vec<_>>()
        };
        assert_eq!(times(&[Kind::Look], 0), [3, 1]);
        assert_eq!(times(Kind::MOVEMENTS, 0), [2]);
        assert_eq!(times(&[], 2), [3, 2]);
    }

    #[test]
    fn cuts_what_was_found_into_pages() {
        let journal = journal();
        for time in 0..45 {
            journal.add(&note(time, "poule")).unwrap();
        }
        let last = journal.page(&Search::default(), 2, 20).unwrap();
        assert_eq!((last.number, last.count, last.total), (2, 3, 45));
        assert_eq!(last.entries.len(), 5);
        assert_eq!(last.entries[0].time, 4);
        assert_eq!(journal.page(&Search::default(), 9, 20).unwrap(), last);
        let nothing = Search {
            text: "cheval".to_owned(),
            ..Search::default()
        };
        let empty = journal.page(&nothing, 0, 20).unwrap();
        assert_eq!((empty.number, empty.count, empty.total), (0, 1, 0));
    }
}

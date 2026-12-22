//! What metamuse has gathered about each artist and album, kept so that a
//! page opens with it, and numbered so that a synced copy can follow it.
//!
//! A row holds the latest answer alone, "nothing" included, with the number it
//! was stored under. A copy asks for the rows numbered after its position, a
//! page at a time and lowest first: a row stored again while it reads takes a
//! higher number, and so is met later rather than missed.
//!
//! Numbers fall into eras, one for each time a server starts writing, each
//! with a random mark. A database restored from a backup hands out again the
//! numbers it had given since, but in a new era, so a position from the lost
//! one is recognised and its holder starts from the beginning.

use rusqlite::{Connection, OptionalExtension, Row, params};

use crate::db::connection::DbError;
use crate::remote::metamuse::{ASKS, Gathered};

pub(crate) const GATHERED_TABLES: &str = "
    CREATE TABLE IF NOT EXISTS gathered (
        kind      TEXT NOT NULL,
        uid       TEXT NOT NULL,
        body      TEXT NOT NULL,
        complete  INTEGER NOT NULL,
        asked_at  INTEGER NOT NULL,
        -- 0 while there is nothing to say of it but that it was asked.
        seq       INTEGER NOT NULL,
        -- The question it was last asked by, as `asks:seq`; see `ADDED_COLUMNS`.
        asks      TEXT,
        PRIMARY KEY (kind, uid)
    ) WITHOUT ROWID;
    CREATE INDEX IF NOT EXISTS idx_gathered_seq ON gathered(seq);
    CREATE TABLE IF NOT EXISTS gathered_eras (
        id     INTEGER PRIMARY KEY,
        mark   TEXT NOT NULL DEFAULT (lower(hex(randomblob(8)))),
        -- The last number given before it, and the last given in it.
        after  INTEGER NOT NULL,
        last   INTEGER NOT NULL
    );
";

/// How far metamuse's own list of changes has been read, and at which address.
const POSITION_TABLE: &str = "
    CREATE TABLE IF NOT EXISTS metamuse_position (
        id        INTEGER PRIMARY KEY CHECK (id = 1),
        url       TEXT NOT NULL,
        position  TEXT NOT NULL
    );
";

/// Where the list of the metamuse at `url` has been read to. Makes the table,
/// since a database already at this version is given no new ones.
pub fn metamuse_position(conn: &Connection, url: &str) -> Result<Option<String>, DbError> {
    conn.execute_batch(POSITION_TABLE)?;
    Ok(conn
        .prepare_cached("SELECT position FROM metamuse_position WHERE url = ?1")?
        .query_row([url], |r| r.get(0))
        .optional()?)
}

pub fn set_metamuse_position(conn: &Connection, url: &str, position: &str) -> Result<(), DbError> {
    conn.prepare_cached("INSERT OR REPLACE INTO metamuse_position VALUES (1, ?1, ?2)")?
        .execute([url, position])?;
    Ok(())
}

/// True where there was one.
pub fn forget_metamuse_position(conn: &Connection) -> Result<bool, DbError> {
    Ok(conn.execute("DELETE FROM metamuse_position", [])? > 0)
}

/// Have everything held asked about again, in its turn.
pub fn ask_all_again(conn: &Connection) -> Result<(), DbError> {
    conn.execute("UPDATE gathered SET asked_at = 0 WHERE asked_at <> 0", [])?;
    Ok(())
}

/// Have this one asked about again. What is held stands until then.
pub fn ask_again(conn: &Connection, kind: GatheredKind, uid: &str) -> Result<(), DbError> {
    conn.prepare_cached("UPDATE gathered SET asked_at = 0 WHERE kind = ?1 AND uid = ?2")?
        .execute([kind.as_str(), uid])?;
    Ok(())
}

/// What one of those held may be listed as changed by.
#[derive(Debug)]
pub struct GatheredNames {
    pub uid: String,
    /// The artist's name, or the album's artist's.
    pub artist: String,
    pub title: Option<String>,
    /// The library's id, a release's for an album, and the one it was answered
    /// under.
    pub ids: [Option<String>; 2],
}

pub fn gathered_names(
    conn: &Connection,
    kind: GatheredKind,
) -> Result<Vec<GatheredNames>, DbError> {
    let sql = match kind {
        GatheredKind::Artist => {
            "SELECT e.uid, e.name, NULL, e.mbid, json_extract(g.body, '$.mbid')
               FROM artists e JOIN gathered g ON g.kind = 'artist' AND g.uid = e.uid"
        }
        GatheredKind::Album => {
            "SELECT e.uid, a.name, e.title, e.mbid, json_extract(g.body, '$.mbid')
               FROM albums e JOIN artists a ON a.id = e.artist_id
               JOIN gathered g ON g.kind = 'album' AND g.uid = e.uid"
        }
    };
    Ok(conn
        .prepare_cached(sql)?
        .query_map([], |r| {
            Ok(GatheredNames {
                uid: r.get(0)?,
                artist: r.get(1)?,
                title: r.get(2)?,
                ids: [r.get(3)?, r.get(4)?],
            })
        })?
        .collect::<rusqlite::Result<_>>()?)
}

/// Who or what a row is about was asked by these, so the answer may be about
/// another once one changes. It is shown until the next has come.
const ASKED_BY: [(&str, &str, &str); 2] = [
    ("artist", "artists", "name, mbid"),
    ("album", "albums", "title, artist_id, mbid"),
];

/// Drop the triggers `watch_gathered` makes, ahead of an upgrade's migrations.
pub(crate) fn unwatch_gathered(conn: &Connection) -> rusqlite::Result<()> {
    for (kind, ..) in ASKED_BY {
        conn.execute_batch(&format!("DROP TRIGGER IF EXISTS gathered_{kind}_moved;"))?;
    }
    Ok(())
}

/// Have what is held asked about again once what it was asked by changes. Not
/// what came from a server, which sees to it there and sends what it finds.
pub(crate) fn watch_gathered(conn: &Connection) -> rusqlite::Result<()> {
    unwatch_gathered(conn)?;
    for (kind, table, columns) in ASKED_BY {
        let moved: Vec<String> = columns
            .split(", ")
            .map(|c| format!("OLD.{c} IS NOT NEW.{c}"))
            .collect();
        conn.execute_batch(&format!(
            "CREATE TRIGGER gathered_{kind}_moved AFTER UPDATE OF {columns} ON {table}
                 WHEN NEW.remote_id IS NULL AND ({})
                 BEGIN UPDATE gathered SET complete = 0, asked_at = 0
                        WHERE kind = '{kind}' AND uid = NEW.uid; END;",
            moved.join(" OR ")
        ))?;
    }
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum GatheredKind {
    Artist,
    Album,
}

impl GatheredKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Artist => "artist",
            Self::Album => "album",
        }
    }

    pub fn parse(kind: &str) -> Option<Self> {
        match kind {
            "artist" => Some(Self::Artist),
            "album" => Some(Self::Album),
            _ => None,
        }
    }
}

/// How far a copy has read, as `seq:mark`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GatheredPosition {
    pub seq: i64,
    pub mark: String,
}

impl std::fmt::Display for GatheredPosition {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}:{}", self.seq, self.mark)
    }
}

impl std::str::FromStr for GatheredPosition {
    type Err = ();

    fn from_str(s: &str) -> Result<Self, ()> {
        let (seq, mark) = s.split_once(':').ok_or(())?;
        Ok(Self {
            seq: seq.parse().map_err(|_| ())?,
            mark: mark.to_owned(),
        })
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct GatheredRow {
    pub kind: GatheredKind,
    pub uid: String,
    pub gathered: Gathered,
}

#[derive(Debug, Clone, PartialEq)]
pub struct GatheredPage {
    pub rows: Vec<GatheredRow>,
    /// Where this page ends, to ask again from.
    pub position: Option<GatheredPosition>,
    pub more: bool,
}

/// Number what is stored from now on in an era of its own. For a server, as
/// it starts.
pub fn begin_gathered_era(conn: &Connection) -> Result<(), DbError> {
    conn.execute(
        "INSERT INTO gathered_eras (after, last)
         SELECT last, last FROM (SELECT COALESCE(MAX(last), 0) AS last FROM gathered_eras)",
        [],
    )?;
    // One in which nothing was numbered marks no position.
    conn.execute(
        "DELETE FROM gathered_eras
          WHERE after = last AND id < (SELECT MAX(id) FROM gathered_eras)",
        [],
    )?;
    Ok(())
}

/// Keep `gathered` as the latest about `uid`. True when that is news, which
/// alone gives the row a new number: it says something else than what was
/// held, or that there is no more to come.
///
/// Nothing yet, from sources still to answer, is not news and replaces
/// nothing: it records only that they were asked.
///
/// Several statements: run in a transaction.
pub fn store_gathered(
    conn: &Connection,
    kind: GatheredKind,
    uid: &str,
    gathered: &Gathered,
    now: i64,
) -> Result<bool, DbError> {
    let held = gathered_of(conn, kind, uid)?;
    let nothing_yet = !gathered.complete && gathered.is_empty();
    let news = match &held {
        _ if nothing_yet => false,
        Some(held) => !held.says_the_same(gathered) || (gathered.complete && !held.complete),
        None => true,
    };
    if !news && held.is_some() {
        conn.prepare_cached(
            "UPDATE gathered SET asked_at = ?3, complete = ?4, asks = ?5 || ':' || seq
              WHERE kind = ?1 AND uid = ?2",
        )?
        .execute(params![kind.as_str(), uid, now, gathered.complete, ASKS])?;
        // Whom it is about may be known only now, which a page does not show.
        if gathered.mbid.is_some() && held.as_ref().is_some_and(|h| h.mbid != gathered.mbid) {
            conn.prepare_cached(
                "UPDATE gathered SET body = json_set(body, '$.mbid', ?3)
                  WHERE kind = ?1 AND uid = ?2",
            )?
            .execute(params![kind.as_str(), uid, gathered.mbid])?;
        }
        return Ok(false);
    }
    let body = serde_json::to_string(gathered)
        .map_err(|e| rusqlite::Error::ToSqlConversionFailure(Box::new(e)))?;
    let next = "UPDATE gathered_eras SET last = last + 1
                 WHERE id = (SELECT MAX(id) FROM gathered_eras) RETURNING last";
    let numbered = |conn: &Connection| -> rusqlite::Result<Option<i64>> {
        conn.prepare_cached(next)?
            .query_row([], |r| r.get(0))
            .optional()
    };
    let seq = if !news {
        0
    } else if let Some(seq) = numbered(conn)? {
        seq
    } else {
        begin_gathered_era(conn)?;
        numbered(conn)?.ok_or(rusqlite::Error::QueryReturnedNoRows)?
    };
    conn.prepare_cached(
        "INSERT INTO gathered (kind, uid, body, complete, asked_at, seq, asks)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7 || ':' || ?6)
         ON CONFLICT(kind, uid) DO UPDATE SET
             body = excluded.body, complete = excluded.complete,
             asked_at = excluded.asked_at, seq = excluded.seq, asks = excluded.asks",
    )?
    .execute(params![
        kind.as_str(),
        uid,
        body,
        gathered.complete,
        now,
        seq,
        ASKS
    ])?;
    Ok(news)
}

/// The uids most due a question, at most `limit`: those never asked about, the
/// latest added first, then those last asked an earlier question, those
/// unfinished since `unfinished`, and those whose answer may have been bettered
/// since `finished`.
pub fn gathered_due(
    conn: &Connection,
    kind: GatheredKind,
    unfinished: i64,
    finished: i64,
    limit: usize,
) -> Result<Vec<String>, DbError> {
    let (table, added) = match kind {
        GatheredKind::Artist => (
            "artists",
            "(SELECT MAX(al.added_at) FROM albums al WHERE al.artist_id = e.id)",
        ),
        GatheredKind::Album => ("albums", "e.added_at"),
    };
    Ok(conn
        .prepare_cached(&format!(
            "SELECT e.uid FROM {table} e
               LEFT JOIN gathered g ON g.kind = ?1 AND g.uid = e.uid
              WHERE e.uid IS NOT NULL
                AND (g.uid IS NULL OR g.asks IS NOT ?5 || ':' || g.seq
                     OR g.asked_at < IIF(g.complete, ?3, ?2))
              ORDER BY g.uid IS NOT NULL, g.complete, g.asked_at, {added} DESC
              LIMIT ?4"
        ))?
        .query_map(
            params![kind.as_str(), unfinished, finished, limit as i64, ASKS],
            |r| r.get(0),
        )?
        .collect::<rusqlite::Result<_>>()?)
}

/// When the next question falls due, given how long an unfinished answer and
/// a finished one are left; `None` with nothing held of what `gathered_due`
/// gives. In seconds since 1970.
pub fn gathered_next_due(
    conn: &Connection,
    unfinished: i64,
    finished: i64,
) -> Result<Option<i64>, DbError> {
    Ok(conn
        .prepare_cached(
            "SELECT MIN(asked_at + IIF(complete, ?2, ?1)) FROM gathered g
              WHERE IIF(kind = 'artist',
                        EXISTS (SELECT 1 FROM artists WHERE uid = g.uid),
                        EXISTS (SELECT 1 FROM albums WHERE uid = g.uid))",
        )?
        .query_row([unfinished, finished], |r| r.get(0))?)
}

/// Note that metamuse was asked about `uid` and would not answer, so that the
/// rest have their turn before it is asked again.
pub fn note_gathered_asked(
    conn: &Connection,
    kind: GatheredKind,
    uid: &str,
    now: i64,
) -> Result<(), DbError> {
    conn.prepare_cached(
        "INSERT INTO gathered (kind, uid, body, complete, asked_at, seq, asks)
         VALUES (?1, ?2, '{}', 0, ?3, 0, ?4 || ':0')
         ON CONFLICT(kind, uid) DO UPDATE SET
             asked_at = excluded.asked_at, asks = ?4 || ':' || gathered.seq",
    )?
    .execute(params![kind.as_str(), uid, now, ASKS])?;
    Ok(())
}

/// Hold what is known of `uid` to be unfinished, to be asked about again.
pub fn unsettle_gathered(conn: &Connection, kind: GatheredKind, uid: &str) -> Result<(), DbError> {
    conn.prepare_cached(
        "UPDATE gathered SET complete = 0, asked_at = 0 WHERE kind = ?1 AND uid = ?2",
    )?
    .execute([kind.as_str(), uid])?;
    Ok(())
}

/// The number the row for `uid` was last stored under here: another once
/// there is news of it. 0 for none.
pub fn gathered_seq(conn: &Connection, kind: GatheredKind, uid: &str) -> Result<i64, DbError> {
    Ok(conn
        .prepare_cached("SELECT seq FROM gathered WHERE kind = ?1 AND uid = ?2")?
        .query_row([kind.as_str(), uid], |r| r.get(0))
        .optional()?
        .unwrap_or(0))
}

/// The row `uid` names now.
pub fn gathered_subject(
    conn: &Connection,
    kind: GatheredKind,
    uid: &str,
) -> Result<Option<i64>, DbError> {
    let sql = match kind {
        GatheredKind::Artist => "SELECT id FROM artists WHERE uid = ?1",
        GatheredKind::Album => "SELECT id FROM albums WHERE uid = ?1",
    };
    Ok(conn
        .prepare_cached(sql)?
        .query_row([uid], |r| r.get(0))
        .optional()?)
}

/// Those `uid` names here: the row of its own, and the copies of it where it is
/// a server's.
pub fn gathered_subjects(
    conn: &Connection,
    kind: GatheredKind,
    uid: &str,
) -> Result<Vec<i64>, DbError> {
    let sql = match kind {
        GatheredKind::Artist => {
            "SELECT id FROM artists WHERE uid = ?1
             UNION SELECT id FROM artists WHERE remote_id = ?1"
        }
        GatheredKind::Album => {
            "SELECT id FROM albums WHERE uid = ?1
             UNION SELECT id FROM albums WHERE remote_id = ?1"
        }
    };
    Ok(conn
        .prepare_cached(sql)?
        .query_map([uid], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?)
}

/// What `id` is kept under: with `remote`, the id its server gives it.
pub fn gathered_uid(
    conn: &Connection,
    kind: GatheredKind,
    id: i64,
    remote: bool,
) -> Result<Option<String>, DbError> {
    let table = match kind {
        GatheredKind::Artist => "artists",
        GatheredKind::Album => "albums",
    };
    let column = if remote { "remote_id" } else { "uid" };
    Ok(conn
        .prepare_cached(&format!("SELECT {column} FROM {table} WHERE id = ?1"))?
        .query_row([id], |r| r.get(0))
        .optional()?
        .flatten())
}

/// How far this copy has read what the server at `url` gathered. From the
/// beginning where an earlier build read it, which passed over what it did not
/// know.
pub fn gathered_cursor(conn: &Connection, url: &str) -> Result<Option<String>, DbError> {
    Ok(conn
        .prepare_cached(
            "SELECT gathered_cursor FROM remote_servers WHERE url = ?1 AND gathered_asks = ?2 || ':' || gathered_cursor",
        )?
        .query_row(params![url, ASKS], |r| r.get(0))
        .optional()?
        .flatten())
}

/// Written before the first sync as well, which this may be read ahead of.
pub fn set_gathered_cursor(
    conn: &Connection,
    url: &str,
    username: &str,
    cursor: Option<&str>,
) -> Result<(), DbError> {
    conn.prepare_cached(
        "INSERT INTO remote_servers (url, username, gathered_cursor, gathered_asks)
         VALUES (?1, ?2, ?3, ?4 || ':' || ?3)
         ON CONFLICT(url) DO UPDATE SET
             gathered_cursor = excluded.gathered_cursor,
             gathered_asks = excluded.gathered_asks",
    )?
    .execute(params![url, username, cursor, ASKS])?;
    Ok(())
}

/// Drop what was stored before `before` about artists and albums that are not
/// in the library. A copy can be told of one before its library has it.
pub fn prune_gathered(conn: &Connection, before: i64) -> Result<usize, DbError> {
    Ok(conn.execute(
        "DELETE FROM gathered WHERE asked_at < ?1 AND CASE kind
             WHEN 'artist' THEN
                 NOT EXISTS (SELECT 1 FROM artists a WHERE a.uid = gathered.uid)
                 AND NOT EXISTS (SELECT 1 FROM artists a WHERE a.remote_id = gathered.uid)
             ELSE
                 NOT EXISTS (SELECT 1 FROM albums a WHERE a.uid = gathered.uid)
                 AND NOT EXISTS (SELECT 1 FROM albums a WHERE a.remote_id = gathered.uid)
             END",
        [before],
    )?)
}

/// What is held about each artist, whether this library itself has them, and
/// where their photograph is, the newest artists first.
pub fn each_artist(
    conn: &Connection,
    mut each: impl FnMut(Gathered, bool, Option<String>),
) -> Result<(), DbError> {
    let mut held = conn.prepare(
        "SELECT g.body, a.id IS NOT NULL, i.image_url FROM gathered g
           LEFT JOIN artists a ON a.uid = g.uid
           LEFT JOIN artist_info i ON i.artist_id = a.id
          WHERE g.kind = 'artist' ORDER BY a.id DESC",
    )?;
    let mut rows = held.query([])?;
    while let Some(row) = rows.next()? {
        each(read_body(row, 0)?, row.get(1)?, row.get(2)?);
    }
    Ok(())
}

/// What is held about `uid`; `None` where nobody has asked yet.
pub fn gathered_of(
    conn: &Connection,
    kind: GatheredKind,
    uid: &str,
) -> Result<Option<Gathered>, DbError> {
    Ok(conn
        .prepare_cached("SELECT body, complete FROM gathered WHERE kind = ?1 AND uid = ?2")?
        .query_row(params![kind.as_str(), uid], |r| {
            Ok(Gathered {
                complete: r.get(1)?,
                ..read_body(r, 0)?
            })
        })
        .optional()?)
}

/// The latest number given; `None` before the first.
pub fn gathered_position(conn: &Connection) -> Result<Option<GatheredPosition>, DbError> {
    Ok(conn
        .prepare_cached(
            "SELECT last, mark FROM gathered_eras WHERE last > after ORDER BY id DESC LIMIT 1",
        )?
        .query_row([], position)
        .optional()?)
}

/// Up to `limit` rows after `since`, or from the beginning where that is not a
/// position this database gave.
///
/// Several reads: run in a transaction.
pub fn gathered_after(
    conn: &Connection,
    since: Option<&GatheredPosition>,
    limit: usize,
) -> Result<GatheredPage, DbError> {
    let known = match since {
        Some(since) => conn
            .prepare_cached(
                "SELECT 1 FROM gathered_eras WHERE mark = ?1 AND after < ?2 AND last >= ?2",
            )?
            .query_row(params![since.mark, since.seq], |_| Ok(()))
            .optional()?
            .map(|()| since),
        None => None,
    };
    let mut rows: Vec<(i64, GatheredRow)> = conn
        .prepare_cached(
            "SELECT seq, kind, uid, body FROM gathered WHERE seq > ?1 ORDER BY seq LIMIT ?2",
        )?
        .query_map(params![known.map_or(0, |k| k.seq), limit as i64 + 1], |r| {
            let kind: String = r.get(1)?;
            Ok((
                r.get(0)?,
                GatheredRow {
                    kind: GatheredKind::parse(&kind).ok_or_else(|| {
                        rusqlite::Error::InvalidColumnType(
                            1,
                            "kind".into(),
                            rusqlite::types::Type::Text,
                        )
                    })?,
                    uid: r.get(2)?,
                    gathered: read_body(r, 3)?,
                },
            ))
        })?
        .collect::<rusqlite::Result<_>>()?;
    let more = rows.len() > limit;
    rows.truncate(limit);
    let position = match rows.last() {
        Some((seq, _)) if more => conn
            .prepare_cached("SELECT ?1, mark FROM gathered_eras WHERE after < ?1 AND last >= ?1")?
            .query_row([seq], position)
            .optional()?,
        // The last row may since have been removed, or numbered again.
        _ => gathered_position(conn)?,
    };
    Ok(GatheredPage {
        rows: rows.into_iter().map(|(_, row)| row).collect(),
        position,
        more,
    })
}

fn position(r: &Row) -> rusqlite::Result<GatheredPosition> {
    Ok(GatheredPosition {
        seq: r.get(0)?,
        mark: r.get(1)?,
    })
}

fn read_body(r: &Row, column: usize) -> rusqlite::Result<Gathered> {
    let body: String = r.get(column)?;
    serde_json::from_str(&body).map_err(|e| {
        rusqlite::Error::FromSqlConversionFailure(column, rusqlite::types::Type::Text, Box::new(e))
    })
}

#[cfg(test)]
mod tests {
    use super::GatheredKind::{Album, Artist};
    use super::*;
    use crate::remote::metamuse::Controversy;

    fn db() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(GATHERED_TABLES).unwrap();
        conn
    }

    fn saying(text: &str, complete: bool) -> Gathered {
        Gathered {
            controversies: vec![Controversy {
                heading: "H".into(),
                text: text.into(),
                source: "S".into(),
                url: "https://s".into(),
            }],
            complete,
            ..Default::default()
        }
    }

    /// A build from before the text knows neither column, and leaves in them what
    /// this one wrote beside something else.
    #[test]
    fn what_an_earlier_build_wrote_since_is_gone_over_again() {
        let conn = Connection::open_in_memory().unwrap();
        crate::db::schema::create_tables(&conn).unwrap();
        conn.execute("INSERT INTO artists (name, uid) VALUES ('Low', 'low')", [])
            .unwrap();
        let due = || gathered_due(&conn, GatheredKind::Artist, 500, 500, 9).unwrap();
        store_gathered(&conn, GatheredKind::Artist, "low", &saying("x", true), 1000).unwrap();
        set_gathered_cursor(&conn, "https://s", "u", Some("1:a")).unwrap();
        assert_eq!(due(), [""; 0]);
        let cursor = || gathered_cursor(&conn, "https://s").unwrap();
        assert_eq!(cursor().as_deref(), Some("1:a"));
        conn.execute_batch(
            "INSERT INTO gathered (kind, uid, body, complete, asked_at, seq)
             VALUES ('artist', 'low', '{}', 1, 1001, 2)
             ON CONFLICT(kind, uid) DO UPDATE SET
                 body = excluded.body, complete = excluded.complete,
                 asked_at = excluded.asked_at, seq = excluded.seq;
             INSERT INTO remote_servers (url, username, gathered_cursor)
             VALUES ('https://s', 'u', '2:a')
             ON CONFLICT(url) DO UPDATE SET gathered_cursor = excluded.gathered_cursor;",
        )
        .unwrap();
        crate::db::schema::create_tables(&conn).unwrap();
        assert_eq!(due(), ["low"]);
        assert_eq!(cursor(), None);
    }

    /// Answers to an earlier question are asked for again, and kept until then.
    #[test]
    fn a_later_question_is_asked_of_all_and_drops_nothing() {
        let conn = Connection::open_in_memory().unwrap();
        crate::db::schema::create_tables(&conn).unwrap();
        conn.execute("INSERT INTO artists (name, uid) VALUES ('Low', 'low')", [])
            .unwrap();
        let held = saying("x", true);
        store_gathered(&conn, GatheredKind::Artist, "low", &held, 1000).unwrap();
        set_gathered_cursor(&conn, "https://s", "u", Some("1:a")).unwrap();
        let due = || gathered_due(&conn, GatheredKind::Artist, 500, 500, 9).unwrap();
        assert_eq!(due(), [""; 0]);
        conn.execute_batch(
            "ALTER TABLE gathered DROP COLUMN asks;
             ALTER TABLE remote_servers DROP COLUMN gathered_asks;",
        )
        .unwrap();
        crate::db::schema::create_tables(&conn).unwrap();
        assert_eq!(due(), ["low"]);
        let now = gathered_of(&conn, GatheredKind::Artist, "low").unwrap();
        assert_eq!(now, Some(held));
        // A copy reads its server's again from the beginning.
        assert_eq!(gathered_cursor(&conn, "https://s").unwrap(), None);
        // That what it lacks does not exist is news.
        let certain = Gathered {
            certain: true,
            ..saying("x", true)
        };
        let store = |now| store_gathered(&conn, GatheredKind::Artist, "low", &certain, now);
        assert!(store(1001).unwrap());
        assert!(!store(1002).unwrap());
        assert_eq!(due(), [""; 0]);
        // Refused, it has its turn all the same.
        conn.execute("UPDATE gathered SET asks = 'x'", []).unwrap();
        assert_eq!(due(), ["low"]);
        note_gathered_asked(&conn, GatheredKind::Artist, "low", 1003).unwrap();
        assert_eq!(due(), [""; 0]);
        // What is a server's to ask about is not waited for here.
        conn.execute("DELETE FROM artists", []).unwrap();
        assert_eq!(gathered_next_due(&conn, 500, 500).unwrap(), None);
    }

    fn uids(page: &GatheredPage) -> Vec<&str> {
        page.rows.iter().map(|r| r.uid.as_str()).collect()
    }

    /// Everything from `since` on, a page at a time.
    fn follow(
        conn: &Connection,
        mut since: Option<GatheredPosition>,
    ) -> (Vec<String>, Option<GatheredPosition>) {
        let mut read = Vec::new();
        loop {
            let page = gathered_after(conn, since.as_ref(), 2).unwrap();
            read.extend(page.rows.into_iter().map(|r| r.uid));
            since = page.position;
            if !page.more {
                return (read, since);
            }
        }
    }

    #[test]
    fn a_copy_reads_what_was_stored_after_its_position() {
        let conn = db();
        assert_eq!(gathered_position(&conn).unwrap(), None);
        assert_eq!(gathered_after(&conn, None, 9).unwrap().position, None);
        for uid in ["a", "b", "c", "d", "e"] {
            assert!(store_gathered(&conn, Artist, uid, &saying(uid, true), 1).unwrap());
        }
        let (read, at) = follow(&conn, None);
        assert_eq!(read, ["a", "b", "c", "d", "e"]);
        assert_eq!(at, gathered_position(&conn).unwrap());
        assert_eq!(follow(&conn, at.clone()).0, [""; 0]);

        assert!(!store_gathered(&conn, Artist, "b", &saying("b", true), 2).unwrap());
        assert_eq!(follow(&conn, at.clone()).0, [""; 0], "nothing new was said");
        // An album of the same id is another row.
        assert!(store_gathered(&conn, Album, "b", &Gathered::finished(), 2).unwrap());
        assert!(store_gathered(&conn, Artist, "a", &saying("better", true), 2).unwrap());
        assert_eq!(follow(&conn, at).0, ["b", "a"]);
        assert_eq!(
            gathered_of(&conn, Album, "b").unwrap(),
            Some(Gathered::finished()),
            "finding nothing is an answer"
        );
        assert_eq!(gathered_of(&conn, Album, "z").unwrap(), None);
    }

    #[test]
    fn nothing_yet_is_not_news_and_replaces_nothing() {
        let conn = db();
        let nothing_yet = Gathered::default();
        assert!(!store_gathered(&conn, Artist, "a", &nothing_yet, 1).unwrap());
        assert_eq!(follow(&conn, None).0, [""; 0]);
        assert_eq!(gathered_of(&conn, Artist, "a").unwrap(), Some(nothing_yet));

        assert!(store_gathered(&conn, Artist, "a", &saying("a", false), 2).unwrap());
        assert!(!store_gathered(&conn, Artist, "a", &Gathered::default(), 3).unwrap());
        assert_eq!(
            gathered_of(&conn, Artist, "a").unwrap(),
            Some(saying("a", false))
        );
        // That there is no more to come is news. That it is asked again is not.
        assert!(store_gathered(&conn, Artist, "a", &saying("a", true), 4).unwrap());
        assert!(!store_gathered(&conn, Artist, "a", &saying("a", false), 5).unwrap());
    }

    #[test]
    fn what_was_never_asked_about_is_due_before_what_is_to_be_asked_again() {
        let conn = Connection::open_in_memory().unwrap();
        crate::db::schema::create_tables(&conn).unwrap();
        for name in ["new", "looking", "looked", "done", "old"] {
            conn.execute("INSERT INTO artists (name, uid) VALUES (?1, ?1)", [name])
                .unwrap();
        }
        for (uid, complete, asked) in [
            ("looking", false, 90),
            ("looked", false, 50),
            ("done", true, 50),
            ("old", true, 5),
            ("gone", true, 50),
        ] {
            store_gathered(&conn, Artist, uid, &saying(uid, complete), asked).unwrap();
        }
        let due = |limit| gathered_due(&conn, Artist, 80, 10, limit).unwrap();
        assert_eq!(due(9), ["new", "looked", "old"]);
        assert_eq!(due(1), ["new"]);
        assert_eq!(gathered_due(&conn, Album, 80, 10, 9).unwrap(), [""; 0]);

        assert_eq!(gathered_next_due(&conn, 10, 100).unwrap(), Some(60));
        assert_eq!(prune_gathered(&conn, 50).unwrap(), 0, "stored too lately");
        assert_eq!(prune_gathered(&conn, 51).unwrap(), 1);
        assert_eq!(gathered_of(&conn, Artist, "gone").unwrap(), None);

        // One metamuse will not answer about lets the rest have their turn.
        note_gathered_asked(&conn, Artist, "new", 90).unwrap();
        assert_eq!(due(9), ["looked", "old"]);
        assert_eq!(
            gathered_of(&conn, Artist, "new").unwrap(),
            Some(Gathered::default())
        );
    }

    #[test]
    fn an_answer_is_asked_for_again_once_who_it_is_about_changes() {
        let conn = Connection::open_in_memory().unwrap();
        crate::db::schema::create_tables(&conn).unwrap();
        conn.execute_batch(
            "INSERT INTO artists (id, name, uid) VALUES (1, 'Low', 'low');
             INSERT INTO albums (id, title, artist_id, uid) VALUES (1, 'Trust', 1, 'trust');",
        )
        .unwrap();
        for (kind, uid, change) in [
            (Artist, "low", "UPDATE artists SET mbid = 'found'"),
            (Album, "trust", "UPDATE albums SET mbid = 'found'"),
        ] {
            store_gathered(&conn, kind, uid, &saying("another", true), 100).unwrap();
            conn.execute("UPDATE artists SET sort_name = name", [])
                .unwrap();
            assert_eq!(gathered_due(&conn, kind, 50, 50, 9).unwrap(), [""; 0]);
            conn.execute(change, []).unwrap();
            assert_eq!(gathered_due(&conn, kind, 50, 50, 9).unwrap(), [uid]);
            assert_eq!(
                gathered_of(&conn, kind, uid).unwrap(),
                Some(saying("another", false)),
                "shown until there is better"
            );
        }
        // One of a server's is the server's to ask about.
        conn.execute("UPDATE artists SET remote_id = 'low'", [])
            .unwrap();
        store_gathered(&conn, Artist, "low", &saying("low", true), 100).unwrap();
        conn.execute("UPDATE artists SET mbid = 'other'", [])
            .unwrap();
        assert_eq!(gathered_due(&conn, Artist, 50, 50, 9).unwrap(), [""; 0]);
    }

    #[test]
    fn a_row_stored_again_between_pages_is_not_missed() {
        let conn = db();
        for uid in ["a", "b", "c"] {
            store_gathered(&conn, Artist, uid, &saying(uid, false), 1).unwrap();
        }
        let first = gathered_after(&conn, None, 2).unwrap();
        assert_eq!((uids(&first), first.more), (vec!["a", "b"], true));
        // Both the row the page ended on and one it had yet to reach.
        store_gathered(&conn, Artist, "b", &saying("b2", true), 2).unwrap();
        store_gathered(&conn, Artist, "c", &saying("c2", true), 2).unwrap();
        assert_eq!(follow(&conn, first.position).0, ["b", "c"]);
    }

    #[test]
    fn a_number_is_not_given_twice_though_its_row_is_gone() {
        let conn = db();
        store_gathered(&conn, Artist, "a", &saying("a", true), 1).unwrap();
        let at = gathered_position(&conn).unwrap();
        conn.execute("DELETE FROM gathered", []).unwrap();
        store_gathered(&conn, Artist, "b", &saying("b", true), 1).unwrap();
        assert_eq!(follow(&conn, at).0, ["b"]);
    }

    #[test]
    fn a_position_outlives_a_restart_and_not_a_restored_backup() {
        let conn = db();
        begin_gathered_era(&conn).unwrap();
        store_gathered(&conn, Artist, "a", &saying("a", true), 1).unwrap();
        let backed_up = gathered_position(&conn).unwrap();
        // Restarted twice, saying nothing between.
        begin_gathered_era(&conn).unwrap();
        begin_gathered_era(&conn).unwrap();
        assert_eq!(follow(&conn, backed_up.clone()).0, [""; 0]);

        // What was numbered next by the database this one was restored from.
        let lost = backed_up.clone().map(|p| GatheredPosition {
            seq: p.seq + 1,
            ..p
        });
        assert_eq!(follow(&conn, lost.clone()).0, ["a"], "past the end");
        store_gathered(&conn, Artist, "b", &saying("b", true), 1).unwrap();
        assert_eq!(follow(&conn, lost).0, ["a", "b"], "in another era");
        assert_eq!(follow(&conn, backed_up).0, ["b"]);
    }

    #[test]
    fn a_position_reads_back_as_written() {
        let at = GatheredPosition {
            seq: 12,
            mark: "ab".into(),
        };
        assert_eq!(at.to_string().parse(), Ok(at));
        assert_eq!("".parse::<GatheredPosition>(), Err(()));
    }

    /// A page does not show it, so it is no news to a copy.
    #[test]
    fn an_id_learnt_later_is_kept_without_being_news() {
        let conn = Connection::open_in_memory().unwrap();
        crate::db::schema::create_tables(&conn).unwrap();
        let store = |g: &Gathered| store_gathered(&conn, GatheredKind::Album, "x", g, 1).unwrap();
        assert!(store(&saying("x", true)));
        let known = Gathered {
            mbid: Some("rg".into()),
            ..saying("x", true)
        };
        assert!(!store(&known));
        assert_eq!(
            gathered_of(&conn, GatheredKind::Album, "x").unwrap(),
            Some(known)
        );
        assert!(!store(&saying("x", true)));
        let held = gathered_of(&conn, GatheredKind::Album, "x")
            .unwrap()
            .unwrap();
        assert_eq!(held.mbid.as_deref(), Some("rg"));
    }
}

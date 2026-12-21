//! Time-ordered pages over a fixed upper sequence. Only the next poll widens the range.
use super::*;
use rusqlite::{OptionalExtension, params};

const DAY: i64 = 86_400_000;
const MEMORY_LIMIT: i64 = 4096;
pub(super) const SIZE: usize = 1000;
pub(super) struct Tokens(Option<Mutex<Connection>>);

impl Tokens {
    pub fn in_memory(&self) -> bool {
        self.0.is_some()
    }
    pub fn new(write: bool) -> Result<Self> {
        if write {
            return Ok(Self(None));
        }
        let db = Connection::open_in_memory()?;
        db.execute_batch("CREATE TABLE pagination_tokens(token TEXT PRIMARY KEY,stream TEXT NOT NULL,cursor INTEGER NOT NULL,
            page_boundary TEXT,filter_hash TEXT NOT NULL,created_at TEXT NOT NULL,last_used_at TEXT NOT NULL);
            CREATE INDEX token_usage ON pagination_tokens(last_used_at);")?;
        Ok(Self(Some(Mutex::new(db))))
    }
    pub fn with<T>(&self, source: &Connection, f: impl FnOnce(&Connection) -> Api<T>) -> Api<T> {
        if let Some(lock) = &self.0 {
            let mut db = lock.lock().map_err(|_| Failure::internal())?;
            let tx = db.transaction()?;
            let out = f(&tx)?;
            tx.commit()?;
            Ok(out)
        } else {
            f(source)
        }
    }
}

pub(super) struct Page {
    pub after: i64,
    pub until: i64,
    pub edge: Option<(String, String)>,
    stream: &'static str,
    filter: String,
    now: String,
    cutoff: String,
}

fn expired() -> Failure {
    Failure(
        400,
        "pagination_too_old",
        "pagination token is too old; discard it and restart the stream".into(),
        json!({}),
    )
}
impl Page {
    pub fn read(
        data: &Connection,
        book: &Connection,
        stream: &'static str,
        owner: &str,
        filter: &str,
        token: Option<&str>,
        now: i64,
    ) -> Api<Self> {
        let stamp = store::utc(data, now).map_err(|_| Failure::internal())?;
        let cutoff = store::utc(data, now - DAY).map_err(|_| Failure::internal())?;
        // Legacy filter strings contain only approved query keys. The scoped prefix cannot be a query key.
        let scoped = format!(
            "v1:{:x}",
            Sha256::digest(json!([owner, filter]).to_string())
        );
        let mut after = 0;
        let mut edge = None;
        let mut bound = None;
        if let Some(key) = token {
            let (kind,cursor,raw,stored,used):(String,i64,Option<String>,String,String)=book.query_row(
                "SELECT stream,cursor,page_boundary,filter_hash,last_used_at FROM pagination_tokens WHERE token=?1",
                [key],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?))).optional()?.ok_or_else(expired)?;
            let ms = crate::utc::timestamp(&used).map_err(|_| expired())?.1;
            if ms < now - DAY || cursor < 0 {
                return Err(expired());
            }
            if kind != stream {
                return Err(Failure::bad(
                    "pagination token belongs to a different stream",
                ));
            }
            if stored != scoped && stored != filter {
                return Err(Failure::bad(
                    "pagination token cannot be reused with different filter parameters or operator",
                ));
            }
            after = cursor;
            if let Some(raw) = raw {
                let v: Value = serde_json::from_str(&raw).map_err(|_| expired())?;
                bound = Some(
                    v["until"]
                        .as_i64()
                        .filter(|n| *n >= after)
                        .ok_or_else(expired)?,
                );
                edge = Some((
                    v["at"].as_str().ok_or_else(expired)?.to_owned(),
                    v["id"].as_str().ok_or_else(expired)?.to_owned(),
                ));
            }
            book.execute(
                "UPDATE pagination_tokens SET last_used_at=?1 WHERE token=?2",
                params![stamp, key],
            )?;
        }
        let until = match bound {
            Some(n) => n,
            None if stream == "events" => after,
            None => {
                let sql = if stream == "trajectories" {
                    "SELECT coalesce(max(seq),0) FROM trajectories"
                } else {
                    "SELECT coalesce(max(seq),0) FROM cdms"
                };
                data.query_row(sql, [], |r| r.get::<_, i64>(0))?.max(after)
            }
        };
        Ok(Self {
            after,
            until,
            edge,
            stream,
            filter: scoped,
            now: stamp,
            cutoff,
        })
    }
    pub fn issue(
        &self,
        book: &Connection,
        last: Option<(&str, &str)>,
        memory: bool,
    ) -> Api<String> {
        let mut bytes = [0; 24];
        getrandom::fill(&mut bytes).map_err(|_| Failure::internal())?;
        let token = bytes.iter().fold(String::with_capacity(48), |mut out, b| {
            use std::fmt::Write;
            write!(out, "{b:02x}").unwrap();
            out
        });
        let cursor = if last.is_some() {
            self.after
        } else {
            self.until
        };
        let boundary = last.map(|(at, id)| json!({"until":self.until,"at":at,"id":id}).to_string());
        book.execute("INSERT INTO pagination_tokens(token,stream,cursor,page_boundary,filter_hash,created_at,last_used_at)
            VALUES(?1,?2,?3,?4,?5,?6,?6)",params![token,self.stream,cursor,boundary,self.filter,self.now])?;
        if memory {
            book.execute(
                "DELETE FROM pagination_tokens WHERE rowid IN (SELECT rowid FROM pagination_tokens
                ORDER BY last_used_at DESC,rowid DESC LIMIT -1 OFFSET ?1)",
                [MEMORY_LIMIT],
            )?;
        }
        if memory || bytes[0] < 4 {
            book.execute(
                "DELETE FROM pagination_tokens WHERE last_used_at<?1",
                [&self.cutoff],
            )?;
        }
        Ok(token)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_edge_and_idle_boundary() {
        let data = Connection::open_in_memory().unwrap();
        data.execute_batch(
            "CREATE TABLE trajectories(seq INTEGER);INSERT INTO trajectories VALUES(12);",
        )
        .unwrap();
        let tokens = Tokens::new(false).unwrap();
        let now = 1_735_689_600_000;
        tokens
            .with(&data, |book| {
                let filter = "object_id=\"alpha\"";
                let raw = json!({"until":9,"at":"t","id":"end"}).to_string();
                let at = store::utc(&data, now - DAY).unwrap();
                book.execute(
                    "INSERT INTO pagination_tokens VALUES('old','trajectories',2,?1,?2,?3,?3)",
                    params![raw, filter, at],
                )?;
                let page = Page::read(&data, book, "trajectories", "me", filter, Some("old"), now)?;
                assert_eq!(page.after, 2);
                assert_eq!(page.until, 9);
                assert_eq!(page.edge, Some(("t".into(), "end".into())));
                let key = page.issue(book, None, true)?;
                let next = Page::read(
                    &data,
                    book,
                    "trajectories",
                    "me",
                    filter,
                    Some(&key),
                    now + DAY,
                )?;
                assert_eq!((next.after, next.until), (9, 12));
                assert!(matches!(
                    Page::read(
                        &data,
                        book,
                        "trajectories",
                        "me",
                        filter,
                        Some(&key),
                        now + 2 * DAY + 1
                    ),
                    Err(Failure(400, "pagination_too_old", _, _))
                ));
                Ok(())
            })
            .unwrap();
    }

    #[test]
    fn memory_limit_retains_latest() {
        let data = Connection::open_in_memory().unwrap();
        let pages = Tokens::new(false).unwrap();
        pages
            .with(&data, |book| {
                book.execute_batch(
                    "WITH RECURSIVE n(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM n WHERE i<4096)
                INSERT INTO pagination_tokens SELECT i,'cdms',0,NULL,'','t','2025-01-01' FROM n",
                )?;
                let page = Page {
                    after: 0,
                    until: 0,
                    edge: None,
                    stream: "cdms",
                    filter: String::new(),
                    now: "2025-01-01".into(),
                    cutoff: "2024-12-31".into(),
                };
                let token = page.issue(book, None, true)?;
                let (n, found): (i64, bool) = book.query_row(
                    "SELECT count(*),max(token=?1) FROM pagination_tokens",
                    [token],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )?;
                assert_eq!(n, MEMORY_LIMIT);
                assert!(found);
                Ok(())
            })
            .unwrap();
    }
}

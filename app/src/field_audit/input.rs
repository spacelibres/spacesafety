//! Bounded metadata from successful direct imports. Never persist unknown keys or cells.
use crate::Result;
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use spacesafety::catalogue::CATALOGUE_FIELDS;
use std::collections::BTreeMap;

pub(crate) const TRACK: &str = "space-track-satcat";
pub(crate) const DISCOS: &str = "discos-objects";
pub(crate) const KEEP: &str = "keeptrack-catalogue";
const LIMIT: usize = 128;
#[derive(Default, Serialize, Deserialize)]
struct Counts {
    seen: u64,
    nonempty: u64,
    parsed_empty: u64,
    skipped_identity: u64,
}
impl Counts {
    fn observe(&mut self, v: &Value, retained: bool) {
        self.seen += 1;
        let present = match v {
            Value::Null => false,
            Value::String(s) => !s.trim().is_empty(),
            Value::Array(a) => !a.is_empty(),
            Value::Object(o) => !o.is_empty(),
            _ => true,
        };
        self.nonempty += u64::from(present);
        self.parsed_empty += u64::from(present && !retained);
    }
}
#[derive(Default, Serialize, Deserialize)]
pub(crate) struct Input {
    #[serde(default)]
    rows: u64,
    known: BTreeMap<String, Counts>,
    unknown_sha256: BTreeMap<String, Counts>,
    overflow_occurrences: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    orbital_tle2: Option<Counts>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    tle_epoch: BTreeMap<String, u64>,
}
pub(crate) const TRACK_EXTRA: &[(&str, &str)] = &[
    ("object_name", "TEXT"),
    ("object_id", "TEXT"),
    ("object_number", "TEXT"),
];
pub(crate) const DISCOS_EXTRA: &[(&str, &str)] = &[
    ("active", "INTEGER"),
    ("catalogued_fragments", "INTEGER"),
    ("on_orbit_catalogued_fragments", "INTEGER"),
    ("vimpel_id", "INTEGER"),
];
/// Upgrade existing tables inside the same transaction as the complete new snapshot.
pub(crate) fn extend_projection(
    tx: &Connection,
    table: &str,
    columns: &[(&str, &str)],
) -> Result<()> {
    if tx.is_autocommit() {
        return Err("projection migration requires a transaction".into());
    }
    for (column, kind) in columns {
        if !tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_info(?) WHERE name=?)",
            params![table, column],
            |r| r.get::<_, bool>(0),
        )? {
            tx.execute_batch(&format!("ALTER TABLE {table} ADD COLUMN {column} {kind}"))?;
        }
    }
    Ok(())
}
impl Input {
    pub(crate) fn new(feed: &str) -> Self {
        let mut input = Self::default();
        for f in CATALOGUE_FIELDS.iter().filter(|f| f.feed == feed) {
            input.known.entry(f.path.into()).or_default();
        }
        input
    }
    pub(crate) fn keeptrack(report: &Value) -> Result<Self> {
        let mut input: Self = serde_json::from_value(report["field_audit"].clone())?;
        input.rows = report["total"].as_u64().ok_or("missing input row count")?;
        Ok(input)
    }
    fn observe(&mut self, path: &str, v: &Value, retained: bool) {
        if let Some(count) = self.known.get_mut(path) {
            count.observe(v, retained);
        } else {
            let hash = format!("{:x}", Sha256::digest(path.as_bytes()));
            if self.unknown_sha256.len() >= LIMIT && !self.unknown_sha256.contains_key(&hash) {
                self.overflow_occurrences += 1;
            } else {
                self.unknown_sha256
                    .entry(hash)
                    .or_default()
                    .observe(v, true)
            }
        }
    }
    pub(crate) fn track(&mut self, row: &Value) {
        self.rows += 1;
        if let Some(map) = row.as_object() {
            for (k, v) in map {
                self.observe(
                    k,
                    v,
                    !v.as_str()
                        .is_some_and(|s| s.trim().eq_ignore_ascii_case("null")),
                );
            }
        }
    }
    pub(crate) fn discos(&mut self, row: &Value, attrs: &Value) {
        self.rows += 1;
        self.observe("id", &row["id"], true);
        if let Some(map) = row["attributes"].as_object() {
            for (k, v) in map {
                self.observe(&format!("attributes.{k}"), v, !attrs[k].is_null());
            }
        }
    }
    pub(crate) fn valid(&self, feed: &str) -> bool {
        self.valid_schema(&Self::new(feed))
    }
    fn previous_projection(&self, feed: &str) -> bool {
        let mut schema = Self::new(feed);
        let paths: &[&str] = match feed {
            TRACK => &["OBJECT_ID", "OBJECT_NAME", "OBJECT_NUMBER"],
            DISCOS => &[
                "attributes.active",
                "attributes.cataloguedFragments",
                "attributes.onOrbitCataloguedFragments",
                "attributes.vimpelId",
            ],
            KEEP => &[
                "Mass",
                "adcs",
                "equipment",
                "launchPad",
                "mission",
                "payload",
                "stableDate",
                "status",
                "transmitterFrequencies",
                "vmag",
            ],
            _ => return false,
        };
        for path in paths {
            schema.known.remove(*path);
        }
        self.valid_schema(&schema)
    }
    fn valid_schema(&self, schema: &Self) -> bool {
        let valid = |c: &Counts| {
            c.seen <= self.rows
                && c.nonempty <= c.seen
                && c.parsed_empty <= c.nonempty
                && c.skipped_identity <= c.nonempty
        };
        self.known.keys().eq(schema.known.keys())
            && self.known.values().all(valid)
            && self.unknown_sha256.len() <= LIMIT
            && self.unknown_sha256.iter().all(|(key, c)| {
                key.len() == 64 && key.bytes().all(|b| b.is_ascii_hexdigit()) && valid(c)
            })
            && self.tle_epoch.iter().all(|(k, &n)| {
                n <= self.rows
                    && matches!(
                        k.as_str(),
                        "valid"
                            | "missing_pair"
                            | "unassigned"
                            | "identity_conflict"
                            | "invalid_format"
                            | "invalid_date"
                            | "invalid_orbit"
                            | "skipped_identity"
                    )
            })
    }
    pub(crate) fn save(
        &self,
        tx: &Transaction,
        feed: &str,
        at: &str,
        written: usize,
    ) -> Result<()> {
        if !self.valid(feed) {
            return Err("invalid input audit".into());
        }
        tx.execute_batch("CREATE TABLE IF NOT EXISTS catalogue_input_audit(
            feed TEXT PRIMARY KEY, recorded_at TEXT NOT NULL, projected_rows INTEGER NOT NULL, stats TEXT NOT NULL
        ) WITHOUT ROWID;")?;
        tx.execute("INSERT INTO catalogue_input_audit(feed,recorded_at,projected_rows,stats) VALUES(?,?,?,?)
        ON CONFLICT(feed) DO UPDATE SET recorded_at=excluded.recorded_at, projected_rows=excluded.projected_rows, stats=excluded.stats",
        params![feed,at,i64::try_from(written)?,serde_json::to_string(self)?])?;
        Ok(())
    }
}

pub(super) fn latest(db: &Connection, tables: &Value) -> Result<Value> {
    let mut out = json!({});
    let available = db.table_exists(Some("main"), "catalogue_input_audit")?;
    for (feed, table, stamp) in [
        (TRACK, "space_track_satcat", "updated_at"),
        (DISCOS, "discos_objects", "updated_at"),
        (KEEP, "keeptrack_object", "fetched_at"),
    ] {
        out[feed] = json!({"state":"not_recorded"});
        if !available {
            continue;
        }
        let Some((at,written,stats))=db.query_row("SELECT recorded_at,projected_rows,CASE WHEN length(CAST(stats AS BLOB))<=65536 THEN stats END FROM main.catalogue_input_audit WHERE feed=?",[feed],|r|
            Ok((r.get::<_,String>(0)?,r.get::<_,i64>(1)?,r.get::<_,Option<String>>(2)?))).optional()? else {continue};
        if written <= 0 || at.len() > 48 || at.chars().any(char::is_control) {
            out[feed] = json!({"state":"invalid"});
            continue;
        }
        let Some(input) = stats
            .and_then(|s| serde_json::from_str::<Input>(&s).ok())
            .filter(|a| a.valid(feed) || a.previous_projection(feed))
        else {
            out[feed] = json!({"state":"invalid"});
            continue;
        };
        let matches = tables[table]["rows"].as_u64() == Some(written as u64)
            && tables[table]["nonempty"][stamp].as_u64() == Some(written as u64)
            && db.query_row(
                &format!("SELECT NOT EXISTS(SELECT 1 FROM main.{table} WHERE {stamp} IS NOT ?1)"),
                [&at],
                |r| r.get::<_, bool>(0),
            )?;
        let pending = if feed == KEEP {
            Some(pending_audit(
                db,
                &at,
                input
                    .tle_epoch
                    .get("skipped_identity")
                    .copied()
                    .unwrap_or(0),
            )?)
        } else {
            None
        };
        let state = if !matches || pending.as_ref().is_some_and(|p| p["state"] == "stale") {
            "stale"
        } else if !input.valid(feed)
            || pending.as_ref().is_some_and(|p| p["state"] != "same_batch")
            || input.rows < written as u64
            || input.overflow_occurrences > 0
        {
            "partial"
        } else {
            "same_batch"
        };
        out[feed] = json!({"state":state,"recorded_at":at,"projected_rows":written,"input":input});
        if let Some(pending) = pending {
            out[feed]["pending"] = pending;
        }
        if matches {
            for f in CATALOGUE_FIELDS.iter().filter(|f| f.feed == feed) {
                if let Some((_, col)) = f.projection {
                    out[feed]["projected_nonempty"][f.key] = tables[table]["nonempty"][col].clone();
                }
            }
        }
    }
    Ok(out)
}

fn pending_audit(db: &Connection, at: &str, expected: u64) -> Result<Value> {
    let table = super::table(db, "keeptrack_pending")?;
    if table["state"] == "missing" {
        return Ok(json!({"state":"not_recorded","expected":expected}));
    }
    let valid = table["rows"] == expected
        && db.query_row(
            "SELECT NOT EXISTS(SELECT 1 FROM main.keeptrack_pending WHERE fetched_at IS NOT ?
         OR norad_id IS NOT NULL OR cospar_id IS NOT NULL OR source_key IS NULL
         OR length(source_key)<>72 OR substr(source_key,1,8)<>'pending:'
         OR substr(source_key,9) GLOB '*[^0-9a-f]*')",
            [at],
            |r| r.get::<_, bool>(0),
        )?;
    let mut result = json!({"state":if valid {"same_batch"} else {"stale"},
        "expected":expected,"rows":table["rows"]});
    if valid {
        for f in CATALOGUE_FIELDS.iter().filter(|f| f.feed == KEEP) {
            if let Some((_, column)) = f.projection {
                result["nonempty"][f.key] = table["nonempty"][column].clone();
            }
        }
    }
    Ok(result)
}

#[test]
fn previous_audit_is_partial_and_does_not_grant_coverage() -> Result<()> {
    let db = Connection::open_in_memory()?;
    db.execute_batch(
        "CREATE TABLE space_track_satcat(updated_at);INSERT INTO space_track_satcat VALUES('t');
        CREATE TABLE catalogue_input_audit(feed,recorded_at,projected_rows,stats);",
    )?;
    let mut input = Input::new(TRACK);
    input.track(&json!({"SATNAME":"example"}));
    for name in ["OBJECT_NAME", "OBJECT_ID", "OBJECT_NUMBER"] {
        input.known.remove(name);
    }
    db.execute(
        "INSERT INTO catalogue_input_audit VALUES(?,'t',1,?)",
        params![TRACK, serde_json::to_string(&input)?],
    )?;
    let tables = json!({"space_track_satcat":{"rows":1,"nonempty":{"updated_at":1}}});
    assert_eq!(latest(&db, &tables)?[TRACK]["state"], "partial");
    input.known.remove("SATNAME");
    db.execute(
        "UPDATE catalogue_input_audit SET stats=?",
        [serde_json::to_string(&input)?],
    )?;
    assert_eq!(latest(&db, &tables)?[TRACK]["state"], "invalid");
    Ok(())
}
#[test]
fn bounded_redacted_input_and_rollback() -> Result<()> {
    let mut db = Connection::open_in_memory()?;
    let mut input = Input::new(TRACK);
    let mut r = json!({"COMMENT":"null","INCLINATION":0,"RCS_SIZE":null,"SATNAME":"privateValue"});
    for n in 0..LIMIT + 2 {
        r[format!("privateField{n}")] = json!("privateValue");
    }
    input.track(&r);
    assert_eq!(input.known["COMMENT"].parsed_empty, 1);
    assert_eq!(input.known["INCLINATION"].nonempty, 1);
    assert_eq!(input.known["RCS_SIZE"].seen, 1);
    assert_eq!(input.known["RCS_SIZE"].nonempty, 0);
    assert_eq!(input.unknown_sha256.len(), LIMIT);
    assert_eq!(input.overflow_occurrences, 2);
    let stats = serde_json::to_string(&input)?;
    assert!(stats.len() < 32768 && !stats.contains("private"));
    let tx = db.transaction()?;
    input.save(&tx, TRACK, "t", 1)?;
    tx.rollback()?;
    assert!(!db.table_exists(None, "catalogue_input_audit")?);
    let tx = db.transaction()?;
    input.save(&tx, TRACK, "t", 1)?;
    tx.commit()?;
    db.execute("UPDATE catalogue_input_audit SET stats='privateValue'", [])?;
    let output = latest(&db, &json!({}))?;
    assert_eq!(output[TRACK]["state"], "invalid");
    assert_eq!(output[DISCOS]["state"], "not_recorded");
    assert!(!output.to_string().contains("private"));
    Ok(())
}

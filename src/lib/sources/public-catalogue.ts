import type Database from "better-sqlite3";
import { parseManifest } from "./starlink-public";

export const endpoints = {
  satcat: "https://celestrak.org/pub/satcat.csv",
  gp: "https://celestrak.org/NORAD/elements/gp.php?GROUP=active&FORMAT=csv",
  manifest: "https://api.starlink.com/public-files/ephemerides/MANIFEST.txt",
  socrates: "https://celestrak.org/SOCRATES/sort-minRange.csv",
};
export type PublicFeed = keyof typeof endpoints;
export const hours = { satcat: 24, gp: 2, manifest: 2, socrates: 8 };
const fields = {
  satcat: "OBJECT_NAME,OBJECT_ID,NORAD_CAT_ID,OBJECT_TYPE,OPS_STATUS_CODE,OWNER,LAUNCH_DATE,LAUNCH_SITE,DECAY_DATE,PERIOD,INCLINATION,APOGEE,PERIGEE,RCS,DATA_STATUS_CODE,ORBIT_CENTER,ORBIT_TYPE",
  gp: "OBJECT_NAME,OBJECT_ID,EPOCH,MEAN_MOTION,ECCENTRICITY,INCLINATION,RA_OF_ASC_NODE,ARG_OF_PERICENTER,MEAN_ANOMALY,EPHEMERIS_TYPE,CLASSIFICATION_TYPE,NORAD_CAT_ID,ELEMENT_SET_NO,REV_AT_EPOCH,BSTAR,MEAN_MOTION_DOT,MEAN_MOTION_DDOT",
};
export function initPublic(db: Database.Database) {
  db.exec(`
    CREATE TABLE IF NOT EXISTS public_sync (
      feed TEXT PRIMARY KEY, checked INTEGER NOT NULL, received INTEGER,
      rows INTEGER, modified TEXT, error TEXT);
    CREATE TABLE IF NOT EXISTS ct_satcat (
      norad INTEGER PRIMARY KEY, name TEXT NOT NULL, intl TEXT, kind TEXT, status TEXT, owner TEXT,
      launch TEXT, site TEXT, decay TEXT, period REAL, inclination REAL, apogee REAL, perigee REAL,
      rcs REAL, data_status TEXT, center TEXT, orbit_type TEXT);
    CREATE TABLE IF NOT EXISTS ct_gp (
      norad INTEGER PRIMARY KEY, name TEXT NOT NULL, intl TEXT, epoch TEXT NOT NULL,
      motion REAL, eccentricity REAL, inclination REAL, raan REAL, argp REAL, anomaly REAL,
      ephemeris INTEGER, classification TEXT, element INTEGER, revolution INTEGER,
      bstar REAL, dot REAL, ddot REAL);
    CREATE TABLE IF NOT EXISTS sl_index (norad INTEGER PRIMARY KEY, name TEXT NOT NULL);
    CREATE VIEW IF NOT EXISTS public_index AS
      SELECT norad,name FROM ct_satcat
      UNION ALL SELECT norad,name FROM ct_gp WHERE norad NOT IN (SELECT norad FROM ct_satcat)
      UNION ALL SELECT norad,name FROM sl_index WHERE norad NOT IN (SELECT norad FROM ct_satcat)
        AND norad NOT IN (SELECT norad FROM ct_gp);
  `);
}

export function claim(db: Database.Database, feed: PublicFeed, now: number) {
  return db.prepare(`INSERT INTO public_sync(feed,checked) VALUES (?,?)
    ON CONFLICT(feed) DO UPDATE SET checked=excluded.checked
    WHERE checked<=?`).run(feed, now, now - hours[feed] * 3600000).changes === 1;
}

function finite(value: string) {
  if (!value.trim() || !Number.isFinite(Number(value))) throw Error("invalid number");
  return Number(value);
}

// Keep sources separate: an element set is neither an observation nor a definitive trajectory.
export function replaceCatalogue(db: Database.Database, feed: Exclude<PublicFeed, "socrates">, text: string) {
  const table = { satcat:"ct_satcat", gp:"ct_gp", manifest:"sl_index" }[feed];
  return db.transaction(() => {
    const previous = db.prepare("SELECT count(*) FROM " + table).pluck().get() as number;
    const epoch = feed === "gp" ? db.prepare("SELECT max(epoch) FROM ct_gp").pluck().get() as string | null : null;
    db.exec("DELETE FROM " + table);
    const lines = text.trim().split(/\r?\n/);
    let count = 0;
    if (feed === "manifest") {
      const put = db.prepare("INSERT INTO sl_index VALUES (?,?)");
      for (const entry of parseManifest(text)) {
        put.run(entry.noradId,entry.objectName);
        count++;
      }
      if (count !== lines.length) throw Error("invalid manifest");
    } else {
      if (lines.shift() !== fields[feed] || !text.endsWith("\n")) throw Error("invalid CSV header or ending");
      const put = db.prepare("INSERT INTO " + table + " VALUES (" + Array(17).fill("?").join(",") + ")");
      for (const line of lines) {
        // The feed is normally unquoted. Also accept quoted names containing commas.
        const row = line.split(/,(?=(?:[^"]*"[^"]*")*[^"]*$)/).map(v => v.trim().replace(/^"(.*)"$/, "$1").replaceAll('""','"'));
        const id = Number(row[feed === "gp" ? 11 : 2]);
        if (row.length !== 17 || !Number.isSafeInteger(id) || id <= 0 || !row[0]) throw Error("invalid row " + (count + 2));
        if (feed === "satcat") {
          put.run(id,row[0],row[1],...row.slice(3,8),row[8] || null,
            ...row.slice(9,14).map(v => v ? finite(v) : null),...row.slice(14));
        } else {
          const date = row[2].endsWith("Z") ? row[2] : row[2]+"Z";
          const elements = row.slice(3,10).map(finite);
          if (!Number.isFinite(Date.parse(date)) || elements[0] <= 0 || elements[1] < 0 ||
              elements[1] >= 1 || elements[2] < 0 || elements[2] > 180) throw Error("invalid GP elements");
          put.run(id,row[0],row[1],date,...elements,row[10],...row.slice(12).map(finite));
        }
        count++;
      }
    }
    if (!count || count < previous * 0.9) throw Error("empty or sharply reduced snapshot");
    if (epoch && (db.prepare("SELECT max(epoch) FROM ct_gp").pluck().get() as string) < epoch) throw Error("older GP");
    return count;
  })();
}

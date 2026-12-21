import { readFileSync } from "node:fs";
import { join } from "node:path";
import { getDb } from "@/db";
import { parseManifest } from "@/lib/sources/starlink-public";

type LocalArc = {
  norad: number;
  name: string;
  id: string;
  start: string;
  end: string;
  points: number;
  altitude?: number;
};

type RecordInfo = {
  name: string; arc?: LocalArc;
  kind?: string; launch?: string; decay?: string; owner?: string;
  perigee?: number; apogee?: number; inclination?: number;
  epoch?: string; motion?: number; eccentricity?: number; raan?: number; argp?: number; anomaly?: number;
};

/** Names in the public index do not imply that we hold a trajectory. */
export function localCatalogue(q: string, norad: string, offset: number, limit: number, tracked = false, gpOnly = false) {
  const { sqlite } = getDb();
  const synced = !!sqlite.prepare("SELECT 1 FROM sqlite_master WHERE name='public_index'").get() &&
    !!sqlite.prepare("SELECT 1 FROM public_sync WHERE feed='satcat' AND received IS NOT NULL").get();
  const arcs = sqlite.prepare(`
    SELECT i.norad_id AS norad, o.object_name AS name, t.id,
           t.start_at AS start, t.end_at AS end, t.point_count AS points
      FROM itc_origins i JOIN trajectories t ON t.id=i.trajectory_id
      JOIN objects o ON o.id=t.object_id
     WHERE t.upload_type='definitive' AND t.file_format='itc'
     ORDER BY t.end_at DESC, t.uploaded_at DESC`).all() as LocalArc[];
  const index = new Map<number, RecordInfo>();
  for (const arc of arcs) {
    if (!index.has(arc.norad)) index.set(arc.norad, { name: arc.name, arc });
  }
  const localCount = index.size;
  const file = join(process.env.SPACE_SAFETY_CACHE_DIR ?? "data/ephemeris-cache", "MANIFEST.txt");
  if (!synced) {
    try {
      for (const entry of parseManifest(readFileSync(file, "utf8"))) {
        if (!index.has(entry.noradId)) index.set(entry.noradId, { name: entry.objectName });
      }
    } catch (error) {
      if ((error as NodeJS.ErrnoException).code !== "ENOENT") throw error;
    }
  }
  const needle = q.trim().toUpperCase();
  const hits = gpOnly ? [] : [...index].filter(([id, item]) =>
    (!tracked || item.arc) && (!norad.trim() || id === Number(norad)) &&
    (item.name.toUpperCase().includes(needle) || String(id) === needle));
  // Only fetch the first state for visible cards. Height above a mean Earth
  // sphere is approximate and belongs to the arc start, not the current time.
  const rows = hits.slice(offset, offset + limit);
  let total = index.size;
  let matched = hits.length;
  const sources = synced ? sqlite.prepare("SELECT feed,rows,received,error FROM public_sync ORDER BY feed").all() as
    {feed:string;rows:number|null;received:number|null;error:string|null}[] : [];
  if (synced) {
    // Apply filters to the union before paging so local ITC does not crowd out other providers.
    const extras = sqlite.prepare("SELECT value FROM json_each(?) WHERE value NOT IN (SELECT norad FROM public_index)")
      .pluck().all(JSON.stringify([...index.keys()])) as number[];
    total = Number(sqlite.prepare("SELECT count(*) FROM public_index").pluck().get()) + extras.length;
    if (!tracked) {
      rows.length = 0;
      const base = gpOnly ? " FROM ct_gp p WHERE 1" :
        " FROM (SELECT norad,name FROM public_index UNION ALL SELECT json_extract(value,'$[0]'),json_extract(value,'$[1]') FROM json_each(?)) p WHERE 1";
      const args: (string|number)[] = gpOnly ? [] : [JSON.stringify(extras.map(id=>[id,index.get(id)?.name]))];
      let where = base;
      if (norad.trim()) { where += " AND p.norad=?"; args.push(Number(norad) || -1); }
      if (needle) {
        where += " AND (instr(upper(p.name),?) OR p.norad=?)";
        args.push(needle,Number(needle) || -1);
      }
      matched = !gpOnly && where === base ? total : sqlite.prepare("SELECT count(*)"+where).pluck().get(...args) as number;
      const visible = sqlite.prepare("SELECT p.norad,p.name" + where +
        " ORDER BY p.norad DESC LIMIT ? OFFSET ?").all(...args,limit,offset) as
        {norad:number;name:string}[];
      for (const item of visible) rows.push([item.norad,{name:item.name,arc:index.get(item.norad)?.arc}]);
    }
    const details = sqlite.prepare(`SELECT c.kind,c.launch,c.decay,c.owner,c.perigee,c.apogee,
      coalesce(g.inclination,c.inclination) AS inclination,g.epoch,g.motion,g.eccentricity,g.raan,g.argp,g.anomaly
      FROM (SELECT ? AS norad) AS p LEFT JOIN ct_satcat c USING(norad) LEFT JOIN ct_gp g USING(norad)`);
    for (const [id, item] of rows) Object.assign(item,details.get(id));
  }
  const prefix = sqlite.prepare("SELECT substr(file_text,1,1024) FROM trajectory_files WHERE trajectory_id=?").pluck();
  for (const [, { arc }] of rows) {
    if (!arc) continue;
    const first = String(prefix.get(arc.id)).split(/\r?\n/).find(line => /^\d{13}\.\d+\s/.test(line));
    if (!first) continue;
    const xyz = first.split(/\s+/).slice(1, 4).map(Number);
    const height = Math.hypot(...xyz) - 6371;
    if (xyz.length === 3 && height > 0 && Number.isFinite(height)) arc.altitude = Math.round(height);
  }
  return { total, localCount, matched, rows, sources, gpOnly };
}

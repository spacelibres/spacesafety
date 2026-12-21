import { getDb } from "@/db";

export const feeds = {
  radio: "https://network.satnogs.org/api/observations/?status=good",
  solar: "https://services.swpc.noaa.gov/json/goes/primary/xrays-1-day.json",
};
type Source = keyof typeof feeds;
export const interval = 300_000;
export type Radio = { id: number; at: number; start: number; name: string; norad: number; station: number; frames: number };
export type Solar = { at: number; satellite: number; flux: number };

function time(value: unknown) {
  return typeof value === "string" && /Z$/.test(value) ? Date.parse(value) : NaN;
}

function positiveId(n: unknown): n is number {
  return typeof n === "number" && Number.isSafeInteger(n) && n > 0;
}

export function radioRecords(data: unknown, now: number) {
  const records = new Map<number, Radio>();
  if (!Array.isArray(data)) return [];
  for (const r of data) {
    if (r?.status !== "good" || !positiveId(r.id) || !positiveId(r.norad_cat_id) ||
        !positiveId(r.ground_station) || !Array.isArray(r.demoddata)) continue;
    const at = time(r.end);
    const start = time(r.start);
    if (!(start < at && at <= now)) continue;
    const frames = r.demoddata.filter((d: {payload_demod?: unknown}) =>
      typeof d?.payload_demod === "string" && d.payload_demod.length > 0).length;
    if (!frames) continue;
    const name = typeof r.tle0 === "string" ? r.tle0.replace(/^0\s+/, "").trim().slice(0, 80) : "";
    records.set(r.id, { id:r.id, at, start, name, norad:r.norad_cat_id, station:r.ground_station, frames });
  }
  return [...records.values()].sort((a,b) => b.at - a.at).slice(0, 25);
}

export function solarRecords(data: unknown, now: number) {
  const samples = new Map<number, Solar>();
  if (!Array.isArray(data)) return [];
  for (const r of data) {
    const at = time(r?.time_tag);
    if (!(at <= now && at > now - 86400000) || r.energy !== "0.1-0.8nm" ||
        !positiveId(r.satellite) || !Number.isFinite(r.flux) || r.flux <= 0 ||
        r.electron_contaminaton || r.electron_contamination) continue;
    samples.set(at, { at, satellite:r.satellite, flux:r.flux });
  }
  return [...samples.values()].sort((a,b) => b.at - a.at).slice(0,1440);
}

export function observations() {
  const query = getDb().sqlite.prepare("SELECT payload, received_at, checked_at FROM observation_feed WHERE source=?");
  function read<T>(key: Source) {
    const row = query.get(key) as {payload:string | null; received_at:number | null; checked_at:number} | undefined;
    return {
      rows: (row?.payload ? JSON.parse(row.payload) : []) as T[],
      received: row?.received_at ?? null,
      checked: row?.checked_at ?? 0,
    };
  }
  return { radio: read<Radio>("radio"), solar: read<Solar>("solar") };
}

async function readFeed(key: Source) {
  const response = await fetch(feeds[key], {
    signal: AbortSignal.timeout(20000), cache:"no-store", redirect:"error",
    headers:{accept:"application/json"},
  });
  if (!response.ok || !response.body) throw Error("HTTP " + response.status);
  const reader = response.body.getReader();
  const parts: Buffer[] = [];
  let size = 0;
  for (;;) {
    const {done,value} = await reader.read();
    if (done) break;
    size += value.length;
    if (size > 4 * 1024 * 1024) {
      await reader.cancel();
      throw Error("Observation response too large");
    }
    parts.push(Buffer.from(value));
  }
  return JSON.parse(Buffer.concat(parts).toString("utf8")) as unknown;
}

// Claim a refresh in SQLite before any network traffic. Page visits share
// this limit across processes. Failed calls retain the last good snapshot.
export async function syncObservations() {
  const { sqlite } = getDb();
  return Promise.all((["radio","solar"] as const).map(async key => {
    const now = Date.now();
    const claim = sqlite.prepare(`INSERT INTO observation_feed(source,checked_at) VALUES (?,?)
      ON CONFLICT(source) DO UPDATE SET checked_at=excluded.checked_at
      WHERE observation_feed.checked_at <= ?`).run(key, now, now - interval);
    if (!claim.changes) return { key, status:"cached" };
    try {
      const input = await readFeed(key);
      const received = Date.now();
      const rows = key === "radio" ? radioRecords(input,received) : solarRecords(input,received);
      const before = observations()[key].rows[0];
      if (!rows.length || (before && before.at > rows[0].at)) throw Error("Empty or older observation snapshot");
      sqlite.prepare("UPDATE observation_feed SET payload=?, received_at=? WHERE source=? AND checked_at=?")
        .run(JSON.stringify(rows),received,key,now);
      return { key, status:"updated", count:rows.length, latest:new Date(rows[0].at).toISOString() };
    } catch {
      return { key, status:"unavailable" };
    }
  }));
}

import assert from "node:assert/strict";
import { mkdtempSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { closeDb, getDb } from "../src/db";
import { formatDoyTimestamp } from "../src/lib/orbit/itc";
import { ingestStarlinkObject, refreshCatalogEntry } from "../src/lib/sources/starlink-ingest";
import { parseManifest } from "../src/lib/sources/starlink-public";
import { EphemerisDownloader } from "../tools/lib/downloader";
import { claimPendingJobs, MAX_JOB_ATTEMPTS, requeueStale } from "../src/lib/api/screening-service";

async function main() {
  process.env.SPACE_SAFETY_DB = ":memory:";
  delete process.env.SPACE_SAFETY_BASE_DB;
  delete process.env.SPACE_SAFETY_DATA_DIR;
  const cacheDir = mkdtempSync(join(tmpdir(), "ss-light-"));
  try {
    const downloader = new EphemerisDownloader({ outDir: cacheDir, tries: 1 });
    const name = "STARLINK-12345";
    const path = join(cacheDir, name + ".txt");
    for (const kind of ["ocm", "text"] as const) {
      const result = await downloader.download("https://example.invalid/" + name + ".txt", path, kind);
      assert.match(result.error ?? "", /OCM storage disabled/);
    }
    assert.deepEqual(readdirSync(cacheDir), []);
    const [entry] = parseManifest("MEME_50001_STARLINK-12345_1_Operational_123_UNCLASSIFIED.txt");
    const options = { localOnly: true, cacheDir };
    await assert.rejects(ingestStarlinkObject(name, null, options), /manifest/);
    await assert.rejects(ingestStarlinkObject(name, entry, options), /cached ITC/);
    const start = Math.floor(Date.now() / 1000) * 1000;
    const iso = (ms: number) => new Date(ms).toISOString();
    const lines = [`ephemeris_start:${iso(start)} ephemeris_stop:${iso(start + 660000)} step_size:60`, "UVW"];
    for (let i = 0; i < 12; i++) {
      lines.push(formatDoyTimestamp(start + i * 60000) + " 6900 0 0 0 7.6 0",
        "1 0 1 0 0 1 0", "0 0 1 0 0 0 0", "1 0 0 0 0 0 1");
    }
    writeFileSync(join(cacheDir, name + ".itc"), lines.slice(0, -4).join("\n"));
    await assert.rejects(ingestStarlinkObject(name, entry, options), /Incomplete ITC/);
    writeFileSync(join(cacheDir, name + ".itc"), lines.join("\n"));
    const first = await ingestStarlinkObject(name, entry, options);
    assert.equal(first.noradId, 50001);
    assert.deepEqual(first.feeds.map(f => f.feed), ["itc"]);
    assert.equal((await ingestStarlinkObject(name, entry, options)).feeds[0].reused, true);
    const { sqlite } = getDb();
    assert.deepEqual(sqlite.prepare("SELECT file_format FROM trajectories").all(), [{ file_format: "itc" }]);
    assert.deepEqual(readdirSync(cacheDir), [name + ".itc"]);
    const original = sqlite.prepare("SELECT * FROM catalog").get() as {object_id:string};
    sqlite.exec(`INSERT INTO trajectories(id,object_id,operator_id,upload_type,state_source,file_format,start_at,end_at,uploaded_at,created_at,seq)
      SELECT 'expired',object_id,operator_id,'definitive',state_source,'itc','2001-01-01','2001-01-08',uploaded_at,created_at,100 FROM trajectories
      UNION ALL SELECT 'private',object_id,operator_id,'hypothetical',state_source,'itc','2001-01-01','2099-01-01',uploaded_at,created_at,101 FROM trajectories`);
    refreshCatalogEntry(original.object_id);
    assert.deepEqual(sqlite.prepare("SELECT * FROM catalog").all(), [original]);
    sqlite.exec("INSERT INTO screening_jobs(id,trajectory_id,created_at,seq) VALUES('job','primary','now',1)");
    for (let i = 0; i < MAX_JOB_ATTEMPTS; i++) {
      assert.equal(claimPendingJobs(1, "worker").length, 1);
      sqlite.exec("UPDATE screening_jobs SET dispatched_at='2000-01-01'");
      requeueStale();
    }
    assert.equal(claimPendingJobs(1, "worker").length, 0);
    assert.deepEqual(sqlite.prepare("SELECT status FROM screening_jobs").get(), { status: "failed" });
    console.log("Lightweight Starlink ingest, deduplication and bounded retries passed.");
  } finally {
    closeDb();
    rmSync(cacheDir, { recursive: true, force: true });
  }
}

void main();

import assert from "node:assert/strict";
import { readFileSync, readdirSync, statSync, statfsSync, watch, writeFileSync } from "node:fs";
import { cpus, totalmem } from "node:os";
import { join } from "node:path";
import { setTimeout as delay } from "node:timers/promises";
import Database from "better-sqlite3";
import { getDb } from "../src/db";
import { ingestStarlinkObject } from "../src/lib/sources/starlink-ingest";
import { parseManifest } from "../src/lib/sources/starlink-public";
import { AcceptanceSpace, EPOCH, itcFixture } from "./lib/acceptance";

// Local regression limits only. Deployment sizing requires a separate workload.
const budget = Object.freeze({
  objects: 8, points: 181, stepSeconds: 60, refreshSeconds: 3600, concurrency: 1,
  rssMiB: 384, diskMiB: 16, roundMs: 15000, networkBytes: 0,
});

class ResourceReplay {
  private readonly space = new AcceptanceSpace();
  private readonly names = new Set<string>();
  private requests = 0;

  async run() {
    const { root } = this.space;
    const volume = statfsSync(root);
    const watcher = watch(root, (_, file) => { if (file) this.names.add(file); });
    const fetchOriginal = globalThis.fetch;
    globalThis.fetch = async () => { this.requests++; throw new Error("Offline replay attempted fetch"); };
    try {
      console.log(JSON.stringify({ budget, cpu: cpus()[0]?.model, ram: totalmem(), node: process.version,
        diskAvailable: volume.bavail * volume.bsize, epoch: new Date(EPOCH).toISOString() }));
      const { sqlite } = getDb();
      sqlite.pragma("temp_store = MEMORY");
      let previous = 0;
      for (const round of ["initial", "repeat", "update"]) {
        const t = performance.now();
        const revision = Number(round === "update");
        const start = EPOCH + revision * budget.refreshSeconds * 1000;
        const manifest = Array.from({ length: budget.objects }, (_, i) =>
          `MEME_${50001+i}_STARLINK-${12345+i}_${revision+1}_Operational_${start/1000}_UNCLASSIFIED.txt`).join("\n");
        const manifestPath = join(root, "MANIFEST.txt");
        writeFileSync(manifestPath, manifest);
        const entries = parseManifest(readFileSync(manifestPath, "utf8"));
        assert.equal(entries.length, budget.objects);
        for (const [i, entry] of entries.entries()) {
          writeFileSync(join(root, entry.objectName + ".itc"), itcFixture(i, start, budget.points));
          const result = await ingestStarlinkObject(entry.objectName, entry, { cacheDir: root, localOnly: true });
          assert.equal(result.feeds[0].reused, round === "repeat");
          const active = sqlite.prepare(`SELECT t.start_at, t.end_at, p.manifest_file, p.epoch, p.norad_id
            FROM catalog c JOIN trajectories t ON t.id=c.trajectory_id
            JOIN itc_origins p ON p.trajectory_id=t.id WHERE c.object_id=?`).get(result.objectId);
          assert.deepEqual(active, { start_at: new Date(start).toISOString(), epoch: new Date(start).toISOString(),
            end_at: new Date(start + (budget.points-1)*60000).toISOString(),
            norad_id: entry.noradId, manifest_file: entry.fileName });
        }
        const stats = sqlite.prepare(`SELECT COUNT(*) AS bodies, SUM(length(CAST(file_text AS BLOB))) AS bytes,
          SUM(CASE WHEN t.file_format='ocm' OR instr(f.file_text,'CCSDS_OCM_VERS') THEN 1 ELSE 0 END) AS ocm
          FROM trajectory_files f JOIN trajectories t ON t.id=f.trajectory_id`).get() as Record<string, number>;
        await delay(25);
        const files = Object.fromEntries(readdirSync(root).map(name => [name, statSync(join(root,name)).size]));
        const disk = Object.values(files).reduce((a,b) => a + b, 0);
        const elapsed = performance.now() - t;
        const rssMiB = process.resourceUsage().maxRSS / 1024;
        console.log(JSON.stringify({ round, ...stats, delta: stats.bytes - previous, coverageSeconds: (budget.points-1)*60,
          files, disk, rssMiB, elapsedMs: elapsed, fetchCalls: this.requests, networkBytes: 0 }));
        assert.equal(stats.bodies, budget.objects * (revision + 1));
        if (round === "repeat") assert.equal(stats.bytes, previous);
        previous = stats.bytes;
        assert.equal(stats.ocm, 0);
        assert.equal(this.requests, 0);
        assert.ok(rssMiB <= budget.rssMiB && disk <= budget.diskMiB * 1048576 && elapsed <= budget.roundMs);
        for (const name of new Set([...this.names, ...Object.keys(files)])) {
          assert.match(name, /^(?:base\.sqlite(?:-wal|-shm|-journal)?|MANIFEST\.txt|STARLINK-\d+\.itc)$/);
        }
      }
      // Rehearse recovery only on the freshly created ITC fixture database.
      // Never copy a production database or restore over the active handle.
      watcher.close();
      const backup = join(root, "recovery.sqlite");
      await sqlite.backup(backup);
      const recovered = new Database(backup, { readonly: true, fileMustExist: true });
      try {
        assert.equal(recovered.pragma("integrity_check", { simple: true }), "ok");
        for (const table of ["catalog", "trajectories", "trajectory_files", "itc_origins"]) {
          const query = "SELECT * FROM " + table + " ORDER BY rowid";
          assert.deepEqual(recovered.prepare(query).all(), sqlite.prepare(query).all(), table);
        }
        console.log("Isolated recovery: integrity and four business tables match");
      } finally {
        recovered.close();
      }
    } finally {
      watcher.close();
      globalThis.fetch = fetchOriginal;
      this.space.close();
    }
  }
}

void new ResourceReplay().run();

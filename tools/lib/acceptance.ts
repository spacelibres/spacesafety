import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { closeDb } from "../../src/db";
import { formatDoyTimestamp } from "../../src/lib/orbit/itc";

export const EPOCH = Date.UTC(2032, 0, 1);

/** Run each acceptance command in its own process with private, disposable stores. */
export class AcceptanceSpace {
  readonly root = mkdtempSync(join(tmpdir(), "ss-accept-"));
  readonly db = join(this.root, "base.sqlite");

  constructor() {
    for (const key of Object.keys(process.env)) {
      if (key.startsWith("SPACE_SAFETY_")) delete process.env[key];
    }
    process.env.SPACE_SAFETY_DB = this.db;
    process.env.SPACE_SAFETY_ST_BUDGET_DIR = this.root;
    process.env.SPACE_SAFETY_CACHE_DIR = this.root;
    process.env.SPACE_SAFETY_WIDE_DB = join(this.root, "wide.sqlite");
  }

  close() {
    closeDb();
    rmSync(this.root, { recursive: true, force: true });
  }
}

/** Circular, two-body ITC fixtures. Offset the delivered arc without changing the orbit. */
export function itcFixture(index: number, start: number, count: number): string {
  const iso = (ms: number) => new Date(ms).toISOString();
  const lines = [
    "created:" + iso(start),
    "ephemeris_start:" + iso(start) + " ephemeris_stop:" + iso(start + (count - 1) * 60000) + " step_size:60",
    "ephemeris_source:synthetic", "UVW",
  ];
  const r = 6900 + index;
  const v = Math.sqrt(398600.4418 / r);
  for (let i = 0; i < count; i++) {
    const ms = start + i * 60000;
    const theta = index + (ms - EPOCH) / 1000 * v / r;
    const x = Math.cos(theta), y = Math.sin(theta);
    lines.push([formatDoyTimestamp(ms), r*x, r*y, 0, -v*y, v*x, 0].join(" "),
      "0.01 0 0.01 0 0 0.01 0", "0 0 1e-8 0 0 0 0", "1e-8 0 0 0 0 0 1e-8");
  }
  return lines.join("\n");
}

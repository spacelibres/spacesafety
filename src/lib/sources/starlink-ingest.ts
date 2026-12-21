/** Explicit ITC imports only. Historical OCM rows remain readable. */
import { existsSync, readFileSync } from "node:fs";
import { join } from "node:path";

import { getDb, nextSeq } from "@/db";
import { catalog, itcOrigins, objectPhysics, objects, operators, trajectoryFiles, trajectories } from "@/db/schema";
import { selectReference } from "@/lib/orbit/catalog-policy";
import { normaliseTrajectory } from "@/lib/api/validate-trajectory";
import {
  fetchItcText,
  parseManifest,
  MAX_PLAUSIBLE_NORAD,
  type ManifestEntry,
} from "@/lib/sources/starlink-public";
import { and, eq, ne } from "drizzle-orm";

/** Which vendor feed a stored trajectory came from. */
export type FeedKind = "itc";

export interface IngestOptions {
  /** Operator the object belongs to; created if missing. */
  operatorId?: string;
  operatorName?: string;
  localOnly?: boolean;
  /** Overall per-request timeout, ms. */
  timeoutMs?: number;
  onLog?: (message: string) => void;
  cacheDir?: string;
}

export interface IngestedFeed {
  feed: FeedKind;
  trajectoryId: string;
  pointCount: number;
  startAt: string;
  endAt: string;
  hasCovariance: boolean;
  /** True when this exact file was already stored and nothing was written. */
  reused: boolean;
}

export interface IngestResult {
  objectId: string;
  objectName: string;
  noradId: number | null;
  feeds: IngestedFeed[];
  warnings: string[];
}

/**
 * Hard-body radius to fall back on when the physical table has no row, metres.
 *
 * This used to be **8.83 m** for every Starlink, which was the vehicle's *span*
 * (8.86 m) mistaken for a radius — an error of 7.8× in radius and 60× in collision
 * cross-section. The value below is the published `hbrMeanMeters` for
 * STARLINK-1008 from Spacebook's derived physical model, used only when
 * `object_physics` has no row for the object.
 */
const STARLINK_FALLBACK_HBR_M = 1.139;

/**
 * The hard-body radius to store for an object, in metres.
 *
 * Prefers Spacebook's derived `hbrMeanMeters`, falling back to a documented
 * constant. Never an RCS class band: measured against the real values, a band
 * estimate is 4.4× too large for a Starlink and 14.6× too small for the ISS.
 */
export function hardBodyRadiusFor(noradId: number | null, fallbackM = STARLINK_FALLBACK_HBR_M): number {
  if (noradId === null) return fallbackM;
  const { db } = getDb();
  const row = db
    .select({ hbr: objectPhysics.hbrMeanM })
    .from(objectPhysics)
    .where(eq(objectPhysics.noradId, noradId))
    .get();
  return row?.hbr ?? fallbackM;
}

/** Ensure an object row exists, returning its id. */
function ensureObject(opts: {
  objectName: string;
  operatorId: string;
  noradId: number | null;
  hardBodyRadiusM: number;
}): string {
  const { db } = getDb();
  const existing = db
    .select()
    .from(objects)
    .where(eq(objects.objectName, opts.objectName))
    .all()
    .find((o) => o.operatorId === opts.operatorId);

  const now = new Date().toISOString();
  if (existing) {
    if (existing.noradId !== null && existing.noradId !== opts.noradId) {
      throw new Error("Starlink identity conflicts with existing NORAD ID");
    }
    // Fill in the catalogue number if we learned it, but never overwrite one an
    // operator set by hand.
    if (existing.noradId === null && opts.noradId !== null) {
      db.update(objects)
        .set({ noradId: opts.noradId, updatedAt: now })
        .where(eq(objects.id, existing.id))
        .run();
    }
    return existing.id;
  }

  const id = crypto.randomUUID();
  db.insert(objects)
    .values({
      id,
      operatorId: opts.operatorId,
      objectName: opts.objectName,
      noradId: opts.noradId,
      hardBodyRadius: opts.hardBodyRadiusM,
      maneuverability: true,
      alive: true,
      createdAt: now,
      updatedAt: now,
    })
    .run();
  return id;
}

/** Ensure the Starlink operator row exists. */
function ensureOperator(opts: IngestOptions): string {
  if (opts.operatorId) return opts.operatorId;
  const { db } = getDb();
  const name = opts.operatorName ?? "Starlink";
  const existing = db.select().from(operators).where(eq(operators.name, name)).get();
  if (existing) return existing.id;

  const id = "22222222-2222-4222-8222-222222222222";
  const now = new Date().toISOString();
  db.insert(operators)
    .values({
      id,
      name,
      email: "satellite-operators@starlink.com",
      phone: "+1 310 363 6000",
      maxObjects: 20000,
      createdAt: now,
      updatedAt: now,
    })
    .onConflictDoNothing()
    .run();
  return id;
}

/** Insert one trajectory row, deduplicating on unchanged content. */
function storeTrajectory(args: {
  objectId: string;
  operatorId: string;
  raw: string;
  normalised: ReturnType<typeof normaliseTrajectory>;
  fileFormat: FeedKind;
  stateSource: string;
}): {
  trajectoryId: string;
  pointCount: number;
  startAt: string;
  endAt: string;
  hasCovariance: boolean;
  /** States without a usable matrix; the caller turns this into a warning. */
  missingCovariance: number;
  reused: boolean;
} {
  const { db, sqlite } = getDb();

  const { normalised } = args;
  if (normalised.format !== "itc" || args.raw.includes("CCSDS_OCM_VERS")) throw new Error("Expected Modified ITC");
  const withCovariance = normalised.states.filter((s) => s.covariance !== null).length;
  const hasCovariance = withCovariance > 0;
  const missingCovariance = normalised.states.length - withCovariance;
  const pointCount = normalised.states.length;
  const startAt = normalised.startAt;
  const endAt = normalised.endAt;

  // Compare in SQLite. Never materialise historical multi-MB files in JS.
  const same = db
    .select({
      id: trajectories.id, pointCount: trajectories.pointCount,
      startAt: trajectories.startAt, endAt: trajectories.endAt,
      hasCovariance: trajectories.hasCovariance,
    })
    .from(trajectories)
    .innerJoin(trajectoryFiles, eq(trajectoryFiles.trajectoryId, trajectories.id))
    .where(and(
      eq(trajectories.objectId, args.objectId),
      eq(trajectories.fileFormat, args.fileFormat),
      eq(trajectoryFiles.fileText, args.raw),
    )).limit(1).get();
  if (same) {
    if (same.hasCovariance !== hasCovariance) {
      db.update(trajectories)
        .set({ hasCovariance })
        .where(eq(trajectories.id, same.id))
        .run();
    }
    return {
      trajectoryId: same.id,
      pointCount: same.pointCount,
      startAt: same.startAt ?? startAt,
      endAt: same.endAt ?? endAt,
      // Report the freshly computed value, not the stored flag: the flag's meaning
      // changed (from "every state has a matrix" to "some state does"), and a reused
      // row would otherwise keep reporting the old, stricter answer.
      hasCovariance,
      missingCovariance,
      reused: true,
    };
  }

  const id = crypto.randomUUID();
  const now = new Date().toISOString();
  db.insert(trajectories)
    .values({
      id,
      objectId: args.objectId,
      operatorId: args.operatorId,
      uploadType: "definitive",
      stateSource: args.stateSource,
      screenedStatus: "not_screened",
      fileFormat: args.fileFormat,
      startAt,
      endAt,
      pointCount,
      uploadedAt: now,
      createdAt: now,
      autoRelinquishPcThreshold: null,
      seq: nextSeq(sqlite, "trajectories"),
      hasCovariance,
      companionId: null,
    })
    .run();

  // The file goes in its own table; see `trajectoryFiles` for why.
  db.insert(trajectoryFiles).values({ trajectoryId: id, fileText: args.raw }).run();

  return {
    trajectoryId: id,
    pointCount,
    startAt,
    endAt,
    hasCovariance,
    missingCovariance,
    reused: false,
  };
}

/**
 * Recompute one object's `catalog` entry from what is stored for it.
 *
 * `catalog` is keyed `(object_id, state_source)`, so an object can hold several
 * rows; screening reads *all* of them when choosing partners, which would screen
 * the same pair once per source. So exactly one row per object is kept — the
 * reference returned by `selectReference` — and the rest remain in `trajectories`
 * for the accuracy report and for cross-checks.
 */
export function refreshCatalogEntry(objectId: string): void {
  const { db } = getDb();
  const rows = db
    .select({
      id: trajectories.id,
      stateSource: trajectories.stateSource,
      uploadedAt: trajectories.uploadedAt,
      startAt: trajectories.startAt,
      endAt: trajectories.endAt,
      pointCount: trajectories.pointCount,
    })
    .from(trajectories)
    .where(and(eq(trajectories.objectId, objectId), ne(trajectories.uploadType, "hypothetical")))
    .all();

  // Keep archived-only catalogues usable, but never displace a usable
  // prediction with an expired long arc or a private hypothetical upload.
  const now = Date.now();
  const usable = rows.filter(r => r.endAt && Date.parse(r.endAt) >= now);
  const pick = selectReference(
    (usable.length ? usable : rows).map((r) => ({
      trajectoryId: r.id,
      stateSource: r.stateSource,
      uploadedAt: r.uploadedAt,
      pointCount: r.pointCount,
      endMs: r.endAt ? Date.parse(r.endAt) : undefined,
      spanMs:
        r.startAt && r.endAt
          ? new Date(r.endAt).getTime() - new Date(r.startAt).getTime()
          : undefined,
    })),
  );

  const current = db.select().from(catalog).where(eq(catalog.objectId, objectId)).all();
  if (pick && current.length === 1 && current[0].trajectoryId === pick.trajectoryId &&
      current[0].stateSource === pick.stateSource) return;

  db.delete(catalog).where(eq(catalog.objectId, objectId)).run();
  if (!pick) return;

  db.insert(catalog)
    .values({
      objectId,
      stateSource: pick.stateSource,
      trajectoryId: pick.trajectoryId,
      updatedAt: new Date().toISOString(),
    })
    .run();
}

export async function ingestStarlinkObject(
  objectName: string,
  manifestEntry: ManifestEntry | null,
  opts: IngestOptions = {},
): Promise<IngestResult> {
  const log = opts.onLog ?? (() => {});
  if (!manifestEntry || manifestEntry.objectName !== objectName || !/^STARLINK-\d+$/.test(objectName)) {
    throw new Error("Missing or mismatched Starlink manifest entry");
  }
  const noradId = manifestEntry.noradId;
  const [declared] = parseManifest(manifestEntry.fileName);
  if (!declared || declared.objectName !== objectName || declared.noradId !== noradId ||
      noradId < 1 || noradId > MAX_PLAUSIBLE_NORAD || declared.url !== manifestEntry.url) {
    throw new Error("Invalid Starlink manifest identity");
  }
  const warnings: string[] = [];
  /** Read a pre-downloaded Modified ITC (`<name>.itc`), if complete. */
  const readCachedItc = (name: string): string | null => {
    if (!opts.cacheDir) return null;
    const file = join(opts.cacheDir, `${name}.itc`);
    if (!existsSync(file)) return null;
    try {
      const text = readFileSync(file, "utf8");
      if (!/^ephemeris_start:/m.test(text)) {
        log(`  ${name}: cached ITC is truncated, will re-download`);
        return null;
      }
      log(`  ${name}: using cached ITC (${(text.length / 1e6).toFixed(1)} MB)`);
      return text;
    } catch {
      return null;
    }
  };

  // An unversioned local file cannot override a fresh online manifest.
  const cached = opts.localOnly ? readCachedItc(objectName) : null;
  if (!cached && opts.localOnly) throw new Error("No complete cached ITC");
  const raw = cached ?? await fetchItcText(manifestEntry, {
    timeoutMs: opts.timeoutMs ?? 180_000, retries: 1,
  });
  if (/CCSDS_OCM_VERS/i.test(raw)) throw new Error("OCM storage disabled");
  const normalised = normaliseTrajectory(raw);
  const span = /^ephemeris_start:\s*(.+?)\s+ephemeris_stop:\s*(.+?)\s+step_size:\s*([\d.]+)/m.exec(raw);
  const utc = (s: string) => Date.parse(s.replace(/\s*UTC$/, "Z").replace(" ", "T").replace(/([^Z])$/, "$1Z"));
  const step = Number(span?.[3]) * 1000;
  if (!span || !Number.isFinite(step) || step <= 0 ||
      utc(span[1]) !== Date.parse(normalised.startAt) || utc(span[2]) !== Date.parse(normalised.endAt) ||
      normalised.states.some((s, i, all) => i > 0 && s.ms - all[i - 1].ms !== step)) {
    throw new Error("Incomplete ITC arc or mismatched sample interval");
  }
  const { objectId, stored } = getDb().sqlite.transaction(() => {
    const operatorId = ensureOperator(opts);
    const objectId = ensureObject({
      objectName, operatorId, noradId, hardBodyRadiusM: hardBodyRadiusFor(noradId),
    });
    const stored = storeTrajectory({
      objectId, operatorId, raw, normalised, fileFormat: "itc", stateSource: "operator_ephemeris",
    });
    getDb().db.insert(itcOrigins).values({
      trajectoryId: stored.trajectoryId, noradId, manifestFile: manifestEntry.fileName,
      epoch: stored.startAt, receivedAt: new Date().toISOString(),
    }).onConflictDoNothing().run();
    refreshCatalogEntry(objectId);
    return { objectId, stored };
  }).immediate();
  const feeds: IngestedFeed[] = [{ feed: "itc", ...stored }];
  log(`  ${objectName} ITC: ${stored.pointCount} states`);
  if (!stored.hasCovariance) warnings.push("ITC carried no covariance; Pc will be NULL.");

  return { objectId, objectName, noradId, feeds, warnings };
}

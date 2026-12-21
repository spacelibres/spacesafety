/**
 * A hard local budget on Space-Track queries.
 *
 * ## Why this exists
 *
 * On 2026-11-05 Space-Track emailed a warning: 667 queries between 01:00 and 02:00
 * UTC from our account, against a documented limit, with the explicit threat of
 * blocking the account. That volume did not come from the scheduler — it came from
 * `scripts/ingest-tle.ts`, which paged the API in batches of 20 objects, two requests
 * per batch (GP + OMM), for 42 000 objects: roughly 4 200 calls. It was rate-limited
 * somewhere in the first few hundred and kept going anyway.
 *
 * A "please be gentler" comment would not have prevented that. What prevents it is
 * refusing to send the request at all once the budget is spent, at the one place every
 * Space-Track call passes through.
 *
 * ## Why the count is on disk
 *
 * In-memory state is per process. The scheduler, a one-off script and a manual `npm
 * run` are three processes, each with its own memory, and the account is shared. The
 * counter therefore lives next to the database and is keyed by wall-clock hour, so
 * separate processes on the same machine see the same budget.
 *
 * ## Why the limits are what they are
 *
 * Space-Track documents a limit on queries per hour without stating a number we could
 * rely on; their message to us cited 667/hour as a violation. The scheduler's own
 * cadence is three requests per two hours (GP, CDM, TIP), so the legitimate steady
 * state is a handful per hour.
 *
 *   hourly    60   ten times the steady state, still well under the figure we were
 *                  warned about, and enough for a full manual refresh
 *   daily   1500   the space-track sources are pulled ≤ 15×/day; this leaves room for
 *                  a day of manual debugging
 *
 * Both are overridable for a deliberate bulk run via `SPACE_SAFETY_ST_HOURLY_LIMIT`.
 * Raising them for a one-off is a conscious act, which is the point.
 */

import Database from "better-sqlite3";
import { mkdirSync, readFileSync } from "node:fs";
import { join } from "node:path";

interface Budget {
  /** `YYYY-MM-DDTHH` in UTC. */
  hour: string;
  hourCount: number;
  /** `YYYY-MM-DD` in UTC. */
  day: string;
  dayCount: number;
}

function limits(): { hourly: number; daily: number } {
  const env = (name: string, fallback: number): number => {
    const v = Number(process.env[name]);
    // A positive integer or fall back. A fractional limit is meaningless — you cannot
    // spend half a query — and casting it would silently floor to 0, which reads as
    // "turned off" when it means "misconfigured".
    return Number.isInteger(v) && v > 0 ? v : fallback;
  };
  return {
    hourly: env("SPACE_SAFETY_ST_HOURLY_LIMIT", 60),
    daily: env("SPACE_SAFETY_ST_DAILY_LIMIT", 1500),
  };
}

function hourKey(now: Date): string {
  return now.toISOString().slice(0, 13);
}

function dayKey(now: Date): string {
  return now.toISOString().slice(0, 10);
}

/** One small, shared row. BEGIN IMMEDIATE serializes claims across processes. */
class QueryBudget {
  private readonly dir = process.env.SPACE_SAFETY_ST_BUDGET_DIR || "data";

  private legacy(): Budget | undefined {
    try {
      return JSON.parse(readFileSync(join(this.dir, "space-track-budget.json"), "utf8"));
    } catch (err) {
      if ((err as NodeJS.ErrnoException).code === "ENOENT") return undefined;
      throw err;
    }
  }

  run<T>(now: Date, action: (b: Budget) => T): T {
    mkdirSync(this.dir, { recursive: true });
    const db = new Database(join(this.dir, "space-track-budget.sqlite"), { timeout: 5000 });
    try {
      return db.transaction(() => {
        db.exec("CREATE TABLE IF NOT EXISTS budget (id INTEGER PRIMARY KEY CHECK(id=1), hour TEXT, day TEXT, hourCount INTEGER, dayCount INTEGER)");
        const old = (db.prepare("SELECT * FROM budget WHERE id=1").get() as Budget | undefined) ?? this.legacy();
        if (old !== undefined && (!old || typeof old.hour !== "string" || typeof old.day !== "string" ||
            ![old.hourCount, old.dayCount].every(v => Number.isSafeInteger(v) && v >= 0))) {
          throw new Error("Invalid Space-Track budget");
        }
        const hour = hourKey(now), day = dayKey(now);
        const b = { hour, day, hourCount: old?.hour === hour ? old.hourCount : 0,
          dayCount: old?.day === day ? old.dayCount : 0 };
        const result = action(b);
        if (!old || old.hour !== hour || old.day !== day || old.hourCount !== b.hourCount || old.dayCount !== b.dayCount) {
          db.prepare("INSERT OR REPLACE INTO budget VALUES(1, @hour, @day, @hourCount, @dayCount)").run(b);
        }
        return result;
      }).immediate();
    } finally {
      db.close();
    }
  }
}

export interface BudgetRefusal {
  refused: true;
  reason: string;
  hourCount: number;
  dayCount: number;
  hourly: number;
  daily: number;
}

/**
 * Claim one query against the budget.
 *
 * Returns `null` when the request may proceed. Refusing is a normal outcome, not an
 * exception: callers surface it as an error string so the run reports "budget
 * exhausted" instead of a network failure.
 */
export function claimQuery(now = new Date()): BudgetRefusal | null {
  const { hourly, daily } = limits();
  try {
    return new QueryBudget().run(now, b => spend(b, hourly, daily));
  } catch {
    return { refused: true, reason: "Space-Track budget unavailable. Refusing to send.",
      hourly, daily, hourCount: -1, dayCount: -1 };
  }
}

function spend(b: Budget, hourly: number, daily: number): BudgetRefusal | null {

  if (b.hourCount >= hourly) {
    return {
      refused: true,
      reason:
        `Space-Track query budget exhausted for ${b.hour} UTC ` +
        `(${b.hourCount}/${hourly} this hour). Refusing to send. ` +
        `Raise SPACE_SAFETY_ST_HOURLY_LIMIT deliberately if this is intended.`,
      hourCount: b.hourCount,
      dayCount: b.dayCount,
      hourly,
      daily,
    };
  }
  if (b.dayCount >= daily) {
    return {
      refused: true,
      reason:
        `Space-Track query budget exhausted for ${b.day} UTC ` +
        `(${b.dayCount}/${daily} today). Refusing to send.`,
      hourCount: b.hourCount,
      dayCount: b.dayCount,
      hourly,
      daily,
    };
  }

  b.hourCount++;
  b.dayCount++;
  return null;
}

/** Current usage, for `npm run data:health` and for explaining a refusal. */
export function budgetStatus(now = new Date()): {
  hourCount: number;
  dayCount: number;
  hourly: number;
  daily: number;
} {
  const b = new QueryBudget().run(now, state => state);
  const { hourly, daily } = limits();
  return { hourCount: b.hourCount, dayCount: b.dayCount, hourly, daily };
}

// An upstream refusal also stops other local clients until the next UTC hour.
export function blockCurrentHour(now = new Date()): void {
  new QueryBudget().run(now, b => { b.hourCount = Math.max(b.hourCount, limits().hourly); });
}

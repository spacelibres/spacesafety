import assert from "node:assert/strict";
import { fork, type ChildProcess } from "node:child_process";
import { randomUUID } from "node:crypto";
import { once } from "node:events";
import { readFileSync, readdirSync } from "node:fs";
import { join } from "node:path";
import { setTimeout as delay } from "node:timers/promises";
import Database from "better-sqlite3";
import { getDb } from "../src/db";
import { operators } from "../src/db/schema";
import { ComputeChannel } from "../src/lib/grpc/server";
import { grpc, loadProto, type ServerMessageMsg } from "../src/lib/grpc/proto";
import { AcceptanceSpace, EPOCH } from "./lib/acceptance";
import { acceptUpstream } from "./lib/accept-upstream";

const owner = randomUUID(), token = randomUUID();
const host = "127.0.0.1";
const deadline = 30000;

function oem(peer: boolean) {
  const rows = ["CCSDS_OEM_VERS = 2.0", "CREATION_DATE = 2031-12-31T00:00:00Z", "ORIGINATOR = FIXTURE",
    "META_START", "OBJECT_NAME = " + (peer ? "PEER" : "PRIMARY"), "OBJECT_ID = 2031-001A",
    "CENTER_NAME = EARTH", "REF_FRAME = EME2000", "TIME_SYSTEM = UTC",
    "START_TIME = 2032-01-01T00:00:00Z", "STOP_TIME = 2032-01-01T00:10:00Z", "META_STOP"];
  for (let i = 0; i <= 10; i++) {
    const t = i * 60 - 300;
    rows.push([new Date(EPOCH + i * 60000).toISOString(), peer ? 6900.25 : 6900, 7.6*t,
      peer ? 0.1*t : 0, 0, 7.6, peer ? 0.1 : 0].join(" "));
  }
  return rows.join("\n");
}

function methods() {
  const keys = new Set<string>();
  for (const version of ["v1", "v2"]) {
    const dir = join("src/app/api", version);
    for (const path of readdirSync(dir, { recursive: true, encoding: "utf8" })) {
      if (!path.endsWith("route.ts")) continue;
      const uri = "/" + version + "/" + path.replaceAll("\\", "/").replace(/\/route\.ts$/, "").replaceAll("[id]", ":id");
      for (const m of readFileSync(join(dir, path), "utf8").matchAll(/export (?:const|async function) (GET|POST|PATCH|PUT|DELETE)\b/g)) {
        keys.add(m[1] + " " + uri);
      }
    }
  }
  return keys;
}

class ContractReplay {
  private readonly space = new AcceptanceSpace();
  private readonly channel = new ComputeChannel();
  private readonly children: ChildProcess[] = [];
  private readonly successes = new Set<string>();
  private readonly rejections = new Set<string>();
  private origin = "";
  private readonly expected = methods();

  private child(path: string, worker = false) {
    const proc = fork(path, [], {
      execArgv: worker ? ["--conditions=react-server", "--import", "tsx"] : ["--import", "tsx"],
      env: { ...process.env, NODE_ENV: worker ? "test" : "production" },
      windowsHide: true,
    });
    this.children.push(proc);
    return proc;
  }

  private async request(path: string, method = "GET", body?: unknown, status = 200, actor: string = owner) {
    const internal = path.startsWith("/internal/");
    const response = await fetch(this.origin + "/api" + path, {
      method, signal: AbortSignal.timeout(deadline), redirect: "manual",
      headers: { "content-type": "application/json", ...(actor ? {
        [internal ? "x-worker-token" : "x-space-safety-operator"]: actor,
      } : {}) },
      body: body === undefined ? undefined : JSON.stringify(body),
    });
    const key = method + " " + path.split("?")[0].replace(/\/[a-f\d-]{36}(?=\/|$)/gi, "/:id");
    const raw = await response.text();
    console.log(key, response.status);
    assert.equal(response.status, status, key + " returned " + response.status);
    assert.ok(response.headers.get("x-correlation-id"), key);
    const json = response.headers.get("content-type")?.includes("application/json");
    const data = json ? JSON.parse(raw) : raw;
    if (status >= 400) {
      assert.equal(typeof data.error, "string");
      if (data.correlation_id) assert.equal(data.correlation_id, response.headers.get("x-correlation-id"));
      this.rejections.add(key);
    } else {
      if (status === 201) assert.equal(response.headers.get("location"),
        "/api" + path + "/" + (typeof data === "string" ? data : data.id));
      this.successes.add(key);
    }
    return data;
  }

  private async replayLeases(port: number) {
    const client = new (loadProto().WorkerControlClient)(host + ":" + port, grpc.credentials.createInsecure());
    const hello = { workerId: "replay", hostLabel: "fixture", concurrency: 1, version: "1" };
    const connect = async () => {
      const stream = client.connect();
      stream.on("error", () => {});
      const dispatch = once(stream, "data", { signal: AbortSignal.timeout(deadline) });
      stream.write({ hello });
      const [msg] = await dispatch as [ServerMessageMsg];
      const job = msg.dispatch!.job;
      assert.equal(job.primary.hardBodyRadiusKm, 0.002);
      assert.equal(job.secondary.hardBodyRadiusKm, 0.001);
      return { stream, job };
    };
    try {
      const old = await connect();
      old.stream.cancel();
      const next = await connect();
      assert.notEqual(old.job.jobId, next.job.jobId);
      // Ordered writes on one stream: a stale completion must not suppress the
      // valid timeout. The third dispatch is then handled by a real worker.
      next.stream.write({ draining: true });
      for (const [jobId, status] of [[old.job.jobId, "JOB_STATUS_COMPLETED"],
        [next.job.jobId, "JOB_STATUS_TIMEOUT"]] as const) {
        next.stream.write({ result: { jobId, status, approaches: [], error: "", computeMs: 1 } });
      }
      await this.waitFor("pending", 2);
      next.stream.cancel();
    } finally { client.close(); }
  }

  private async waitFor(status: string, attempts: number) {
    const started = Date.now();
    const stmt = getDb().sqlite.prepare("SELECT status, attempts, last_error FROM screening_jobs ORDER BY seq LIMIT 1");
    while (true) {
      const job = stmt.get() as { status: string; attempts: number; last_error: string };
      if (job.status === status && job.attempts === attempts) return;
      if (job.status === "failed" || Date.now() - started > deadline) throw new Error(JSON.stringify(job));
      await delay(50);
    }
  }

  private async exercise(port: number) {
    const call = this.request.bind(this);
    const { sqlite } = getDb();
    assert.ok(Array.isArray(await call("/v1/operator")));
    const other = await call("/v1/operator", "POST", { name: "Peer", max_objects: 8 }, 201);
    await call("/v1/operator", "POST", {}, 400);
    const self = "/v1/operator/" + owner;
    assert.equal((await call(self)).id, owner);
    assert.equal((await call(self, "PATCH", { name: "Updated" })).name, "Updated");
    await call(self, "PATCH", {}, 400);
    const make = (name: string, radius: number) => ({ object_name: name, hard_body_radius: radius, maneuverability: true });
    const peer = await call("/v1/object", "POST", make("PEER", 1), 201, other);
    const id = await call("/v1/object", "POST", make("PRIMARY", 2), 201);
    await call("/v1/object", "POST", make("PRIMARY", 2), 400);
    const obj = "/v1/object/" + id;
    assert.equal((await call(obj)).hard_body_radius, 2);
    assert.ok(Array.isArray(await call("/v1/object")));
    for (const verb of ["PATCH", "PUT"]) {
      await call(obj, verb, { maneuverability: true }, 403, other);
      assert.equal((await call(obj, verb, { maneuverability: true })).maneuverability, true);
    }
    const choice = "/v1/catalogue/choice";
    for (const source of ["spacetrack", null]) {
      const value = await call(choice, "PATCH", { norad_id: 25544, field: "name", source });
      assert.equal(value.source, source);
      assert.deepEqual(sqlite.prepare("SELECT name__chosen FROM wide.catalogue_wide").get(), { name__chosen: source });
    }
    await call(choice, "PATCH", {}, 400);
    await call(choice, "PATCH", {}, 401, "");
    await call("/v1/tle", "GET", undefined, 400);
    const tle = await call("/v1/tle?norad_id=25544");
    assert.equal(tle.norad_id, 25544);
    assert.match(tle.epoch, /^2026-10-26T/);
    assert.equal(await call("/v1/tle?norad_id=25544&format=3le"),
      ["0 ISS (ZARYA)", tle.tle.line1, tle.tle.line2, ""].join("\n"));
    await call("/v1/tle?norad_id=25545", "GET", undefined, 404);
    await call(choice, "PATCH", { norad_id: 25545, field: "name", source: null }, 404);
    const upload = (object_id: string, file: string) => ({ object_id, file, upload_type: "definitive" });
    const tr = "/v1/trajectory";
    await call(tr, "POST", upload(id, "CCSDS_OCM_VERS = 3.0"), 400);
    await call(tr, "POST", upload(peer, oem(true)), 201, other);
    const primary = await call(tr, "POST", upload(id, oem(false)), 201);
    const path = tr + "/" + primary.id;
    assert.equal(await call(path), oem(false));
    assert.match(await call(path + "?reference_frame=itrf"), /REF_FRAME\s*=\s*ITRF/);
    await call(path + "?reference_frame=bad", "GET", undefined, 400);
    const internal = "/internal/trajectory/batch";
    await call(internal, "POST", { ids: [primary.id] }, 403, "");
    const batch = await call(internal, "POST", { ids: [primary.id] }, 200, token);
    assert.equal(batch.trajectories[0].file, oem(false));
    await this.replayLeases(port);
    this.child("src/worker/index.ts", true);
    await this.waitFor("completed", 3);
    assert.equal((await call(path + "/metadata")).screened_status, "screened");
    const rows = sqlite.prepare("SELECT id, event_id, probability_of_collision FROM cdms").all() as
      { id: string; event_id: string; probability_of_collision: number | null }[];
    assert.equal(rows.length, 1);
    const cdm = rows[0];
    assert.equal(cdm.probability_of_collision, null);
    const event = cdm.event_id;
    assert.ok(event);
    const detail = await fetch(this.origin + "/conjunctions/" + event, { signal: AbortSignal.timeout(deadline) });
    assert.equal(detail.status, 200);
    assert.match(await detail.text(), /class="meta-value pc unknown">(?:NULL|空值|NULO|NUL|ヌル|空)<\/div>/i);
    for (const uri of ["/v1/cdm", "/v2/cdm?trajectory_id=" + primary.id, "/v2/trajectory/" + primary.id + "/cdms"]) {
      const page = await call(uri);
      assert.equal(page.result.length, 1);
      assert.equal(page.result[0].probability_of_collision, null);
      assert.equal((await call(uri + (uri.includes("?") ? "&" : "?") + "token=" + encodeURIComponent(page.token))).result.length, 0);
    }
    assert.equal((await call("/v1/cdm/" + cdm.id)).CCSDS_CDM_VERS, "1.0");
    assert.match(await call("/v1/cdm/" + cdm.id + "?format=kvn"), /CCSDS_CDM_VERS/);
    assert.equal((await call("/v1/cdm/" + cdm.id + "/metadata")).probability_of_collision, null);
    assert.equal((await call("/v1/event")).result.length, 1);
    assert.ok(Array.isArray(await call("/v1/event/" + event + "/cdms")));
    assert.equal((await call("/v2/event/" + event)).id, event);
    await call("/v2/cdm", "GET", undefined, 400);
    // Force a page boundary at an identical timestamp, independent of clock speed.
    sqlite.exec(`UPDATE trajectories SET uploaded_at='2032-01-01T00:00:00.000Z';
      WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<1000)
      INSERT INTO trajectories(id, object_id, operator_id, upload_type, state_source, file_format, uploaded_at, created_at, seq)
      SELECT printf('sample-%04d',i),object_id,operator_id,'definitive','operator_ephemeris','oem',uploaded_at,created_at,100+i
      FROM n JOIN trajectories t ON t.seq=(SELECT MIN(seq) FROM trajectories)`);
    const first = await call(tr);
    sqlite.exec(`INSERT INTO trajectories(id, object_id, operator_id, upload_type, state_source, file_format, uploaded_at, created_at, seq)
      SELECT 'late-arrival', object_id, operator_id, 'definitive', 'operator_ephemeris','oem','2031-12-01T00:00:00.000Z',created_at,1101
      FROM trajectories ORDER BY seq LIMIT 1`);
    const second = await call(tr + "?token=" + encodeURIComponent(first.token));
    const ids = [...first.result, ...second.result].map(t => t.id);
    assert.equal(ids.length, 1002);
    assert.equal(new Set(ids).size, ids.length);
    assert.deepEqual(ids, [...ids].sort());
    const incremental = await call(tr + "?token=" + encodeURIComponent(second.token));
    assert.deepEqual(incremental.result.map((t: { id: string }) => t.id), ["late-arrival"]);
    const empty = await call(tr + "?token=" + encodeURIComponent(incremental.token));
    assert.deepEqual(empty.result, []);
    sqlite.prepare("UPDATE pagination_tokens SET last_used_at='2000-01-01' WHERE token=?").run(empty.token);
    const expired = await call(tr + "?token=" + encodeURIComponent(empty.token), "GET", undefined, 400);
    assert.equal(expired.error_type, "pagination_too_old");
    // Reuse the completed fixture to check read isolation without adding a second job.
    sqlite.prepare("UPDATE trajectories SET upload_type='hypothetical' WHERE id=?").run(primary.id);
    sqlite.prepare("UPDATE cdms SET is_hypothetical=1, event_id=NULL WHERE id=?").run(cdm.id);
    assert.equal(await call(path), oem(false));
    await call(path, "GET", undefined, 403, other);
    await call(path + "/metadata", "GET", undefined, 404, other);
    const privateStream = "/v2/trajectory/" + primary.id + "/cdms";
    await call(privateStream, "GET", undefined, 404, other);
    assert.equal((await call(privateStream)).result.length, 1);
    assert.deepEqual((await call("/v2/cdm?trajectory_id=" + primary.id)).result, []);
    assert.deepEqual((await call(tr + "?upload_type=hypothetical", "GET", undefined, 200, other)).result, []);
    for (const key of this.expected) {
      assert.ok(this.successes.has(key), "missing success " + key);
      if (!this.rejections.has(key)) {
        const [method, uri] = key.split(" ");
        await call(uri.replace(":id", randomUUID()), method, undefined, 401, "");
      }
      assert.ok(this.rejections.has(key), "missing rejection " + key);
    }
    console.log("Contracts exercised:", this.expected.size);
  }

  async run() {
    try {
      await acceptUpstream(this.space.root);
      const wide = new Database(process.env.SPACE_SAFETY_WIDE_DB!);
      wide.exec("CREATE TABLE catalogue_wide(norad_id INTEGER PRIMARY KEY,name__chosen TEXT); INSERT INTO catalogue_wide VALUES(25544,NULL)");
      wide.close();
      const now = new Date().toISOString();
      getDb().db.insert(operators).values({ id: owner, name: "Fixture", maxObjects: 8, createdAt: now, updatedAt: now }).run();
      const port = await this.channel.start(0, host);
      Object.assign(process.env, {
        SPACE_SAFETY_ALLOW_X_OPERATOR: "1", SPACE_SAFETY_DEMO: "1", SPACE_SAFETY_ADMIN: "1",
        SPACE_SAFETY_SPACETRACK_USER: "fixture", SPACE_SAFETY_SPACETRACK_PASS: "fixture",
        SPACE_SAFETY_WORKER_TOKEN: token, SPACE_SAFETY_RATE_LIMIT_PER_MINUTE: "10000",
        SPACE_SAFETY_GRPC_INSECURE: "1", SPACE_SAFETY_GRPC_HOST: host + ":" + port,
        SPACE_SAFETY_WORKER_THREADS: "1", SPACE_SAFETY_WORKER_CONCURRENCY: "1",
        SPACE_SAFETY_BASE_DB: "", SPACE_SAFETY_DATA_DIR: "", NEXT_TELEMETRY_DISABLED: "1",
      });
      const web = this.child("tools/lib/accept-web.ts");
      const [httpPort] = await once(web, "message", { signal: AbortSignal.timeout(deadline) });
      this.origin = "http://" + host + ":" + httpPort;
      process.env.SPACE_SAFETY_API_ORIGIN = this.origin;
      await this.exercise(port);
    } finally {
      for (const proc of this.children.reverse()) {
        if (proc.exitCode !== null || proc.signalCode) continue;
        const stopped = once(proc, "exit", { signal: AbortSignal.timeout(5000) });
        proc.kill();
        await stopped;
      }
      await this.channel.stop();
      this.space.close();
    }
  }
}

void new ContractReplay().run();

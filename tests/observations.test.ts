import assert from "node:assert/strict";
import { closeDb, getDb } from "../src/db";
import { feeds, observations, radioRecords, solarRecords, syncObservations } from "../src/lib/sources/observations";

async function run() {
  delete process.env.SPACE_SAFETY_BASE_DB;
  delete process.env.SPACE_SAFETY_DATA_DIR;
  process.env.SPACE_SAFETY_DB = ":memory:";
  const now = Date.now();
  const time = (ago: number) => new Date(now - ago).toISOString();
  const radio = { id:1, status:"good", ground_station:12, norad_cat_id:12345, tle0:"0 SAT",
    start:time(60000), end:time(2000), demoddata:[{payload_demod:"private-url"}] };
  const solar = { time_tag:time(3000), satellite:18, energy:"0.1-0.8nm", flux:1.234e-7 };
  assert.deepEqual(radioRecords([{...radio,status:"future"},{...radio,end:time(-5000)},
    {...radio,demoddata:[]},{...radio,start:time(1000)}],now),[]);
  assert.deepEqual(solarRecords([{...solar,flux:null},{...solar,time_tag:time(-60000)},
    {...solar,energy:"0.05-0.4nm"},{...solar,electron_contaminaton:true}],now),[]);
  const saved = globalThis.fetch;
  let calls = 0;
  try {
    globalThis.fetch = async url => {
      calls++;
      return Response.json(String(url) === feeds.radio ? [radio,radio] : [solar]);
    };
    await Promise.all([syncObservations(),syncObservations()]);
    assert.equal(calls,2);
    const original = observations();
    assert.equal(original.radio.rows.length,1);
    assert.equal(original.solar.rows.length,1);
    assert.ok(!JSON.stringify(original).includes("private-url"));
    getDb().sqlite.exec("UPDATE observation_feed SET checked_at=0");
    globalThis.fetch = async url => String(url) === feeds.radio ?
      Response.json([{...radio,end:time(5000)}]) : new Response("",{status:503});
    const failed = await syncObservations();
    assert.ok(failed.every(r => r.status === "unavailable"));
    assert.deepEqual(observations().radio.rows,original.radio.rows);
    assert.equal(observations().solar.received,original.solar.received);
    console.log("Observation filtering, concurrency, data minimisation and snapshot recovery passed.");
  } finally {
    globalThis.fetch = saved;
    closeDb();
  }
}
void run();

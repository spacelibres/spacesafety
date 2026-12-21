import { loadEnvLocal } from "../scripts/env";
import { getDb } from "../src/db";
import { claim, endpoints, hours, initPublic, replaceCatalogue, type PublicFeed } from "../src/lib/sources/public-catalogue";
import { syncObservations } from "../src/lib/sources/observations";
import { parseSocratesCsv } from "../src/lib/sources/celestrak-socrates";
import { SocratesStore } from "../src/lib/sources/socrates-store";
import { download } from "../src/lib/net/download";
import { setTimeout as sleep } from "node:timers/promises";

loadEnvLocal();
const { sqlite } = getDb();
initPublic(sqlite);

async function sync(feed: PublicFeed) {
  const now = Date.now();
  if (!claim(sqlite,feed,now)) {
    const state = sqlite.prepare("SELECT rows,error FROM public_sync WHERE feed=?").get(feed);
    console.log(feed, "within refresh interval", state);
    return;
  }
  try {
    const response = await download(endpoints[feed], body => body.length > 1000, {timeoutMs:360000,retries:0});
    if (!response.complete || response.status !== 200) throw Error("HTTP " + response.status);
    const text = response.body.toString("utf8");
    const modified = response.lastModified || response.headers.get("last-modified");
    const previous = sqlite.prepare("SELECT modified FROM public_sync WHERE feed=?").pluck().get(feed) as string;
    if (previous && modified && Date.parse(previous)>Date.parse(modified)) throw Error("older snapshot");
    const events = feed === "socrates" ? parseSocratesCsv(text) : undefined;
    if (events && (events.skipped || events.rows.length < 50000 || !text.endsWith("\n") ||
        events.rows.some(row => !row.tca || !row.norad1 || !row.norad2))) throw Error("incomplete SOCRATES");
    sqlite.transaction(() => {
      let n: number;
      if (feed === "socrates" && events) {
        const store = new SocratesStore(sqlite);
        const meta = store.readMeta();
        if (meta.scope === "full" && events.rows.length < Number(meta.row_count)*0.75) throw Error("reduced SOCRATES");
        n = store.replaceAll(events.rows,{source:endpoints.socrates,source_last_modified:modified??"",row_count:String(events.rows.length)});
      } else if (feed !== "socrates") {
        n = replaceCatalogue(sqlite,feed,text);
        if (n < (feed==="satcat" ? 60000 : 8000)) throw Error("incomplete " + feed);
      } else throw Error("missing events");
      sqlite.prepare("UPDATE public_sync SET rows=?,received=?,modified=?,error=NULL WHERE feed=?").run(n,Date.now(),modified??null,feed);
      console.log(feed,n,modified);
    })();
  } catch (error) {
    const message = error instanceof Error ? error.message : "unavailable";
    sqlite.prepare("UPDATE public_sync SET error=? WHERE feed=?").run(message.slice(0,150),feed);
    console.error(feed,message);
    process.exitCode = 1;
  }
}

async function main() {
  const pos = process.argv.indexOf("--only");
  const only = pos < 0 ? undefined : process.argv[pos+1];
  if (pos>=0 && (!only || (only!=="observations" && !Object.hasOwn(endpoints,only)))) throw Error("unknown feed");
  if (!only || only==="observations") console.table(await syncObservations());
  if (only==="gp" && process.argv.includes("--wait-due")) {
    const last = Number(sqlite.prepare("SELECT checked FROM public_sync WHERE feed='gp'").pluck().get());
    const wait = last + hours.gp * 3600000 - Date.now();
    if (wait > 0) {
      console.log("GP retry at",new Date(last + hours.gp * 3600000).toISOString());
      await sleep(wait+1000);
    }
  }
  for (const feed of Object.keys(endpoints) as PublicFeed[]) if (!only || only===feed) await sync(feed);
}
void main();

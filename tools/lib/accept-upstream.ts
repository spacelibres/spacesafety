import assert from "node:assert/strict";
import { once } from "node:events";
import { createServer } from "node:http";
import { join } from "node:path";
import { spaceTrackGet } from "../../src/lib/sources/space-track";

/** Exercise the real login, downloader, decoder and counter against loopback. */
export async function acceptUpstream(root: string) {
  const original = process.env.SPACE_SAFETY_ST_BUDGET_DIR;
  for (const status of [429, 200]) {
    let logins = 0, queries = 0;
    const server = createServer((req, res) => {
      if (req.url === "/ajaxauth/login") {
        logins++;
        res.setHeader("set-cookie", "session=fixture");
        res.end();
      } else {
        queries++;
        res.writeHead(status);
        res.end('[{"error":"query rate limit exceeded"}]');
      }
    });
    try {
      server.listen(0, "127.0.0.1");
      await once(server, "listening");
      const addr = server.address();
      assert.ok(addr && typeof addr !== "string");
      process.env.SPACE_SAFETY_ST_BUDGET_DIR = join(root, "upstream-" + status);
      const cfg = { user: "fixture-" + status, pass: "fixture", base: "http://127.0.0.1:" + addr.port };
      const first = await spaceTrackGet("class/gp/format/tle", cfg);
      const next = await spaceTrackGet("class/gp/format/tle", cfg);
      assert.match(first.error ?? "", /rate limit/);
      assert.match(next.error ?? "", /budget exhausted/);
      assert.deepEqual({ logins, queries }, { logins: 1, queries: 1 });
      console.log({ status, logins, queries, blocked: true });
    } finally {
      server.close();
      server.closeAllConnections();
      process.env.SPACE_SAFETY_ST_BUDGET_DIR = original;
    }
  }
}

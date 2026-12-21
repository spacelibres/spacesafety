/** Child of accept-contracts only. Serve a built Next app on a private ephemeral port. */
import { createServer } from "node:http";
import next from "next";

async function main() {
  if (!process.send || !process.env.SPACE_SAFETY_DB) throw new Error("Run accept:contracts");
  const original = globalThis.fetch;
  const app = next({ dev: false, hostname: "127.0.0.1" });
  await app.prepare();
  // Synthetic credentials must never leave this process, even if .env.local is present.
  globalThis.fetch = async (request, init) => {
    const url = new URL(request instanceof Request ? request.url : request);
    if (url.hostname === "127.0.0.1" || url.hostname === "localhost") return original(request, init);
    if (url.hostname !== "www.space-track.org") throw new Error("External fetch disabled");
    if (url.pathname === "/ajaxauth/login") {
      return new Response("", { headers: { "set-cookie": "test_session=isolated; Path=/" } });
    }
    if (!url.pathname.includes("/basicspacedata/query/")) throw new Error("Unexpected upstream route");
    if (url.pathname.includes("25545")) return new Response("");
    return new Response([
      "0 ISS (ZARYA)",
      "1 25544U 98067A   26299.59614366  .00006146  00000-0  11933-3 0  9995",
      "2 25544  51.6336   9.8132 0006932 312.5452  47.4951 15.49065369592128",
      "",
    ].join("\n"));
  };
  const server = createServer(app.getRequestHandler());
  server.listen(0, "127.0.0.1", () => {
    const addr = server.address();
    if (addr && typeof addr !== "string") process.send?.(addr.port);
  });
  process.on("disconnect", () => process.exit());
}

void main();

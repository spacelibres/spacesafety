/** Only the public manifest is cached. */
import { readFile } from "node:fs/promises";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

import { parseManifest, STARLINK_EPHEMERIS_BASE } from "../src/lib/sources/starlink-public";
import { EphemerisDownloader } from "./lib/downloader";

const ROOT = dirname(dirname(fileURLToPath(import.meta.url)));
const BASE = STARLINK_EPHEMERIS_BASE;
const MANIFEST = `${BASE}/MANIFEST.txt`;

export class FetchCommand {
  private readonly outDir: string;

  constructor(outDir: string) {
    this.outDir = outDir;
  }

  private async manifest(concurrency: number, nodes: string[]): Promise<number> {
    const downloader = new EphemerisDownloader({ outDir: this.outDir, nodes, concurrency });
    const manifestPath = join(this.outDir, "MANIFEST.txt");
    const fetched = await downloader.download(MANIFEST, manifestPath, "text");
    if (!fetched.ok) {
      console.error(`manifest fetch failed: ${fetched.error}`);
      return 1;
    }
    const entries = parseManifest(await readFile(manifestPath, "utf8"));
    console.log(`${entries.length} object(s) in the manifest`);
    return entries.length ? 0 : 1;
  }

  async run(argv: string[]): Promise<number> {
    const flag = (name: string): string | undefined => {
      const i = argv.indexOf(name);
      return i === -1 ? undefined : argv[i + 1];
    };
    const nodes = (flag("--nodes") ?? "")
      .split(",")
      .map((s) => s.trim())
      .filter(Boolean);
    const concurrency = Number(flag("--concurrency") ?? 16);

    if (!argv.includes("--manifest") || flag("--objects") || flag("--count")) {
      console.error("OCM downloads disabled. Use --manifest or ingest:starlink -- --objects NAME for ITC.");
      return 2;
    }
    return this.manifest(concurrency, nodes);
  }
}

async function main(): Promise<void> {
  const code = await new FetchCommand(process.env.SPACE_SAFETY_CACHE_DIR ?? join(ROOT, "data", "ephemeris-cache")).run(
    process.argv.slice(2),
  );
  process.exit(code);
}

void main();

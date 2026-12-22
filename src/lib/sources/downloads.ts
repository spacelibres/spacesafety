// Compatibility adapter while the legacy online downloader is in service.
import catalogue from "../../../app/src/schedule/downloads.json";

export type Upstream = "space-track" | "spacebook" | "discos";

export type CatalogFormat =
  | "3le"
  | "json"
  | "csv"
  | "kvn"
  | "xml"
  | "text";

export interface DownloadSpec {
  /** Stable identifier, also the archive directory name. */
  id: string;
  upstream: Upstream;
  /** Path appended to the provider's base URL. */
  path: string;
  format: CatalogFormat;
  /** Minutes between refreshes. */
  refreshMinutes: number;
  /** Requires a login or token. */
  authenticated: boolean;
  /** Route through the SOCKS5 proxy. */
  viaProxy: boolean;
  /** One-line description of what this adds to the replica. */
  purpose: string;
  /**
   * How the body is stored.
   *
   * `raw` — archived as received, which is the only correct choice for any feed
   * we later want to diff. `parsed` — additionally loaded into the database by a
   * dedicated importer.
   */
  load: "raw" | "parsed";
  /**
   * Approximate body size, MB. Used only to estimate a schedule's cost, and to
   * catch a truncated download that still happened to end on a record boundary.
   */
  approxMB: number;
}

export const DOWNLOADS: readonly DownloadSpec[] = catalogue as DownloadSpec[];

export function downloadById(id: string): DownloadSpec | undefined {
  return DOWNLOADS.find((d) => d.id === id);
}

/** Total bytes one full refresh moves, MB. */
export function totalSizeMB(specs: readonly DownloadSpec[] = DOWNLOADS): number {
  return specs.reduce((sum, s) => sum + s.approxMB, 0);
}

/** Endpoints due at `now`, given the last successful fetch time per id. */
export function dueForRefresh(
  lastSuccess: Map<string, string | null>,
  now = Date.now(),
  specs: readonly DownloadSpec[] = DOWNLOADS,
): DownloadSpec[] {
  return specs.filter((spec) => {
    const last = lastSuccess.get(spec.id);
    if (!last) return true;
    const ms = Date.parse(last);
    if (!Number.isFinite(ms)) return true;
    return now - ms >= spec.refreshMinutes * 60_000;
  });
}

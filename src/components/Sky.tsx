import { distanceLabel } from "@/lib/space-safety/distance";
import { Observations } from "./Observations";
import Link from "next/link";
import { getDb } from "@/db";
import { getTranslator } from "@/lib/i18n/registry";
import { localCatalogue } from "@/lib/local-catalogue";

type Words = Awaited<ReturnType<typeof getTranslator>>;
type Catalogue = ReturnType<typeof localCatalogue>;
type Params = { q?: string; norad?: string; page?: string; tracked?: string; view?: string };

function SymbolIcon({ name }: { name: "search" | "arrow" | "grid" | "list" | "orbit" | "time" }) {
  const paths = {
    search: "M20 20l-5-5M17 10.5a6.5 6.5 0 1 1-13 0 6.5 6.5 0 1 1 13 0",
    arrow: "M4 12h15m-6-6 6 6-6 6",
    grid: "M4 4h6v6H4zM14 4h6v6h-6zM4 14h6v6H4zM14 14h6v6h-6z",
    list: "M4 6h1m4 0h11M4 12h1m4 0h11M4 18h1m4 0h11",
    orbit: "M16 12a4 4 0 1 1-8 0 4 4 0 1 1 8 0M4 14C-3 24 16 18 21 7S6 6 4 10",
    time: "M21 12a9 9 0 1 1-18 0 9 9 0 1 1 18 0M12 7v5l3 2"
  };
  return <svg width="20" height="20" viewBox="0 0 24 24" fill="none" stroke="currentColor"
    strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true"><path d={paths[name]} /></svg>;
}

// Continuous feathered orbits from the spacelibre VI website template.
// https://vi.spacelibre.cn/04-applications/website-hero-1440x900.svg
function WebsiteOrbits() {
  return <svg className="sky-orbits" viewBox="0 440 1440 460" preserveAspectRatio="xMaxYMid slice" aria-hidden="true">
    <defs>
      <linearGradient id="vi-flow" x1="0" y1="1" x2="1" y2="0">
        <stop offset="0%" stopColor="var(--theme-primary)" stopOpacity=".2" />
        <stop offset="45%" stopColor="var(--theme-secondary)" stopOpacity=".88" />
        <stop offset="100%" stopColor="var(--theme-accent)" />
      </linearGradient>
      <linearGradient id="vi-fade">
        <stop offset="48%" stopOpacity="0" />
        <stop offset="78%" stopOpacity="1" />
      </linearGradient>
      <mask id="vi-mask" maskUnits="userSpaceOnUse" width="1440" height="900" x="0" y="0" style={{ maskType: "alpha" }}>
        <rect width="1440" height="900" fill="url(#vi-fade)" />
      </mask>
    </defs>
    <g mask="url(#vi-mask)" opacity=".9" fill="none" stroke="url(#vi-flow)">
      <g transform="translate(1569.6 864) rotate(-24)">
        <ellipse rx="950.4" ry="234" strokeWidth="45" />
        <ellipse rx="813.6" ry="198" strokeWidth="33.3" />
        <ellipse rx="676.8" ry="162" strokeWidth="21.6" />
      </g>
    </g>
  </svg>;
}

function Hero({ t, home = false, data, search = "" }: { t: Words; home?: boolean; data: Catalogue; search?: string }) {
  const gp = data.sources.find(r => r.feed === "gp")?.rows;
  return <section className={home ? "sky-hero sky-panorama" : "sky-hero"}>
    {!home && <WebsiteOrbits />}
    <div className="sky-eyebrow"><SymbolIcon name="orbit"/> {t.t(data.sources.length ? "sky.network" : "sky.starlink")}</div>
    <h1>{t.t(home ? "sky.sky" : "sky.explore")}</h1>
    <p>{t.t("sky.all")} <b>{t.number(data.total)}</b>{gp ? <><i/>{t.t("sky.elements")} <b>{t.number(gp)}</b></> : null}<i/>{t.t("sky.tracked")} <b>{t.number(data.localCount)}</b></p>
    {home ? <Link className="sky-go" href="/catalogue">{t.t("sky.browse")} <SymbolIcon name="arrow"/></Link> :
      <form action="/catalogue" className="sky-search">
        <SymbolIcon name="search"/>
        <input type="search" name="q" aria-label={t.t("sky.find")} placeholder={t.t("sky.find")} defaultValue={search} key={search} />
        <button type="submit">{t.t("nav.searchLabel")}</button>
      </form>}
  </section>;
}

function SyncSummary({ t, data }: { t: Words; data: Catalogue }) {
  if (!data.sources.length) return null;
  const names: Record<string,string> = {
    satcat:"CelesTrak SATCAT", gp:t.t("sky.gpLabel"), manifest:"Starlink ITC", socrates:"CelesTrak SOCRATES",
  };
  return <details className="source-sync">
    <summary>{t.t("sky.sync")}</summary>
    {data.sources.map(r => <div key={r.feed}>
      <strong>{names[r.feed]}</strong>
      <span>{r.rows === null ? "—" : t.number(r.rows)}</span>
      {r.received && <time dir="ltr">{new Date(r.received).toISOString().slice(0,16).replace("T"," ")} UTC</time>}
      {r.error && <small>{t.t("sky.unavailable")} {/^HTTP \d+$/.test(r.error) ? r.error : ""}</small>}
    </div>)}
  </details>;
}

function Cards({ t, data, list = false }: { t: Words; data: Catalogue; list?: boolean }) {
  const time = (iso: string) => new Intl.DateTimeFormat(t.locale, {
    month:"short", day:"numeric", hour:"2-digit", minute:"2-digit", hourCycle:"h23", timeZone:"UTC",
  }).format(new Date(iso));
  return <div className={`sky-cards${list ? " compact" : ""}`}>
    {data.rows.map(([id, item]) => {
      const { name, arc } = item;
      const title = <div className="sky-item-title"><strong>{name}</strong><small>{t.t("catalogue.norad")} {id}</small></div>;
      if ((!arc && (item.kind || item.launch)) || (item.epoch && (!arc || data.gpOnly))) return <article className="sky-item" key={id}>
        {title}
        <small>{[item.kind,item.owner].filter(Boolean).join(" · ")} {item.epoch ? t.t("sky.gpLabel") : "CelesTrak SATCAT"}</small>
        <div className="sky-metrics">
          {item.launch && <span>{t.t("sky.launched")} <b>{item.launch}</b></span>}
          {item.decay ? <span>{t.t("sky.reentered")} <b>{item.decay}</b></span> :
            item.perigee != null && item.apogee != null && <span>{t.t("sky.range")} <b>{item.perigee} / {item.apogee} km</b></span>}
          {item.inclination != null && <span>{t.t("sky.incl")} <b>{item.inclination}°</b></span>}
        </div>
        {item.epoch && <details><summary>{t.t("sky.elements")}</summary>
          <small dir="ltr">{item.epoch}<br/>n {item.motion} · e {item.eccentricity}<br/>
            Ω {item.raan}° · ω {item.argp}° · M {item.anomaly}°</small>
        </details>}
        {arc && <Link prefetch={false} className="sky-item-link" href={`/trajectories/${arc.id}`}>{t.t("sky.track")}<SymbolIcon name="arrow"/></Link>}
      </article>;
      if (!arc) return <div className="sky-item untracked" key={id}>
        <SymbolIcon name="orbit"/>{title}<small>{t.t("sky.index")}</small>
      </div>;
      return <Link prefetch={false} className="sky-item" href={`/trajectories/${arc.id}`} key={id}>
        <div className="sky-identity">
          <span className="sky-avatar"><SymbolIcon name="orbit" /></span>
          {title}
        </div>
        <div className="sky-metrics">
          <span>{t.t("sky.height")} <b>{arc.altitude ? t.number(arc.altitude) + " km" : "—"}</b></span>
          <span title={arc.end}>{t.t("sky.until")} <b>{time(arc.end)} UTC</b></span>
        </div>
        <span className="sky-item-link">{t.t("sky.track")}<SymbolIcon name="arrow"/></span>
      </Link>;
    })}
  </div>;
}

export async function SkyCatalogue({ params }: { params: Params }) {
  const t = await getTranslator();
  const page = Math.max(1, Math.floor(Number(params.page) || 1));
  const tracked = params.tracked === "1";
  const gpOnly = params.tracked === "gp";
  const list = params.view === "list";
  const size = list ? 50 : 12;
  const data = localCatalogue(params.q ?? "", params.norad ?? "", (page - 1) * size, size, tracked, gpOnly);
  const pages = Math.ceil(data.matched / size);
  const href = (updates: Params) => {
    const query = new URLSearchParams();
    const values = { q: params.q, norad: params.norad, tracked: params.tracked, view: params.view, ...updates };
    for (const [k, v] of Object.entries(values)) if (v) query.set(k, v);
    return "/catalogue?" + query.toString();
  };
  return <div className="content sky-content" key={JSON.stringify(params)}>
    <div className="sky-wrap">
      <Hero t={t} data={data} search={params.q || params.norad}/>
      <SyncSummary data={data} t={t}/>
      {tracked && <p className="sky-note">{t.t("sky.orbitData")}</p>}
      <div className="sky-toolbar">
        <div className="sky-switch">
          <Link aria-current={!tracked && !gpOnly ? "page" : undefined} href={href({tracked: ""})}>{t.t("sky.all")}</Link>
          {data.sources.some(r => r.feed === "gp" && r.rows) && <Link aria-current={gpOnly ? "page" : undefined} href={href({tracked:"gp"})}>{t.t("sky.elements")}</Link>}
          <Link aria-current={tracked ? "page" : undefined} href={href({tracked: "1"})}>{t.t("sky.tracked")} <b>{t.number(data.localCount)}</b></Link>
        </div>
        <div className="sky-mode">
          {(["grid","list"] as const).map(view => <Link key={view} href={href({view})}
            title={t.t(`sky.${view}`)} aria-label={t.t(`sky.${view}`)}
            aria-current={list === (view === "list") ? "page" : undefined}><SymbolIcon name={view}/></Link>)}
        </div>
      </div>
      {(params.q || params.norad || !data.rows.length) && <p className="sky-match">
        {data.rows.length ? t.t("sky.results", {count: t.number(data.matched)}) : t.t("catalogue.noMatch")}
        <Link href="/catalogue">{t.t("sky.clear")}</Link>
      </p>}
      <Cards t={t} data={data} list={list}/>
      {pages > 1 && <div className="sky-pages">
        {page > 1 && <Link href={href({page:String(page-1)})}>← {t.t("catalogue.prev")}</Link>}
        <span>{page} / {pages}</span>
        {page < pages && <Link href={href({page:String(page+1)})}>{t.t("catalogue.next")} →</Link>}
      </div>}
    </div>
  </div>;
}

export async function SkyOverview() {
  const t = await getTranslator();
  const { sqlite } = getDb();
  const data = localCatalogue("", "", 0, 4);
  const hasForecast = sqlite.prepare("SELECT 1 FROM sqlite_master WHERE type='table' AND name='socrates_event'").get();
  const pass = hasForecast ? sqlite.prepare(`
    SELECT name1, name2, tca, min_range_km AS km FROM socrates_event
    WHERE tca > ? AND rel_speed_kms >= 1 AND min_range_km IS NOT NULL
    ORDER BY tca, rowid LIMIT 1`).get(new Date().toISOString()) as
    {name1: string; name2: string; tca: string; km: number} | undefined : undefined;
  const sample = hasForecast && sqlite.prepare("SELECT 1 FROM sqlite_master WHERE name='socrates_meta'").get()
    && sqlite.prepare("SELECT value FROM socrates_meta WHERE key='scope'").pluck().get() === "sample";
  const pairs = sqlite.prepare(`SELECT COUNT(*) FROM (
    SELECT DISTINCT min(trajectory_id,against_trajectory_id), max(trajectory_id,against_trajectory_id)
    FROM screening_jobs WHERE status='completed' AND against_trajectory_id IS NOT NULL)`).pluck().get() as number;
  const events = sqlite.prepare("SELECT count(*) FROM events").pluck().get() as number;
  return <div className="content sky-content sky-overview">
    <Hero t={t} home data={data}/>
    <div className="sky-wrap sky-home">
      <SyncSummary data={data} t={t}/>
      <Observations />
      <div className="sky-line sky-heading"><h2>{t.t("sky.predicted")}</h2></div>
      <div className="sky-summary">
        <Link className="sky-pass" href="/screening/socrates?upcoming=1">
          <div className="sky-line"><h2>{t.t("sky.forecast")}</h2><SymbolIcon name="arrow"/></div>
          <small>{t.t("nav.socrates")} · {sample ? t.t("sky.sample") : "CelesTrak"}</small>
          {pass ? <>
            <div className="sky-pair">
              <strong>{pass.name1}</strong>
              <div><small>{t.t("sky.distance")}</small><b>{distanceLabel(pass.km, "—", k => t.t(k))}</b></div>
              <strong>{pass.name2}</strong>
            </div>
            <footer><span>{pass.tca.slice(0,16).replace("T"," ")} UTC</span><span>{t.t("sky.caution")}</span></footer>
          </> : <p>{t.t("sky.none")}</p>}
        </Link>
        <Link className="sky-local" href="/conjunctions">
          <div className="sky-line"><h2>{t.t("sky.local")}</h2><SymbolIcon name="arrow"/></div>
          <small>{t.t("sky.compare")}</small>
          <p><SymbolIcon name="orbit"/>{t.t("sky.pairs", { count:t.number(pairs) })}</p>
          <strong>{t.t("sky.events", { count:t.number(events) })}</strong>
        </Link>
      </div>
      {!!data.rows.length && <>
        <div className="sky-line sky-heading"><h2>{t.t("sky.explore")}</h2>
          <Link href="/catalogue">{t.t("sky.browse")} →</Link></div>
        {!data.sources.length && <p className="sky-note">{t.t("sky.orbitData")}</p>}
        <Cards t={t} data={data}/>
      </>}
      <div className="sky-pages"><Link href="/?view=advanced">{t.t("sky.advanced")} →</Link></div>
    </div>
  </div>;
}

type Pass = { name1: string; name2: string; tca: string; km: number };

export function PassTimeline({ t, available, params }: {
  t: Words; available: boolean; params: { upcoming?: string; page?: string };
}) {
  const { sqlite } = getDb();
  const upcoming = params.upcoming !== "0";
  const edge = upcoming ? new Date().toISOString() : "";
  const where = "WHERE tca > ? AND rel_speed_kms >= 1 AND min_range_km IS NOT NULL";
  const total = available ? sqlite.prepare("SELECT COUNT(*) FROM socrates_event " + where).pluck().get(edge) as number : 0;
  const size = 20;
  const pages = Math.max(1, Math.ceil(total / size));
  const page = Math.min(pages, Math.max(1, Math.floor(Number(params.page) || 1)));
  const passes = total ? sqlite.prepare(`
    SELECT name1, name2, tca, min_range_km AS km FROM socrates_event ${where}
    ORDER BY tca, rowid LIMIT ? OFFSET ?`).all(edge, size, (page - 1) * size) as Pass[] : [];
  const href = (p: number) => `/screening/socrates?upcoming=${upcoming ? 1 : 0}&page=${p}`;
  const meta = available && sqlite.prepare("SELECT 1 FROM sqlite_master WHERE name='socrates_meta'").get()
    ? Object.fromEntries((sqlite.prepare("SELECT key, value FROM socrates_meta").all() as
      { key: string; value: string }[]).map(r => [r.key, r.value])) : {};
  return <div className="content sky-content" key={href(page)}>
    <div className="sky-wrap sky-timeline">
      <section className="sky-hero">
        <WebsiteOrbits />
        <div className="sky-eyebrow"><SymbolIcon name="time"/> {t.t("nav.socrates")}</div>
        <h1>{t.t("sky.timeline")}</h1>
        <p>{t.t(meta.scope === "sample" ? "socrates.sample" : "socrates.subtitle", {count:t.number(total)})}</p>
        <span>{t.t("sky.caution")}</span>
      </section>
      <div className="sky-toolbar">
        <div className="sky-switch">
          <Link aria-current={upcoming ? "page" : undefined} href="/screening/socrates">{t.t("sky.next")}</Link>
          <Link aria-current={!upcoming ? "page" : undefined} href="/screening/socrates?upcoming=0">{t.t("sky.any")}</Link>
        </div>
        <Link href="/screening/socrates?view=advanced">{t.t("sky.advanced")} →</Link>
      </div>
      <p>{t.t("sky.scope")}</p>
      <ol>
        {passes.map((pass, i) => <li key={i}>
          <time dateTime={pass.tca}>
            <b>{pass.tca.slice(11,19)} UTC</b> {pass.tca.slice(0,10)}
          </time>
          <div className="sky-pair">
            <strong>{pass.name1}</strong>
            <div><small>{t.t("sky.distance")}</small><b>{distanceLabel(pass.km, "—", k => t.t(k))}</b></div>
            <strong>{pass.name2}</strong>
          </div>
        </li>)}
      </ol>
      {!passes.length && <p>{t.t("sky.empty")}</p>}
      {pages > 1 && <div className="sky-pages">
        {page > 1 && <Link href={href(page-1)}>← {t.t("catalogue.prev")}</Link>}
        <span>{page} / {pages}</span>
        {page < pages && <Link href={href(page+1)}>{t.t("catalogue.next")} →</Link>}
      </div>}
      {meta.source_last_modified && <p>{t.t("socrates.sourceStamp",{at:meta.source_last_modified})}</p>}
    </div>
  </div>;
}

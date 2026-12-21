import { after } from "next/server";
import { getTranslator } from "@/lib/i18n/registry";
import { feeds, interval, observations, syncObservations, type Solar } from "@/lib/sources/observations";

function utc(ms: number) {
  return new Date(ms).toISOString().slice(0,19).replace("T"," ") + " UTC";
}

function FluxPlot({ rows, label }: { rows: Solar[]; label: string }) {
  const values = rows.map(r => r.flux);
  const low = Math.min(...values);
  const high = Math.max(...values);
  const first = rows[0].at - 86400000;
  const path = rows.map((r,i) => {
    // Break the trace across missing minutes and changes of spacecraft.
    const draw = i > 0 && rows[i-1].at - r.at <= 60000 && rows[i-1].satellite === r.satellite;
    const x = 600 * (r.at-first)/86400000;
    const y = high === low ? 50 : 96 - 92 * (r.flux-low)/(high-low);
    return (draw ? "L" : "M") + x.toFixed(2) + "," + y.toFixed(2);
  }).join("");
  return <div className="obs-plot">
    <div><small>{(high*1e9).toFixed(1)}</small><small>{(low*1e9).toFixed(1)}</small></div>
    <svg viewBox="0 0 600 100" preserveAspectRatio="none" role="img" aria-label={label}>
      <path d="M0 4H600M0 50H600M0 96H600" stroke="var(--sky-line)" fill="none" />
      <path d={path} stroke="currentColor" vectorEffect="non-scaling-stroke" strokeWidth="1.6" fill="none" />
    </svg>
  </div>;
}

export async function Observations() {
  const t = await getTranslator();
  const data = observations();
  const now = Date.now();
  // An initial CLI sync opts this database in. An empty checkout stays offline.
  if (Object.values(data).some(feed => feed.checked && now - feed.checked >= interval)) {
    after(async () => { await syncObservations(); });
  }
  function freshness(feed: typeof data.radio | typeof data.solar) {
    if (!feed.rows.length) return <p>{t.t("sky.missing")}</p>;
    const old = now - feed.rows[0].at > 1800000;
    const failed = feed.checked > (feed.received ?? 0);
    return <div className="obs-date">
      <time dateTime={new Date(feed.rows[0].at).toISOString()}>{utc(feed.rows[0].at)}</time>
      {old && <span>{t.t("sky.older")}</span>}
      {failed && <span>{t.t("sky.failed")}</span>}
    </div>;
  }
  const radio = data.radio.rows[0];
  const solar = data.solar.rows[0];
  return <section className="obs-section" id="observations">
    <h2>{t.t("sky.observed")}</h2>
    <div className="obs-grid">
      <article>
        <div className="sky-line"><h3>{t.t("sky.radio")}</h3>
          <a href="https://network.satnogs.org/about/" target="_blank" rel="noreferrer">{t.t("sky.satnogs")} ↗</a></div>
        {freshness(data.radio)}
        {radio && <>
          <a className="obs-value" href={`https://network.satnogs.org/observations/${radio.id}/`} target="_blank" rel="noreferrer">
            {radio.name || t.t("catalogue.norad") + " " + radio.norad} ↗
          </a>
          <p>{t.t("sky.station")} #{radio.station} · {t.t("sky.frames",{count:t.number(radio.frames)})}</p>
          <small>{t.t("sky.signalNote")}</small>
        </>}
      </article>
      <article>
        <div className="sky-line"><h3>{t.t("sky.solar")}</h3>
          <a href="https://www.swpc.noaa.gov/products/goes-x-ray-flux" target="_blank" rel="noreferrer">{t.t("sky.noaa")} ↗</a></div>
        {freshness(data.solar)}
        {solar && <>
          <div className="obs-line">
            <a className="obs-value" href={feeds.solar} target="_blank" rel="noreferrer">{(solar.flux*1e9).toLocaleString(t.locale,{maximumFractionDigits:2})} nW/m²</a>
            <small>{t.t("sky.goes",{id:solar.satellite})}</small>
          </div>
          <FluxPlot rows={data.solar.rows} label={t.t("sky.chart")}/>
          <small>{t.t("sky.chart")} · nW/m²</small>
        </>}
      </article>
    </div>
    {radio && <details>
      <summary>{t.t("sky.records",{count:t.number(data.radio.rows.length)})}</summary>
      {data.radio.rows.map(r => <a key={r.id} href={`https://network.satnogs.org/observations/${r.id}/`} target="_blank" rel="noreferrer">
        <time>{utc(r.at)}</time><b>{r.name} · {t.t("catalogue.norad")} {r.norad}</b>
        <span>{t.t("sky.station")} #{r.station}</span><span>{t.t("sky.frames",{count:t.number(r.frames)})} ↗</span>
      </a>)}
    </details>}
  </section>;
}

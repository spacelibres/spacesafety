// Browser bindings for the Rust clock and SpaceEyes. No propagation in JS.
"use strict";
// Browser interop for the Rust scene controls. Preserve the live Wasm instance.
function locateButtons() {
  const buttons=Array.from(document.querySelectorAll("[data-locate]"));
  for (const template of document.querySelectorAll("template[data-topic]"))
    buttons.push(...template.content.querySelectorAll("[data-locate]"));
  return buttons;
}
function bindScene(root) {
  const dialog = root.querySelector("dialog");
  const body = dialog.querySelector("#scene-body");
  const title = dialog.querySelector("h2");
  const panel = name => body.querySelector('[data-view="'+name+'"]');
  const tool = name => root.querySelector('[data-panel="'+name+'"]');
  const move = (name,selectors) => {
    for (const selector of selectors) {
      const node = document.querySelector(selector);
      if (node) panel(name).append(node);
    }
  };
  move("prefs",[".sky-nav .lang-picker","#prefs"]);
  root.querySelector(".world-zoom").append(root.querySelector("#scene-refresh"));
  move("info",[".world-info",".world article>small:last-child"]);
  move("target",[".world article>.sky-line","#transport"]);
  panel("target").querySelector("#target")?.after(panel("target").querySelector(".target-shield"));
  const safety=tool("safety");
  const heading=safety.getAttribute("aria-label");
  safety.dataset.heading=heading;
  function updateAlert() {
    const alert=panel("review").querySelector(".world-alert");
    safety.dataset.count=alert?.querySelector("strong").textContent ?? "?";
    const values=alert ? Array.from(alert.children, el=>el.textContent.trim()) : [dialog.dataset.error];
    safety.setAttribute("aria-label",[heading,...values].join(" · "));
    alert?.remove();
  }
  updateAlert();
  const back=root.querySelector("#scene-back");
  const history=[];
  const topic=panel("topic");
  const templates=new Map();
  function installSafety({badge,report}) {
    if(typeof badge!=="string" || typeof report!=="string") throw Error();
    const fragment=document.createElement("template");
    fragment.innerHTML=report;
    if(!fragment.content.querySelector("#leo")) throw Error();
    panel("safety").replaceChildren(fragment.content);
    fragment.innerHTML=badge;
    panel("review").prepend(fragment.content);
    for(const node of body.querySelectorAll("template[data-topic]")) templates.set(node.dataset.topic,node);
    const tips=document.getElementById("tip-panel");
    if(tips) {
      tool("entry").setAttribute("aria-label",tips.dataset.tipLabel);
      tool("entry").dataset.count=tips.dataset.tipCount;
      panel("entry").prepend(tips);
      tips.hidden=false;
      const choice=tips.querySelector("select");
      if(choice) choice.onchange=()=>{
        for(const card of tips.querySelectorAll("[data-tip]")) card.hidden=card.dataset.tip!==choice.value;
      };
    }
    move("bands",["#leo-bands"]);
    if (!panel("bands").querySelector("#leo-bands")) tool("bands").hidden=true;
    updateAlert();
    tool.ready=true;
    tool.onSafety?.();
  }
  let current,controller,active,section;
  // Keep the original nodes so selections, form values and disclosure state survive a return.
  function remember() {
    if (!dialog.open || !active) return;
    const nodes=active==="remote" ? Array.from(panel("remote").childNodes) : null;
    history.push({active,section,url:current,label:title.textContent,scroll:body.scrollTop,focus:document.activeElement,nodes});
    if(history.length>6) history.shift();
  }
  function mount(name) {
    if(section===name) return;
    if(section) templates.get(section).content.append(...topic.childNodes);
    section=name;
    if(name) {
      topic.append(templates.get(name).content);
      const sweep=topic.querySelector("#leo-sweep");
      if(sweep) sweep.open=true;
    }
  }
  const show = (name,label) => {
    controller?.abort();
    if(name!=="topic") mount(null);
    active=name;
    back.hidden=!history.length;
    title.textContent = label;
    for (const part of body.children) part.hidden = part.dataset.view !== name;
    if (!dialog.open) dialog.showModal();
    else title.focus({preventScroll:true});
    body.scrollTop = 0;
  };
  const needsSafety=new Set(["safety","review","entry","bands"]);
  const positions=panel("bands").querySelector("#leo-positions");
  let scanning=false;
  positions.ontoggle=async()=>{
    if(!positions.open || scanning || positions.dataset.ready) return;
    const host=positions.querySelector("[role=status]");
    scanning=true;
    host.textContent="…";
    try {
      const response=await fetch(positions.dataset.url,{
        mode:"same-origin",redirect:"error",cache:"no-store",signal:AbortSignal.timeout(30000)
      });
      if(!response.ok || !response.headers.get("content-type")?.includes("application/json")) throw Error();
      const html=await response.json();
      if(typeof html!=="string" || !html.length) throw Error();
      if(!root.isConnected) return;
      host.innerHTML=html;
      positions.dataset.ready="1";
    } catch {host.textContent=dialog.dataset.error;}
    finally {scanning=false;}
  };
  const retry=root.querySelector("#scene-retry");
  let wanted,flight;
  retry.onclick=()=>ensureSafety(wanted.name,wanted.label);
  async function ensureSafety(name,label) {
    wanted={name,label};
    show("pending",label);
    if(flight) return;
    flight=true;
    const status=panel("pending").querySelector("output");
    status.textContent="…";
    retry.hidden=true;
    try {
      const response=await fetch(root.dataset.safety,{
        mode:"same-origin",redirect:"error",cache:"no-store",signal:AbortSignal.timeout(30000)
      });
      if(!response.ok || !response.headers.get("content-type")?.includes("application/json")) throw Error();
      const snapshot=await response.json();
      if(!root.isConnected) return;
      installSafety(snapshot);
      if(active==="pending" && dialog.open) show(wanted.name,wanted.label);
    } catch {
      status.textContent=dialog.dataset.error;
      retry.hidden=false;
    } finally { flight=false; }
  }
  const load = async (url,label) => {
    if (url.origin !== location.origin) return;
    remember();
    show("remote",label);
    current=url;
    const dest=panel("remote");
    dest.textContent="…";
    controller=new AbortController();
    const {signal}=controller;
    try {
      const response=await fetch(url,{signal,mode:"same-origin",redirect:"error"});
      if (!response.ok || !response.headers.get("content-type")?.includes("text/html")) throw Error();
      const doc=new DOMParser().parseFromString(await response.text(),"text/html");
      const node=doc.querySelector(".sky-content");
      if (!node || signal.aborted) throw Error();
      node.querySelectorAll("script,link").forEach(n=>n.remove());
      dest.replaceChildren(...node.childNodes);
      const id=url.pathname.match(/^\/catalogue\/(\d+)$/)?.[1];
      if (id) document.dispatchEvent(new CustomEvent("spaceeyes-find",{detail:Number(id)}));
      if (url.hash) dest.querySelector("#" + CSS.escape(url.hash.slice(1)))?.scrollIntoView();
    } catch { if(!signal.aborted) dest.textContent=dialog.dataset.error; }
  };
  back.onclick=()=>{
    const prior=history.pop();
    if(!prior)return;
    mount(prior.section);
    show(prior.active,prior.label);
    if(prior.nodes) panel("remote").replaceChildren(...prior.nodes);
    current=prior.url;
    body.scrollTop=prior.scroll;
    if(prior.focus?.isConnected) prior.focus.focus({preventScroll:true});
  };
  dialog.onclose=()=>{
    controller?.abort();
    history.length=0;
    active=null;
    mount(null);
    panel("remote").replaceChildren();
  };
  const missing=root.querySelector("#missing-tool"), gaps=panel("missing");
  root.querySelector(".world-zoom").append(missing);
  const gapLabel=missing.getAttribute("aria-label");
  const menu=gaps.querySelector("select"), [prev,next]=gaps.querySelectorAll("button");
  let omitted;
  const pageSize=50;
  function openMissing(ids,label) {
    omitted??=JSON.parse(root.querySelector("[data-omitted]")?.dataset.omitted||"{}");
    const unchecked=new Set(JSON.parse(root.querySelector("#participants")?.dataset.unchecked||"[]"));
    const analysts=new Set(JSON.parse(gaps.dataset.analysts));
    let start=0;
    const page=()=>{
      const chunk=ids.slice(start,start+pageSize);
      gaps.querySelector("output").textContent=label+" · "+(start+1)+"–"+(start+chunk.length)+" / "+ids.length;
      prev.hidden=next.hidden=ids.length<=pageSize;
      prev.disabled=start===0;
      next.disabled=start+pageSize>=ids.length;
      menu.replaceChildren(...chunk.map(id=>{
        const reason=gaps.dataset[omitted[id]] || (unchecked.has(id)?"Spacebook COSPAR · ":"")+gaps.dataset.unknown;
        const evidence=analysts.has(id)?[gaps.dataset.analyst,gaps.dataset[omitted[id]]].filter(Boolean).join(" · "):reason;
        return new Option("NORAD "+id+" · "+evidence,String(id));
      }));
      menu.onchange();
    };
    menu.onchange=()=>{gaps.querySelector("a").href="/catalogue/"+menu.value+"/safety";};
    prev.onclick=()=>{start-=pageSize;page();};
    next.onclick=()=>{start+=pageSize;page();};
    page();
    remember();
    show("missing",gapLabel);
  }
  tool.gaps=(ids,label,empty=false)=>{
    if(empty && ids.length) {openMissing(ids,label);return;}
    missing.hidden=!ids.length;
    missing.setAttribute("aria-label",[gapLabel,label,ids.length].filter(Boolean).join(" · "));
    if(ids.length) missing.dataset.count=String(ids.length);
    else delete missing.dataset.count;
    missing.onclick=ids.length?()=>openMissing(ids,label):null;
  };
  function openTopic(name) {
    const button=body.querySelector('[data-open="'+name+'"]');
    remember();
    if(templates.has(name)) {
      mount(name);
      show("topic",templates.get(name).dataset.label||button.querySelector("span").textContent);
    } else tool(name).click();
  }
  for(const b of root.querySelectorAll("[data-panel]")) b.onclick=()=>{
    const name=b.dataset.panel,label=b.dataset.heading||b.getAttribute("aria-label");
    if(name.startsWith("/")) return load(new URL(name,location.href),label);
    if(!tool.ready && needsSafety.has(name)) return ensureSafety(name,label);
    show(name,label);
  };
  async function mapCatalogue(link) {
    const status=link.nextElementSibling;
    controller?.abort();
    controller=new AbortController();
    const {signal}=controller;
    status.textContent="…";
    try {
      if(!tool.filterCatalogue) throw Error();
      const response=await fetch(link.dataset.catalogueMap,{signal,mode:"same-origin",redirect:"error"});
      if(!response.ok || !response.headers.get("content-type")?.includes("application/json")) throw Error();
      const ids=await response.json();
      if(signal.aborted || !link.isConnected || !dialog.open) return;
      if(!Array.isArray(ids) || !ids.every(id=>Number.isInteger(id) && id>0)) throw Error();
      const placed=tool.filterCatalogue(ids,link.dataset);
      if(placed) dialog.close();
      else if(ids.length) {status.textContent="";tool.gaps(ids,link.dataset.label,true);}
      else status.textContent=link.dataset.empty;
    } catch {
      if(!signal.aborted) status.textContent=dialog.dataset.error;
    } finally {
      if(signal.aborted && status.textContent==="…") status.textContent="";
    }
  }
  body.addEventListener("click",e=>{
    const group=e.target.closest("[data-position-set]");
    if(group && tool.filterCatalogue) {
      const ids=JSON.parse(group.dataset.ids);
      const label=group.dataset.name;
      if(tool.filterCatalogue(ids,{label,shown:positions.dataset.shown})) dialog.close();
      else tool.gaps(ids,label,true);
      return;
    }
    const pair=e.target.closest("[data-scene-pair]");
    if(pair && tool.filterCatalogue) {
      const ids=JSON.parse(pair.dataset.scenePair);
      if(tool.filterCatalogue(ids,pair.dataset)) dialog.close();
      else tool.gaps(ids,pair.dataset.label,true);
      return;
    }
    if(e.target.closest("[data-locate],[data-point]:enabled")) {dialog.close();return;}
    const action=e.target.closest("[data-open]");
    if(action) {openTopic(action.dataset.open);return;}
    const a=e.target.closest("a[href]");
    if(!a || e.ctrlKey || e.metaKey || e.shiftKey || a.hasAttribute("download"))return;
    if(a.dataset.catalogueMap) {
      e.preventDefault();
      return mapCatalogue(a);
    }
    const href=a.getAttribute("href");
    if(!href)return;
    if(href.startsWith("#")) {
      const id=href.slice(1);
      const source=id.split("-")[0];
      if(templates.get(source)?.content.getElementById(id)) openTopic(source);
      const target=document.getElementById(id);
      if(a.closest("[data-gap]")) {
        const check=target?.querySelector(".leo-check");
        if(check) check.open=true;
      }
      if(!target)return;
      e.preventDefault();
      if(panel("bands").contains(target)&&panel("bands").hidden)tool("bands").click();
      if(panel("safety").contains(target)&&panel("safety").hidden)tool("safety").click();
      for(let p=target.parentElement;p;p=p.parentElement)if(p.tagName==="DETAILS")p.open=true;
      target.scrollIntoView({block:"start"});
      return;
    }
    const url=new URL(href,panel("remote").contains(a)?current:location.href);
    if(url.origin!==location.origin || !/^\/(catalogue|environment|screening|launches|reentry|docs|statistics|browse|observations)(\/|$)/.test(url.pathname))return;
    e.preventDefault();
    load(url,a.getAttribute("aria-label") || a.textContent.trim().slice(0,90));
  });
  panel("remote").addEventListener("submit",e=>{
    if(e.target.method!=="get")return;
    e.preventDefault();
    const url=new URL(e.target.getAttribute("action")||current,current);
    url.search=new URLSearchParams(new FormData(e.target));
    load(url,title.textContent);
  });
  return tool;
}

async function startViewer(version, prepared) {
  const el = id => document.getElementById(id);
  const tools = el("scene") && bindScene(el("scene"));
  const fleet = document.querySelector("[data-fleet]");
  const points = prepared?.points ?? JSON.parse(fleet ? fleet.dataset.fleet : document.querySelector("[data-track]").dataset.track);
  const slider = el("transport").querySelector("input");
  const toggle = el("toggle");
  const last = points.length - 1;
  const { instance } = prepared ?? await WebAssembly.instantiateStreaming(fetch("/viewer/clock.wasm" + version), {
    env: { epoch: fleet ? Number : i => points[i].ms }
  });
  const { tick, step } = instance.exports;
  let draw, frame, start, base, scene, timer;
  let subset = null, encounterActive=false, updateRings;
  const activeIndex = () => subset ? subset[slider.valueAsNumber] : slider.valueAsNumber;
  function resetBand() {
    if (!subset) return;
    const i = activeIndex();
    scene.filter_fleet(new Uint32Array());
    subset = null;
    slider.max = last;
    slider.value = i;
    el("band-reset").hidden = true;
    encounterActive=false;
    tools?.gaps([]);
    updateRings?.();
    document.querySelectorAll("[data-band],[data-encounter]").forEach(b=>b.setAttribute("aria-pressed","false"));
  }
  function select(i,center=true) {
    const p = points[i];
    const slot = subset ? subset.indexOf(i) : i;
    if (slot < 0) resetBand();
    slider.value = subset ? slot : i;
    if (fleet) {
      document.dispatchEvent(new CustomEvent("spaceeyes-focus",{detail:p[0]}));
      const label = "NORAD " + p[0];
      slider.setAttribute("aria-valuetext", label);
      el("target").textContent = label + " →";
      el("target").href = "/catalogue/" + p[0];
      const shield=el("target").parentElement.querySelector(".target-shield");
      if(shield) {shield.href=el("target").href+"/safety";shield.hidden=false;}
      el("height").textContent = (scene ? scene.altitude(i) : p[4]) + " km";
      if (draw && center) draw(i);
      return;
    }
    const label = new Date(p.ms).toISOString().replace("T"," ").replace(".000Z"," UTC");
    slider.setAttribute("aria-valuetext", label);
    el("instant").textContent = label;
    el("height").textContent = p.km + " km";
    el("marker").setAttribute("cx", p.x);
    el("marker").setAttribute("cy", p.y);
    if (draw) draw(i);
  }
  function stop() {
    cancelAnimationFrame(frame);
    frame = undefined;
    toggle.textContent = toggle.dataset.start;
  }
  function update(now) {
    const i = tick(last, base, now - start);
    if (i !== slider.valueAsNumber) select(i);
    if (i === last) stop();
    else frame = requestAnimationFrame(update);
  }
  if (!fleet) toggle.onclick = () => {
    if (frame !== undefined) return stop();
    if (slider.valueAsNumber === last) select(0);
    base = slider.valueAsNumber;
    start = performance.now();
    toggle.textContent = toggle.dataset.stop;
    frame = requestAnimationFrame(update);
  };
  function move(delta) {
    if (!fleet) stop();
    const slot = (fleet ? instance.exports.focus : step)(slider.valueAsNumber, delta, subset ? subset.length-1 : last);
    select(subset ? subset[slot] : slot);
  }
  el("back").onclick = () => move(-1);
  el("forward").onclick = () => move(1);
  slider.oninput = () => move(0);
  if (!fleet) document.addEventListener("visibilitychange", () => { if (document.hidden) stop(); });
  const lifecycle = new AbortController();
  if (tools) document.addEventListener("spaceeyes-find",e=>{
    const i=points.findIndex(p=>p[0]===e.detail);
    if(i>=0)select(i);
  },{signal:lifecycle.signal});
  select(0);
  el("fallback").hidden = true;
  el("transport").hidden = false;

  const canvas = el("earth");
  let observer, pending, drag;
  let review = fleet && el("review-map");
  function dispose() {
    clearInterval(timer);
    if (el("motion")) el("motion").hidden = true;
    if (review) {
      review.hidden = true;
      locateButtons().forEach(button => button.hidden = true);
    }
    lifecycle.abort();
    cancelAnimationFrame(pending);
    observer?.disconnect();
    scene?.free();
    scene = draw = undefined;
  }
  function fallback(err) {
    console.warn(err);
    dispose();
    canvas.hidden = true;
    const loading = el("globe-loading");
    if (loading) {
      loading.textContent = loading.dataset.error;
      loading.hidden = false;
    } else {
      el("trace").removeAttribute("hidden");
      el("flat").hidden = false;
    }
  }
  try {
    const bindings = prepared?.bindings ?? await import("/viewer/spaceeyes.js" + version);
    if(!prepared) await bindings.default({module_or_path:"/viewer/spaceeyes_bg.wasm" + version});
    const ctx = canvas.getContext("2d", {alpha:false});
    const style = getComputedStyle(document.documentElement);
    const palette = ["--bg-elev2","--primary","--text"].flatMap(key => {
      ctx.fillStyle = style.getPropertyValue(key).trim();
      ctx.fillRect(0,0,1,1);
      return Array.from(ctx.getImageData(0,0,1,1).data.slice(0,3));
    });
    scene = prepared?.globe ?? new bindings.Globe(JSON.stringify(points),fleet?.dataset.frame || "",new Uint8Array(palette));
    const slots = (tools || review) && new Map(points.map((p,i) => [String(p[0]),i]));
    if(tools) {
      const reset=el("band-reset");
      reset.onclick=()=>{resetBand();request();};
      el("scene").setAttribute("data-pairs-ready","");
      lifecycle.signal.addEventListener("abort",()=>el("scene").removeAttribute("data-pairs-ready"),{once:true});
      tools.filterCatalogue=(ids,{label,shown})=>{
        if(lifecycle.signal.aborted) throw Error();
        const indices=ids.map(id=>slots.get(String(id))).filter(Number.isInteger);
        if(!indices.length) return false;
        resetBand();
        tools.gaps(ids.filter(id=>!slots.has(String(id))),label);
        scene.filter_fleet(Uint32Array.from(indices));
        subset=indices;
        slider.max=indices.length-1;
        select(indices[0]);
        reset.querySelector("bdi").textContent=label+" · "+shown+" "+indices.length+" / "+ids.length;
        reset.dataset.lower="";
        reset.hidden=false;
        return true;
      };
    }
    const warning = new Uint8Array((()=>{
      ctx.fillStyle = style.getPropertyValue("--warning").trim();
      ctx.fillRect(0,0,1,1);
      return ctx.getImageData(0,0,1,1).data.slice(0,3);
    })());
    function connectSafety() {
      if(lifecycle.signal.aborted)return;
      review=fleet && el("review-map");
      if (tools) {
        const reset=el("band-reset"), dialog=el("scene-dialog"), status=el("band-status");
        const buttons=Array.from(dialog.querySelectorAll("[data-band]"));
        for(const card of dialog.querySelectorAll("#tip-panel [data-tip]")) {
          const button=card.querySelector("[data-tip-point]");
          const i=slots.get(card.dataset.tip);
          if(i===undefined) {button.title+=" · "+button.dataset.missing;continue;}
          button.disabled=false;
          button.onclick=()=>{resetBand();select(i);dialog.close();};
        }
        const participants=el("participants");
        const sources=Array.from(dialog.querySelectorAll("[data-encounter]"));
        if (participants) participants.hidden=!sources.length;

        const age=el("band-age");
        let flight,applied="";
        for (const b of buttons) b.dataset.summary=b.title;
        const size=b=>Number(b.dataset[age.value||"total"]);
        const chart=el("leo-bands");
        for (const opt of age.options) {
          const key=opt.value||"total";
          if (buttons.length && buttons.every(b=>b.hasAttribute("data-"+key))) {
            opt.dataset.label=opt.textContent;
            opt.textContent+=" · "+buttons.reduce((sum,b)=>sum+Number(b.dataset[key]),0);
          }
        }
        const filterLabel=()=>age.selectedOptions[0].dataset.label||age.selectedOptions[0].textContent;
        const describe=b=>age.value ? b.dataset.summary.split(" · ")[0]+" · "+filterLabel()+" · "+size(b)+" / "+b.dataset.total : b.dataset.summary;
        const refresh=()=>{
          flight?.abort();
          chart?.toggleAttribute("data-filtered",Boolean(age.value));
          el("provider-note").hidden=!age.selectedOptions[0].closest("optgroup");
          const peak=Math.max(1,...buttons.map(size));
          for(const b of buttons) {
            b.disabled=!size(b);
            b.title=describe(b);
            b.setAttribute("aria-label",b.title);
            const svg=b.querySelector("svg"), bar=svg.querySelector(".band-selection");
            svg.setAttribute("aria-label",b.title);
            svg.querySelector("title").textContent=b.title;
            const height=age.value?100*size(b)/peak:0;
            bar.setAttribute("y",100-height);
            bar.setAttribute("height",height);
            b.setAttribute("aria-pressed",String(!reset.hidden && applied===age.value && reset.dataset.lower===b.dataset.band));
          }
          if (buttons.length) {
            const largest=buttons.reduce((a,b)=>size(a)>size(b)?a:b);
            status.textContent=size(largest)?describe(largest):age.selectedOptions[0].textContent;
          }
        };
        age.disabled=!buttons.some(b=>b.hasAttribute("data-recent"));
        age.onchange=refresh;
        dialog.addEventListener("close",()=>flight?.abort());
        lifecycle.signal.addEventListener("abort",()=>flight?.abort());
        for (const b of [...buttons,...sources]) {
          const source=b.dataset.encounter;
          const output=source?participants.querySelector("output"):status;
          const summary=()=>source?b.title:describe(b);
          b.onfocus=b.onmouseenter=()=>{output.textContent=summary();};
          b.onclick=async()=>{
            flight?.abort();
            flight=new AbortController();
            const {signal}=flight;
            output.textContent="…";
            try {
              let ids;
              if(source) ids=JSON.parse(b.dataset.ids);
              else {
                const url="/bands/"+b.dataset.band+(age.value?"/"+age.value:"");
                const response=await fetch(url,{signal,mode:"same-origin",redirect:"error"});
                if (!response.ok || !response.headers.get("content-type")?.includes("application/json")) throw Error();
                ids=await response.json();
              }
              if (signal.aborted || !dialog.open || !scene) return;
              if (!Array.isArray(ids) || !ids.every(id=>Number.isInteger(id)&&id>0)) throw Error();
              const indices=ids.map(id=>slots.get(String(id))).filter(Number.isInteger);
              const name=source?b.dataset.name:b.dataset.summary.split(" · ")[0]+(age.value?" · "+filterLabel():"");
              const label=name+" · "+indices.length+" / "+ids.length;
              tools.gaps(ids.filter(id=>!slots.has(String(id))),name,!indices.length);
              if (!indices.length) {output.textContent=label;return;}
              scene.filter_fleet(Uint32Array.from(indices));
              subset=indices;
              encounterActive=Boolean(source);
              updateRings?.();
              slider.max=indices.length-1;
              select(indices[0]);
              reset.querySelector("bdi").textContent=label;
              reset.dataset.lower=b.dataset.band||"";
              applied=age.value;
              reset.hidden=false;
              [...buttons,...sources].forEach(btn=>btn.setAttribute("aria-pressed",String(btn===b)));
              output.textContent=summary();
              dialog.close();
            } catch { if (!signal.aborted) output.textContent=dialog.dataset.error; }
          };
        }
        refresh();
      }
      if (review) {
        const menu = review.querySelector("select");
        const rows = Array.from(review.querySelectorAll("[data-review]"));
        const controls = Array.from(review.querySelectorAll("[data-point]"));
        const located = controls.filter(b => slots.has(b.dataset.point));
        const index = b => slots.get(b.dataset.point);

        const layers = review.querySelectorAll("[data-layer-start]");
        const groups = Array.from(menu.children);
        const gapOptions = Array.from(menu.options).filter(o => rows[Number(o.value)].hasAttribute("data-gap")).map(o=>o.cloneNode(true));
        const layerOf = b => b.hasAttribute("data-gap-layer") ? "gap" : rows[b.dataset.layerStart].dataset.source;
        let layer;
        const matchesLayer = b => layer==="gap" ? b.parentElement.hasAttribute("data-gap") : b.parentElement.dataset.source===layer;
        updateRings=()=>{
          scene.mark_review(encounterActive?new Uint32Array():Uint32Array.from(located.filter(matchesLayer),index),warning);
          if (!tools || subset) return;
          const tab=Array.from(layers).find(b=>layerOf(b)===layer);
          const label=tab?.getAttribute("aria-label") || tab?.textContent.trim();
          const absent=controls.filter(b=>matchesLayer(b) && !slots.has(b.dataset.point));
          tools.gaps([...new Set(absent.map(b=>Number(b.dataset.point)))],label);
        };
        const show = (i,source=rows[i].dataset.source) => {
          if (layer !== source) {
            layer = source;
            menu.replaceChildren(...(source==="gap" ? gapOptions : groups));
            updateRings();
            for (const b of layers) b.setAttribute("aria-pressed",String(layerOf(b)===source));
            request();
          }
          menu.value=String(i);
          rows.forEach((row,k) => row.hidden = k !== i);
        };
        for (const b of located) {
          b.disabled = false;
          b.querySelector("span").textContent = "◎";
          b.onclick = () => select(index(b));
        }
        const focusRow = (i,source) => {
          if (encounterActive) {resetBand();request();}
          show(i,source);
          const point = rows[i].querySelector("button:enabled");
          if (point) select(index(point));
        };
        menu.onchange = () => focusRow(Number(menu.value),layer==="gap" ? layer : undefined);
        for (const b of layers) b.onclick = () => focusRow(Number(b.dataset.layerStart),layerOf(b));
        document.addEventListener("spaceeyes-focus",e => {
          const matches = located.filter(b => matchesLayer(b) && b.dataset.point === String(e.detail));
          if (matches.length && matches.every(b => b.parentElement.hidden)) {
            show(Number(matches[0].parentElement.dataset.review),layer);
          }
          located.forEach(b => b.setAttribute("aria-pressed",String(matches.includes(b))));
        },{signal:lifecycle.signal});
        for (const b of locateButtons()) {
          const i = Number(b.dataset.locate);
          if (!rows[i].querySelector("button:enabled")) continue;
          b.hidden = false;
          b.onclick = () => {
            focusRow(i);
            if(tools) return;
            menu.focus({preventScroll:true});
            review.closest(".world-frame").scrollIntoView({block:"center"});
          };
        }
        if(!tools) for (const link of review.querySelectorAll("a")) link.onclick = () => {
          const target = el(link.hash.slice(1));
          if (link.parentElement.hasAttribute("data-gap")) {
            const check=target.querySelector(".leo-check");
            if (check) check.open=true;
          }
          const more = target.closest("details");
          if (more) more.open = true;
        };
        show(0);
        review.hidden = false;
        document.dispatchEvent(new CustomEvent("spaceeyes-focus",{detail:points[activeIndex()][0]}));
      } else if(tools) {
        tools.gaps([]);
        scene.mark_review(new Uint32Array(),warning);
        request();
      }
    }
    let initialIndex;
    if(tools) {
      tools.onSafety=connectSafety;
      if(tools.ready) connectSafety();
      else {
        const pairs=JSON.parse(el("scene").dataset.markers);
        const index=id=>slots.get(String(id));
        const indices=Uint32Array.from(new Set(pairs.flat().map(index).filter(Number.isInteger)));
        initialIndex=indices[0];
        const absent=JSON.parse(fleet.dataset.frame).unplaced || [];
        updateRings=()=>{
          scene.mark_review(encounterActive?new Uint32Array():indices,warning);
          if (!subset) tools.gaps(absent,el("scene").dataset.markerLabel);
        };
        updateRings();
      }
    } else if(review) connectSafety();
    canvas.hidden = false;
    el("trace")?.setAttribute("hidden","");
    const loading = el("globe-loading");
    function paint() {
      pending = undefined;
      try {
        const ratio = Math.min(1, 1400 / Math.max(canvas.clientWidth,canvas.clientHeight));
        const w = Math.max(1,Math.round(canvas.clientWidth*ratio));
        const h = Math.max(1,Math.round(canvas.clientHeight*ratio));
        if (canvas.width !== w || canvas.height !== h) { canvas.width=w; canvas.height=h; }
        const bytes = scene.render(w,h,activeIndex());
        ctx.putImageData(new ImageData(new Uint8ClampedArray(bytes.buffer,bytes.byteOffset,bytes.length),w,h),0,0);
        if (loading && !loading.hidden) loading.hidden = true;
      } catch (err) { fallback(err); }
    }
    function request() { pending ??= requestAnimationFrame(paint); }
    draw = i => { if (fleet) scene.center(i); request(); };
    const on = (type,fn) => canvas.addEventListener(type,fn,{signal:lifecycle.signal,passive:false});
    on("pointerdown",e => {
      canvas.setPointerCapture(e.pointerId);
      drag={id:e.pointerId,x:e.clientX,y:e.clientY,moved:false};
    });
    on("pointermove",e => {
      if (drag?.id!==e.pointerId) return;
      const dx=e.clientX-drag.x, dy=e.clientY-drag.y;
      if (!drag.moved && Math.hypot(dx,dy)<3) return;
      drag={id:e.pointerId,x:e.clientX,y:e.clientY,moved:true};
      scene.orbit(dx*0.006,dy*0.006,1);
      request();
    });
    on("pointercancel",()=>{ drag=undefined; });
    on("pointerup",e => {
      if (drag?.id!==e.pointerId) return;
      if (!drag.moved && fleet) {
        const i=scene.pick(e.offsetX*canvas.width/canvas.clientWidth,e.offsetY*canvas.height/canvas.clientHeight);
        if (i>=0) {select(i);if(tools)tools("target").click();}
      }
      drag=undefined;
    });
    on("wheel",e => {
      e.preventDefault();
      scene.orbit(0,0,Math.exp(-Math.sign(e.deltaY)*0.12));
      request();
    });
    on("dblclick",()=>{scene.center(activeIndex()); request();});
    observer = new ResizeObserver(request);
    observer.observe(canvas);
    window.addEventListener("pagehide",e=>{if (!e.persisted) dispose();},{signal:lifecycle.signal});
    if (el("closer")) {
      for (const [id, scale] of [["closer",1.35],["farther",1/1.35]]) {
        el(id).onclick = () => { scene.orbit(0,0,scale); request(); };
      }
      if(prepared) {
        // Preserve camera orientation. Re-resolve the selected NORAD ID rather
        // than reusing a positional index from the previous catalogue.
        const index=slots.get(String(prepared.id));
        if(index!==undefined) select(index,false);
        paint();
      } else {
        if(initialIndex!==undefined) select(initialIndex);
        else review?.querySelector("[data-review]:not([hidden]) button:enabled")?.click();
        scene.orbit(0,0,(review || initialIndex!==undefined) && slider.valueAsNumber !== 0 ? 1.12 : 1.5);
        request();
      }
    } else draw(activeIndex());
    const motion = el("motion");
    if (fleet && motion) {
      const epoch = JSON.parse(fleet.dataset.frame).ms;
      const time = el("globe-time");
      const root = el("scene");
      const refreshButton = el("scene-refresh");
      const label = refreshButton?.getAttribute("aria-label");
      let paused=false, lastSecond=0, loadingFrame=false, failed=false, retryAt=0;
      let reloadRequired=false;
      const signal=lifecycle.signal;
      const held=()=>document.hidden || paused || subset || drag || el("scene-dialog")?.open;
      function indicate(seconds) {
        if(!refreshButton) return;
        const stale=seconds>300 || seconds<0 || failed;
        const state=subset ? refreshButton.dataset.clear : paused ? motion.dataset.play : label;
        const description=(stale ? refreshButton.dataset.stale+" · " : "")+state+" · "+new Date(epoch).toISOString().replace("T"," ").replace(".000Z"," UTC");
        refreshButton.setAttribute("aria-label",description);
        refreshButton.setAttribute("aria-disabled",String(Boolean(subset || paused)));
        refreshButton.setAttribute("aria-busy",String(loadingFrame));
        if(stale || paused) refreshButton.dataset.count=paused ? "Ⅱ" : "!";
        else delete refreshButton.dataset.count;
      }
      async function renew() {
        if(loadingFrame || signal.aborted || held() || reloadRequired) return;
        loadingFrame=true;
        let candidate;
        indicate(Math.floor((Date.now()-epoch)/1000));
        try {
          const response=await fetch(location.href,{
            cache:"no-store",mode:"same-origin",redirect:"error",
            signal:AbortSignal.any([signal,AbortSignal.timeout(30000)])
          });
          if(!response.ok || !response.headers.get("content-type")?.includes("text/html")) throw Error();
          const doc=new DOMParser().parseFromString(await response.text(),"text/html");
          if(signal.aborted || held()) return;
          const next=doc.getElementById("scene");
          if(!next) throw Error();
          if(next.dataset.build!==root.dataset.build || next.dataset.safety!==root.dataset.safety) {
            reloadRequired=true;
            throw Error();
          }
          next.querySelectorAll("script,link").forEach(n=>n.remove());
          const stage=next.querySelector("[data-fleet]");
          const frame=JSON.parse(stage.dataset.frame);
          if(!frame.motion || !Number.isSafeInteger(frame.ms) || frame.ms<=epoch ||
             Math.abs(Date.now()-frame.ms)>30000 || !next.querySelector("#motion")) throw Error();
          const targets=JSON.parse(stage.dataset.fleet);
          candidate=new bindings.Globe(stage.dataset.fleet,stage.dataset.frame,new Uint8Array(palette));
          candidate.inherit_view(scene);
          const id=points[activeIndex()][0];
          const index=targets.findIndex(p=>p[0]===id);
          if(index<0) {
            // Never silently substitute another target. Offer a full refresh.
            reloadRequired=true;
            throw Error();
          }
          // Validate a render before retiring the displayed Wasm instance.
          candidate.render(canvas.width,canvas.height,index);
          const focus=document.activeElement?.id;
          const control=document.activeElement?.dataset.panel;
          next.querySelector('[data-view="prefs"]').append(...root.querySelector('[data-view="prefs"]').childNodes);
          dispose();
          root.replaceWith(next);
          const globe=candidate;
          candidate=undefined;
          await startViewer(version,{instance,bindings,points:targets,globe,id});
          if(control) next.querySelector('[data-panel="'+CSS.escape(control)+'"]')?.focus({preventScroll:true});
          else if(focus) next.querySelector("#"+CSS.escape(focus))?.focus({preventScroll:true});
        } catch {
          if(!signal.aborted) {
            failed=true;
            retryAt=Date.now()+30000;
          }
        } finally {
          candidate?.free();
          loadingFrame=false;
          if(!signal.aborted) indicate(Math.floor((Date.now()-epoch)/1000));
        }
      }
      const refresh = () => {
        if (document.hidden || !scene) return;
        const seconds = Math.floor((Date.now()-epoch)/1000);
        if(refreshButton) {
          indicate(seconds);
          if((seconds>=270 || failed) && Date.now()>=retryAt) renew();
        }
        if(paused || seconds===lastSecond) return;
        if (seconds < 0 || seconds > 300 || !scene.advance(seconds)) {
          if(refreshButton) {
            failed=true;
            indicate(seconds);
          } else {
            clearInterval(timer);
            motion.disabled = true;
            motion.textContent = motion.dataset.stopped;
          }
          return;
        }
        lastSecond = seconds;
        time.textContent = new Date(epoch+seconds*1000).toISOString().replace("T"," ").replace(".000Z"," UTC");
        el("height").textContent = scene.altitude(activeIndex()) + " km";
        request();
      };
      if(refreshButton) {
        refreshButton.hidden=false;
        refreshButton.onclick=()=>{
          if(reloadRequired && !held()) location.reload();
          else renew();
        };
        document.addEventListener("visibilitychange",refresh,{signal});
      }
      motion.hidden = false;
      motion.onclick = () => {
        paused = !paused;
        motion.textContent = paused ? motion.dataset.play : motion.dataset.pause;
        refresh();
      };
      timer = setInterval(refresh,1000);
      refresh();
    }
  } catch (err) { fallback(err); }
}
startViewer(new URL(document.currentScript.src).search).catch(err => {
  console.warn(err);
  const loading = document.getElementById("globe-loading");
  if (loading) loading.textContent = loading.dataset.error;
});

// Browser bindings for the Rust clock and SpaceEyes. No propagation in JS.
"use strict";
(async () => {
  const el = id => document.getElementById(id);
  const fleet = document.querySelector("[data-fleet]");
  const points = JSON.parse(fleet ? fleet.dataset.fleet : document.querySelector("[data-track]").dataset.track);
  const slider = el("transport").querySelector("input");
  const toggle = el("toggle");
  const last = points.length - 1;
  const { instance } = await WebAssembly.instantiateStreaming(fetch("/viewer/clock.wasm"), {
    env: { epoch: i => points[i].ms }
  });
  const { tick, step } = instance.exports;
  let draw, frame, start, base;
  function select(i) {
    const p = points[i];
    slider.value = i;
    if (fleet) {
      document.dispatchEvent(new CustomEvent("spaceeyes-focus",{detail:p[0]}));
      const label = "NORAD " + p[0];
      slider.setAttribute("aria-valuetext", label);
      el("target").textContent = label + " →";
      el("target").href = "/catalogue/" + p[0];
      el("height").textContent = p[4] + " km";
      if (draw) draw(i);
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
    select((fleet ? instance.exports.focus : step)(slider.valueAsNumber, delta, last));
  }
  el("back").onclick = () => move(-1);
  el("forward").onclick = () => move(1);
  slider.oninput = () => move(0);
  if (!fleet) document.addEventListener("visibilitychange", () => { if (document.hidden) stop(); });
  select(0);
  el("fallback").hidden = true;
  el("transport").hidden = false;

  const canvas = el("earth");
  let scene, observer, pending, drag;
  const lifecycle = new AbortController();
  function dispose() {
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
    el("trace").removeAttribute("hidden");
    el("flat").hidden = false;
  }
  try {
    const bindings = await import("/viewer/spaceeyes.js");
    await bindings.default();
    const ctx = canvas.getContext("2d", {alpha:false});
    const style = getComputedStyle(document.documentElement);
    const palette = ["--bg-elev2","--primary","--text"].flatMap(key => {
      ctx.fillStyle = style.getPropertyValue(key).trim();
      ctx.fillRect(0,0,1,1);
      return Array.from(ctx.getImageData(0,0,1,1).data.slice(0,3));
    });
    scene = new bindings.Globe(JSON.stringify(points),fleet?.dataset.frame || "",new Uint8Array(palette));
    canvas.hidden = false;
    el("trace").setAttribute("hidden","");
    function paint() {
      pending = undefined;
      try {
        const ratio = Math.min(1, 1400 / Math.max(canvas.clientWidth,canvas.clientHeight));
        const w = Math.max(1,Math.round(canvas.clientWidth*ratio));
        const h = Math.max(1,Math.round(canvas.clientHeight*ratio));
        if (canvas.width !== w || canvas.height !== h) { canvas.width=w; canvas.height=h; }
        const bytes = scene.render(w,h,slider.valueAsNumber);
        ctx.putImageData(new ImageData(new Uint8ClampedArray(bytes.buffer,bytes.byteOffset,bytes.length),w,h),0,0);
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
        if (i>=0) select(i);
      }
      drag=undefined;
    });
    on("wheel",e => {
      e.preventDefault();
      scene.orbit(0,0,Math.exp(-Math.sign(e.deltaY)*0.12));
      request();
    });
    on("dblclick",()=>{scene.center(slider.valueAsNumber); request();});
    observer = new ResizeObserver(request);
    observer.observe(canvas);
    window.addEventListener("pagehide",e=>{if (!e.persisted) dispose();},{signal:lifecycle.signal});
    if (el("closer")) {
      for (const [id, scale] of [["closer",1.35],["farther",1/1.35]]) {
        el(id).onclick = () => { scene.orbit(0,0,scale); request(); };
      }
      scene.orbit(0,0,1.5);
      request();
    } else draw(slider.valueAsNumber);
  } catch (err) { fallback(err); }
})().catch(err => console.warn(err));

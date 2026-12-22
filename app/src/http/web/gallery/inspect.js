// DOM and Wasm bindings only. Mesh decoding, camera and rasterization live in Rust.
"use strict";
(() => {
  const panels = [...document.querySelectorAll("[data-mesh]")];
  let module, active;
  function close() {
    if (!active) return;
    const {panel, canvas, controller, model, observer, frame} = active;
    active = undefined;
    controller.abort();
    observer?.disconnect();
    cancelAnimationFrame(frame);
    model?.free();
    canvas.hidden = true;
    canvas.width = canvas.height = 1;
    panel.querySelector("button").hidden = true;
    panel.removeAttribute("aria-busy");
  }
  async function open(panel) {
    if (active) {active.panel.open = false; close();}
    const canvas = panel.querySelector("canvas");
    const reset = panel.querySelector("button");
    const controller = new AbortController();
    const state = active = {panel,canvas,controller};
    const signal = controller.signal;
    const error = panel.querySelector("small");
    error.hidden = true;
    panel.setAttribute("aria-busy","true");
    function fail() {
      if (active !== state) return;
      close();
      error.hidden = false;
    }
    try {
      const path = panel.dataset.mesh;
      if (!path.startsWith("/models/nasa/")) return fail();
      module ??= import("/viewer/mesh.js").then(async m => {await m.default(); return m;})
        .catch(err => {module = undefined; throw err;});
      const [api,reply] = await Promise.all([module,fetch(path,{signal,redirect:"error"})]);
      const size = Number(reply.headers.get("content-length"));
      if (!reply.ok || !(size > 0 && size <= 4194304)) return fail();
      const data = new Uint8Array(await reply.arrayBuffer());
      if (signal.aborted) return;
      if (data.length !== size) return fail();
      state.model = new api.Model(data);
      const ctx = canvas.getContext("2d");
      reset.hidden = canvas.hidden = false;
      panel.removeAttribute("aria-busy");
      function paint() {
        state.frame = undefined;
        if (signal.aborted || !panel.open) return;
        try {
          const w = Math.min(1024,Math.max(1,canvas.clientWidth));
          const h = Math.min(1024,Math.max(1,canvas.clientHeight));
          if (canvas.width !== w || canvas.height !== h) {canvas.width=w; canvas.height=h;}
          const rgba = state.model.render(w,h);
          ctx.putImageData(new ImageData(new Uint8ClampedArray(rgba.buffer,rgba.byteOffset,rgba.length),w,h),0,0);
        } catch {fail();}
      }
      function draw() {state.frame ??= requestAnimationFrame(paint);}
      function orbit(x,y,z) {state.model.orbit(x,y,z); draw();}
      let drag;
      canvas.addEventListener("pointerdown",e=>{
        canvas.setPointerCapture(e.pointerId);
        drag=e;
      },{signal});
      canvas.addEventListener("pointermove",e=>{
        if (drag?.pointerId !== e.pointerId) return;
        orbit((e.clientX-drag.clientX)*0.012,(e.clientY-drag.clientY)*0.012,1);
        drag=e;
      },{signal});
      canvas.addEventListener("lostpointercapture",()=>{drag=undefined;},{signal});
      canvas.addEventListener("wheel",e=>{
        e.preventDefault();
        orbit(0,0,Math.exp(-Math.sign(e.deltaY)*0.12));
      },{signal,passive:false});
      canvas.addEventListener("keydown",e=>{
        const delta = {ArrowRight:[0.2,0,1],ArrowLeft:[-0.2,0,1],ArrowUp:[0,-0.2,1],ArrowDown:[0,0.2,1],"+":[0,0,1.1],"-":[0,0,0.9]}[e.key];
        if (delta) {e.preventDefault(); orbit(...delta);}
      },{signal});
      reset.addEventListener("click",()=>{state.model.reset(); draw();},{signal});
      state.observer = new ResizeObserver(draw);
      state.observer.observe(canvas);
      draw();
    } catch {fail();}
  }
  for (const panel of panels) {
    panel.hidden = !!panel.dataset.object;
    panel.addEventListener("toggle",()=>{
      if (panel.open && !panel.hidden) open(panel);
      else if (active?.panel === panel) close();
    });
  }
  document.addEventListener("spaceeyes-focus",e=>{
    for (const panel of panels) {
      panel.hidden = panel.dataset.object !== String(e.detail);
      if (panel.hidden) {panel.open=false; if (active?.panel === panel) close();}
    }
  });
  window.addEventListener("pagehide",()=>{if(active)active.panel.open=false;close();});
})();

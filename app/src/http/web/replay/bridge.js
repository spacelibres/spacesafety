// Browser bindings for the Rust clock and CesiumJS. No propagation in JS.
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
  let scene, observer, handler;
  function fallback() {
    draw = undefined;
    if (observer) observer.disconnect();
    if (handler && !handler.isDestroyed()) handler.destroy();
    canvas.hidden = true;
    el("trace").removeAttribute("hidden");
    el("flat").hidden = false;
    if (scene && !scene.isDestroyed()) scene.destroy();
  }
  try {
    if (!window.WebGL2RenderingContext) return fallback();
    window.CESIUM_BASE_URL = "/viewer/";
    await new Promise((resolve, reject) => {
      const script = document.createElement("script");
      script.onload = resolve;
      script.onerror = reject;
      script.src = "/viewer/Cesium.js";
      document.head.append(script);
    });
    const C = window.Cesium;
    const color = key => C.Color.fromCssColorString(getComputedStyle(document.documentElement).getPropertyValue(key).trim());
    canvas.hidden = false;
    el("trace").setAttribute("hidden","");
    scene = new C.Scene({canvas,creditContainer:el("credits"),scene3DOnly:true,requestRenderMode:true,maximumRenderTimeChange:Infinity});
    scene.backgroundColor = color("--bg-elev2");
    // A single local WGS84 surface avoids terrain workers and remote services.
    const atlas = document.createElement("canvas");
    atlas.width = 1024;
    atlas.height = 512;
    const paint = atlas.getContext("2d");
    const tiles = [];
    for (let x = 0; x < 4; x++) for (let y = 0; y < 2; y++) {
      const tile = new Image();
      tile.src = "/viewer/Assets/Textures/NaturalEarthII/1/" + x + "/" + y + ".jpg";
      tiles.push(tile.decode().then(() => paint.drawImage(tile, x * 256, (1 - y) * 256)));
    }
    await Promise.all(tiles);
    const material = C.Material.fromType("Image", {image:atlas});
    const geometry = new C.RectangleGeometry({
      rectangle: C.Rectangle.MAX_VALUE, ellipsoid: C.Ellipsoid.WGS84,
      vertexFormat: C.MaterialAppearance.MaterialSupport.TEXTURED.vertexFormat
    });
    scene.primitives.add(new C.Primitive({
      geometryInstances: new C.GeometryInstance({geometry}),
      appearance: new C.MaterialAppearance({material,flat:true,translucent:false}),
      asynchronous:false
    }));
    scene.screenSpaceCameraController.minimumZoomDistance = 500000;
    const positions = points.map(p => fleet ? new C.Cartesian3(p[1],p[2],p[3]) : new C.Cartesian3(...p.metres));
    const dots = scene.primitives.add(new C.PointPrimitiveCollection());
    if (fleet) {
      const tint = color("--primary");
      positions.forEach((position,id) => dots.add({position,id,pixelSize:3,color:tint}));
      handler = new C.ScreenSpaceEventHandler(canvas);
      handler.setInputAction(({position}) => {
        const pick = scene.pick(position);
        if (Number.isInteger(pick?.id)) select(instance.exports.focus(pick.id,0,last));
      },C.ScreenSpaceEventType.LEFT_CLICK);
    } else {
      const lines = scene.primitives.add(new C.PolylineCollection());
      lines.add({positions, width:3, material:C.Material.fromType("Color",{color:color("--primary")})});
    }
    const dot = dots.add({position:positions[0],pixelSize:14,color:color("--text"),outlineColor:color("--primary"),outlineWidth:4});
    scene.camera.lookAt(positions[0],new C.HeadingPitchRange(0,-Math.PI/2,10500000));
    scene.camera.lookAtTransform(C.Matrix4.IDENTITY);
    function resize() {
      canvas.width = Math.min(canvas.clientWidth,1600);
      canvas.height = Math.max(1,Math.round(canvas.width * canvas.clientHeight / Math.max(1,canvas.clientWidth)));
      scene.camera.frustum.aspectRatio = canvas.width / canvas.height;
      scene.camera.frustum.fov = Math.min(2.75, 2 * Math.atan(Math.tan(0.48) * Math.max(1,canvas.width/canvas.height,canvas.height/canvas.width)));
      scene.requestRender();
    }
    resize();
    observer = new ResizeObserver(resize);
    observer.observe(canvas);
    draw = i => { dot.position = positions[i]; scene.requestRender(); };
    draw(slider.valueAsNumber);
    scene.rethrowRenderErrors = true;
    function render() {
      try {
        scene.initializeFrame();
        scene.render();
        requestAnimationFrame(render);
      } catch (err) { console.warn(err); fallback(); }
    }
    render();
  } catch (err) { console.warn(err); fallback(); }
})().catch(err => console.warn(err));

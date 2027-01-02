import { invoke } from "@tauri-apps/api/core";
import { currentMonitor, getCurrentWindow } from "@tauri-apps/api/window";

/** Real liquid glass for this window: the desktop's wallpaper, where the
 * window is over it, bent along the edge of each pane as the shell's own
 * glass bends it (`apps/shell/src/render/blob.hlsl`). Drawn on one canvas
 * under everything, only when something moved. */

/** The panes, each a lens. What is inside them stays flat. */
const PANES = ".nav, .card, .hero, .search-box, .update";

const VERTEX = `#version 300 es
void main() {
  vec2 p = vec2(gl_VertexID == 1 ? 3.0 : -1.0, gl_VertexID == 2 ? 3.0 : -1.0);
  gl_Position = vec4(p, 0.0, 1.0);
}`;

const FRAGMENT = `#version 300 es
precision highp float;
uniform sampler2D wall;
uniform vec4 cover;    // window pixel -> wallpaper: scale, offset
uniform vec4 pane;     // centre, half size
uniform vec4 shape;    // radius, pixels per point, is a pane, height
uniform vec4 ink;      // the theme's surface, is dark
uniform float transparency;
uniform float materialMode; // 1 = ordinary glass, 2 = liquid glass
out vec4 result;

float field(vec2 p) {
  vec2 q = abs(p - pane.xy) - pane.zw + shape.x;
  return length(max(q, 0.0)) + min(max(q.x, q.y), 0.0) - shape.x;
}

vec3 soft(vec2 p, float blur) {
  blur *= shape.y;
  vec2 uv = p * cover.xy + cover.zw;
  float texels = blur * cover.x * float(textureSize(wall, 0).x);
  float lod = max(log2(max(texels, 1.0)) - 0.5, 0.0);
  vec3 sum = textureLod(wall, uv, lod).rgb * 2.0;
  for (int k = 0; k < 8; k++) {
    float a = float(k) * 0.7853982;
    sum += textureLod(wall, uv + vec2(cos(a), sin(a)) * blur * cover.xy, lod).rgb;
  }
  return sum / 10.0;
}

void main() {
  vec2 p = vec2(gl_FragCoord.x, shape.w - gl_FragCoord.y);
  bool dark = ink.a > 0.5;
  vec3 shade = ink.rgb;
  bool refract = materialMode > 1.5;
  float strength = 1.0 - 0.45 * clamp((transparency - 0.75) / 0.25, 0.0, 1.0);
  float fill = clamp(1.0 - transparency / 0.75, 0.0, 1.0);
  if (shape.z < 0.5) {
    // Single background with no second dark sheet under the panes.
    float level = mix((refract ? 0.20 : 0.45) * strength, 1.0, fill);
    result = vec4(mix(soft(p, refract ? 5.0 : 15.0), shade, level), 1.0);
    return;
  }
  float d = field(p);
  // Its shadow on the window.
  float away = clamp(d / (16.0 * shape.y), 0.0, 1.0);
  float shadow = 0.13 * (1.0 - away) * (1.0 - away);
  float inside = clamp(0.5 - d, 0.0, 1.0);

  if (!refract) {
    vec3 seen = soft(p, 15.0);
    float tint = mix(0.45 * strength, 1.0, fill);
    result = vec4(mix(seen, shade, tint) * inside, inside + shadow * (1.0 - inside));
    return;
  }
  float bezel = min(22.0 * shape.y, min(pane.z, pane.w));
  float x = clamp(-d / bezel, 0.0, 1.0);
  vec2 g = vec2(field(p + vec2(1.0, 0.0)) - field(p - vec2(1.0, 0.0)),
                field(p + vec2(0.0, 1.0)) - field(p - vec2(0.0, 1.0)));
  vec2 n = x < 1.0 ? g / max(length(g), 1e-4) : vec2(0.0);
  float k = 1.0 - x;
  float k4 = k * k * k * k;
  float flank = max(1.0 - k4, 1e-3);
  float slope = min(k * k * k / pow(flank, 0.75), 6.0);
  float lean = slope / sqrt(1.0 + slope * slope);
  float bend = asin(lean) - asin(lean / 1.5);
  float travel = (pow(flank, 0.25) * bezel * 0.5 + 40.0 * shape.y) * tan(bend);
  float blur = 5.0 * mix(0.3, 1.0, x);
  vec3 seen = travel > 0.75
    ? vec3(soft(p - n * travel * 0.94, blur).r, soft(p - n * travel, blur).g, soft(p - n * travel * 1.07, blur).b)
    : soft(p, blur);
  float grey = dot(seen, vec3(0.2126, 0.7152, 0.0722));
  seen = clamp(mix(vec3(grey), seen, 1.18), 0.0, 1.0);

  // Tint, only as strong as the words on it need.
  float luma = dot(soft(p, 40.0), vec3(0.2126, 0.7152, 0.0722));
  float clash = dark ? smoothstep(0.2, 0.75, luma) : 1.0 - smoothstep(0.25, 0.8, luma);
  float tint = mix((0.04 + 0.18 * clash) * strength, 1.0, fill);
  seen = mix(seen, shade, tint);

  float facing = dot(n, normalize(vec2(-0.55, -0.83)));
  float edge = clamp(1.0 - abs(-d - 1.1 * shape.y) / (1.3 * shape.y), 0.0, 1.0);
  float glint = edge * (0.16 + 0.84 * pow(abs(facing), 2.5) * (facing > 0.0 ? 1.0 : 0.7));
  float shine = clamp(glint * 0.85 + k4 * (0.05 + 0.2 * facing * facing), 0.0, 1.0);
  seen = mix(seen, vec3(1.0), shine * strength * (1.0 - fill));
  seen *= 1.0 - clamp(1.0 - abs(x - 0.35) / 0.35, 0.0, 1.0) * 0.1 * (dark ? 1.0 : 0.6) * step(0.001, k);
  result = vec4(seen * inside, inside + shadow * (1.0 - inside));
}`;

export interface Look { surface: string; dark: boolean; material: "solid" | "glass" | "liquid"; transparency: number }
export interface Lens { look(look: Look): void; stop(): void }
export function moveCoverage(position: { x: number; y: number }, offset: { x: number; y: number }, origin: { x: number; y: number }) {
  return { x: position.x + offset.x - origin.x, y: position.y + offset.y - origin.y };
}
export function moveFrameDue(now: number, previous: number) { return now - previous >= 1000 / 40 - 0.5; }

/** `#rrggbb` as three numbers from 0 to 1. */
export function channels(hex: string): [number, number, number] {
  const value = Number.parseInt(hex.replace("#", ""), 16) || 0;
  return [(value >> 16) / 255, ((value >> 8) & 255) / 255, (value & 255) / 255];
}

/** From a pixel of the window, at (`x`, `y`) of a `w`×`h` screen, to the
 * wallpaper that fills that screen: scale and offset, in fractions of it. */
export function coverage(x: number, y: number, w: number, h: number, imageW: number, imageH: number) {
  const scale = Math.max(w / imageW, h / imageH);
  const [sx, sy] = [1 / (imageW * scale), 1 / (imageH * scale)];
  return [sx, sy, 0.5 + (x - w / 2) * sx, 0.5 + (y - h / 2) * sy] as const;
}

/**
 * Window move events can arrive faster than native IPC replies. Freeze draws
 * position reconciliation until the gesture settles (move events are rendered
 * directly), issue only one position request at a time once quiet,
 * and discard any result superseded by a newer move.
 */
export function settleWindowMoves(
  update: (current: () => boolean) => Promise<void>,
  suspend: () => void,
  delay = 120,
) {
  let revision = 0;
  let timer: ReturnType<typeof setTimeout> | undefined;
  let busy = false;
  let pending = false;
  let stopped = false;
  const flush = async () => {
    if (stopped || busy || timer !== undefined || !pending) return;
    pending = false;
    busy = true;
    const started = revision;
    try {
      await update(() => !stopped && started === revision);
    } catch { /* A closed window or monitor change can reject the query. */ }
    finally {
      busy = false;
      if (pending) void flush();
    }
  };
  return {
    moved() {
      if (stopped) return;
      ++revision;
      pending = true;
      suspend();
      clearTimeout(timer);
      timer = setTimeout(() => { timer = undefined; void flush(); }, delay);
    },
    stop() {
      stopped = true;
      clearTimeout(timer);
      pending = false;
    },
  };
}

function program(gl: WebGL2RenderingContext) {
  const made = gl.createProgram();
  for (const [kind, source] of [[gl.VERTEX_SHADER, VERTEX], [gl.FRAGMENT_SHADER, FRAGMENT]] as const) {
    const shader = gl.createShader(kind);
    if (!shader) return null;
    gl.shaderSource(shader, source);
    gl.compileShader(shader);
    if (!gl.getShaderParameter(shader, gl.COMPILE_STATUS)) console.warn("glass:", gl.getShaderInfoLog(shader));
    gl.attachShader(made, shader);
    gl.deleteShader(shader);
  }
  gl.linkProgram(made);
  if (gl.getProgramParameter(made, gl.LINK_STATUS)) return made;
  console.warn("glass:", gl.getProgramInfoLog(made));
  return null;
}

/** Puts the glass on `canvas`, for the panes of `app`. `null` when there is
 * no usable wallpaper sample, or no WebGL. */
export async function startLens(canvas: HTMLCanvasElement, app: HTMLElement, first: Look, signal?: AbortSignal, onUnavailable?: () => void, preferOwnWallpaper = false, externalWallpaper = false): Promise<Lens | null> {
  const requestPicture = async () => {
    const sent = await invoke<ArrayBuffer | number[]>(
      externalWallpaper ? "external_wallpaper_picture" : "wallpaper_picture", { preferOwnWallpaper }
    ).catch(() => null);
    return Array.isArray(sent) ? new Uint8Array(sent).buffer : sent;
  };
  // Width, height, then the pixels.
  const picture = await requestPicture();
  if (signal?.aborted || !picture || picture.byteLength <= 8) return null;
  const [initialW, initialH] = new Uint32Array(picture, 0, 2);
  if (!initialW || !initialH || picture.byteLength !== 8 + initialW * initialH * 4) return null;
  const gl = canvas.getContext("webgl2", { alpha: false, antialias: false, powerPreference: "low-power" });
  const shader = gl && program(gl);
  if (!gl || !shader) return null;
  let imageW = initialW, imageH = initialH;
  gl.useProgram(shader);
  const vao = gl.createVertexArray();
  gl.bindVertexArray(vao);
  const texture = gl.createTexture();
  gl.bindTexture(gl.TEXTURE_2D, texture);
  gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA8, imageW, imageH, 0, gl.RGBA, gl.UNSIGNED_BYTE, new Uint8Array(picture, 8));
  gl.generateMipmap(gl.TEXTURE_2D);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.LINEAR_MIPMAP_LINEAR);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);
  gl.blendFunc(gl.ONE, gl.ONE_MINUS_SRC_ALPHA);
  const at = (name: string) => gl.getUniformLocation(shader, name);
  const [cover, pane, shape, ink, transpar, mode] = [at("cover"), at("pane"), at("shape"), at("ink"), at("transparency"), at("materialMode")];

  let look = first;
  const place = { x: 0, y: 0, w: screen.width * devicePixelRatio, h: screen.height * devicePixelRatio };
  let frame = 0;
  let until = 0;
  let stopped = false;
  let origin = { x: 0, y: 0 };
  let offset = { x: 0, y: 0 };
  let monitorId: string | null = null;
  let positionReady = false;
  let moveUntil = 0;
  let lastDraw = -Infinity;
  let geometryDirty = true;
  let panes: { left: number; top: number; right: number; bottom: number; x: number; y: number; w: number; h: number; radius: number }[] = [];

  const draw = () => {
    const scale = devicePixelRatio;
    const [w, h] = [Math.round(innerWidth * scale), Math.round(innerHeight * scale)];
    if (!w || !h) return;
    if (canvas.width !== w || canvas.height !== h) { [canvas.width, canvas.height] = [w, h]; geometryDirty = true; }
    gl.viewport(0, 0, w, h);
    gl.uniform4f(cover, ...coverage(place.x, place.y, place.w, place.h, imageW, imageH));
    gl.uniform4f(ink, ...channels(look.surface), look.dark ? 1 : 0);
    gl.uniform1f(transpar, look.transparency);
    gl.uniform1f(mode, look.material === "liquid" ? 2 : 1);
    gl.disable(gl.BLEND);
    gl.disable(gl.SCISSOR_TEST);
    gl.uniform4f(shape, 0, scale, 0, h);
    gl.drawArrays(gl.TRIANGLES, 0, 3);
    gl.enable(gl.BLEND);
    gl.enable(gl.SCISSOR_TEST);
    if (geometryDirty) {
      panes = [];
      const page = app.querySelector(".page")?.getBoundingClientRect();
      for (const element of app.querySelectorAll<HTMLElement>(PANES)) {
        if (element.parentElement?.closest(PANES)) continue;
        const r = element.getBoundingClientRect();
        let [left, top, right, bottom] = [r.left - 16, r.top - 16, r.right + 16, r.bottom + 16];
        if (page && element.closest(".page")) [top, bottom] = [Math.max(top, page.top), Math.min(bottom, page.bottom)];
        [left, top, right, bottom] = [Math.max(left, 0), Math.max(top, 0), Math.min(right, innerWidth), Math.min(bottom, innerHeight)];
        if (right <= left || bottom <= top) continue;
        const radius = Number.parseFloat(getComputedStyle(element).borderTopLeftRadius) || 0;
        panes.push({ left, top, right, bottom, x: r.left + r.width / 2, y: r.top + r.height / 2,
          w: r.width, h: r.height, radius: Math.min(radius, r.width / 2, r.height / 2) });
      }
      geometryDirty = false;
    }
    for (const r of panes) {
      gl.scissor(Math.floor(r.left * scale), Math.floor(h - r.bottom * scale), Math.ceil((r.right - r.left) * scale), Math.ceil((r.bottom - r.top) * scale));
      gl.uniform4f(pane, r.x * scale, r.y * scale, r.w / 2 * scale, r.h / 2 * scale);
      gl.uniform4f(shape, r.radius * scale, scale, 1, h);
      gl.drawArrays(gl.TRIANGLES, 0, 3);
    }
  };
  const step = (now: number) => {
    frame = 0;
    if (stopped || document.hidden || !positionReady || gl.isContextLost()) return;
    if (now < moveUntil && !moveFrameDue(now, lastDraw)) { frame = requestAnimationFrame(step); return; }
    if (now < until) geometryDirty = true;
    draw();
    lastDraw = now;
    if (now < until) frame = requestAnimationFrame(step);
  };
  const wake = (milliseconds = 0) => {
    if (stopped || document.hidden || !positionReady) return;
    until = Math.max(until, performance.now() + milliseconds);
    if (!frame) frame = requestAnimationFrame(step);
  };

  const upload = (data: ArrayBuffer | null) => {
    if (!data || data.byteLength <= 8 || stopped || signal?.aborted) return false;
    const [w, h] = new Uint32Array(data, 0, 2);
    if (!w || !h || data.byteLength !== 8 + w * h * 4) return false;
    gl.bindTexture(gl.TEXTURE_2D, texture);
    gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA8, w, h, 0, gl.RGBA, gl.UNSIGNED_BYTE, new Uint8Array(data, 8));
    gl.generateMipmap(gl.TEXTURE_2D);
    imageW = w; imageH = h;
    return true;
  };
  let sampleTimer: ReturnType<typeof setTimeout> | undefined;
  let sampling = false;
  // Only sample while visible. One request at a time, including when moved.
  const scheduleSample = (delay = 800) => {
    clearTimeout(sampleTimer);
    if (!externalWallpaper || stopped || signal?.aborted || document.hidden || sampling) return;
    sampleTimer = setTimeout(async () => {
      if (stopped || signal?.aborted || document.hidden) return;
      sampling = true;
      const previousMonitor = monitorId;
      try {
        const data = await requestPicture();
        if (stopped || signal?.aborted || document.hidden || previousMonitor !== monitorId) return;
        if (upload(data)) { wake(); }
        // A renderer that stops (or becomes unavailable) must not leave its
        // last frame painted over the new desktop. Return to the lightweight
        // material until Settings resolves the newly visible source.
        else onUnavailable?.();
      } finally {
        sampling = false;
        scheduleSample();
      }
    }, delay);
  };
  const view = getCurrentWindow();
  const locate = async (current: () => boolean) => {
    const [position, outer, monitor] = await Promise.all([view.innerPosition(), view.outerPosition(), currentMonitor()]);
    if (!current() || signal?.aborted || !monitor) return;
    const id = `${monitor.position.x},${monitor.position.y},${monitor.size.width},${monitor.size.height}`;
    if (monitorId !== null && monitorId !== id && !externalWallpaper) {
      const data = await requestPicture();
      if (!current() || signal?.aborted) return;
      if (!upload(data)) { onUnavailable?.(); return; }
    }
    const changedMonitor = monitorId !== id;
    monitorId = id;
    origin = monitor.position;
    offset = { x: position.x - outer.x, y: position.y - outer.y };
    Object.assign(place, moveCoverage(outer, offset, origin), { w: monitor.size.width, h: monitor.size.height });
    positionReady = true;
    if (changedMonitor) scheduleSample(0);
    geometryDirty = true;
    wake();
  };
  const moves = settleWindowMoves(locate, () => {});
  const moving = () => { geometryDirty = true; wake(350); };
  const scrolled = () => { geometryDirty = true; wake(90); };
  const visibility = () => {
    if (document.hidden) { clearTimeout(sampleTimer); cancelAnimationFrame(frame); frame = 0; until = 0; }
    else { geometryDirty = true; moves.moved(); scheduleSample(0); wake(); }
  };
  const contextLost = (event: Event) => { event.preventDefault(); cancelAnimationFrame(frame); frame = 0; onUnavailable?.(); };
  const unmoved = await view.onMoved(({ payload: position }) => {
    if (positionReady && !stopped) {
      Object.assign(place, moveCoverage(position, offset, origin));
      moveUntil = performance.now() + 130;
      wake();
    }
    moves.moved();
  }).catch(() => () => {});
  try { await locate(() => !stopped && !signal?.aborted); } catch { /* Native blur fallback. */ }
  if (!positionReady || signal?.aborted) {
    clearTimeout(sampleTimer); moves.stop(); unmoved(); cancelAnimationFrame(frame); gl.deleteTexture(texture); gl.deleteVertexArray(vao); gl.deleteProgram(shader);
    return null;
  }
  const changes = new MutationObserver(moving);
  changes.observe(app, { childList: true, subtree: true, attributes: true, attributeFilter: ["class", "data-open"] });
  addEventListener("resize", moving);
  document.addEventListener("visibilitychange", visibility);
  canvas.addEventListener("webglcontextlost", contextLost);
  app.addEventListener("scroll", scrolled, { capture: true, passive: true });
  wake(350);

  return {
    look(next) { look = next; wake(); },
    stop() {
      if (stopped) return;
      stopped = true;
      clearTimeout(sampleTimer);
      moves.stop();
      cancelAnimationFrame(frame);
      unmoved();
      changes.disconnect();
      removeEventListener("resize", moving);
      document.removeEventListener("visibilitychange", visibility);
      canvas.removeEventListener("webglcontextlost", contextLost);
      app.removeEventListener("scroll", scrolled, { capture: true });
      gl.deleteTexture(texture);
      gl.deleteVertexArray(vao);
      gl.deleteProgram(shader);
    },
  };
}

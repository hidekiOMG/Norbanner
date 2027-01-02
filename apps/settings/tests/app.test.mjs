import assert from "node:assert/strict";
import { readFileSync, readdirSync } from "node:fs";
import { createRequire } from "node:module";
import path from "node:path";
import { fileURLToPath } from "node:url";
import test from "node:test";
import * as React from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { transformWithEsbuild } from "vite";

// Compile a source module to CommonJS without a WebView, network or Tauri.
const source = fileURLToPath(new URL("../src/", import.meta.url));
async function load(file, stubs = {}) {
  const filename = path.join(source, file);
  const { code } = await transformWithEsbuild(readFileSync(filename, "utf8"), filename, {
    format: "cjs", jsx: "automatic",
  });
  const module = { exports: {} };
  const base = createRequire(filename);
  const require = (id) => (id in stubs ? stubs[id] : base(id));
  new Function("require", "module", "exports", code)(require, module, module.exports);
  return module.exports;
}

const tauri = { "@tauri-apps/api/core": { invoke: async () => null } };

test("every language has exactly the English keys", () => {
  const dir = path.join(source, "i18n");
  const english = JSON.parse(readFileSync(path.join(dir, "en.json"), "utf8"));
  const keys = Object.keys(english).sort();
  for (const file of readdirSync(dir)) {
    const texts = JSON.parse(readFileSync(path.join(dir, file), "utf8"));
    assert.deepEqual(Object.keys(texts).sort(), keys, file);
    assert.equal(texts.title, "Mewon's", file);
    assert.equal(texts.shellControl, "Mewon's", file);
    assert.doesNotMatch(JSON.stringify(texts), /\bMewon\b(?!['’]s)/, file);
    assert.equal(texts.variantNames.length, english.variantNames.length, file);
    assert.deepEqual(Object.keys(texts.entryNames).sort(), Object.keys(english.entryNames).sort(), file);
    assert.deepEqual(Object.keys(texts.statusNames).sort(), Object.keys(english.statusNames).sort(), file);
    assert.equal(texts.wallpaperNames.length, 6, file);
  }
});

test("the search leads to cards that exist, in the section that has them", () => {
  const app = readFileSync(path.join(source, "App.tsx"), "utf8");
  const pageStart = app.indexOf("const pages: Record<Section");
  const pages = app.slice(pageStart, app.indexOf("\n  };", pageStart));
  const starts = [...pages.matchAll(/^ {4}(\w+): (?:<>|<Plugins)/gm)];
  const ids = new Map();
  starts.forEach((start, i) => {
    const page = pages.slice(start.index, starts[i + 1]?.index);
    for (const [, id] of page.matchAll(/ id="([\w-]+)"/g)) ids.set(id, start[1]);
  });
  for (const [file, section] of [["Plugins", "plugins"], ["WallpaperSettings", "wallpaper"], ["CommandShortcuts", "shortcuts"]]) {
    const code = readFileSync(path.join(source, `${file}.tsx`), "utf8");
    for (const [, id] of code.matchAll(/ id="([\w-]+)"/g)) ids.set(id, section);
  }
  const entries = [...app.matchAll(/section: "(\w+)"(?: as Section)?, label.*?target: "([\w-]+)"/g)];
  assert.ok(entries.length > 60);
  for (const [, section, target] of entries) {
    if (target === "shell-lifecycle") {
      assert.match(app, /<button id="shell-lifecycle"/);
      assert.equal(ids.has(target), false, "global action is not buried in a page");
    } else assert.equal(ids.get(target), section, target);
  }
});

test("patches merge into nested objects and replace lists", async () => {
  const { merge } = await load("config.ts", tauri);
  const config = { bar: { persistent: true, clock: { showIcon: true, showDate: false }, entries: [{ id: "a", enabled: true }] } };
  const merged = merge(config, { bar: { clock: { showDate: true }, entries: [] } });
  assert.deepEqual(merged, { bar: { persistent: true, clock: { showIcon: true, showDate: true }, entries: [] } });
  // The original is untouched.
  assert.equal(config.bar.clock.showDate, false);
});

test("cards in a scrollable page keep their height", () => {
  // An untitled card is a flex child with `overflow: hidden`; without
  // `flex: none` it collapses to its padding when the page is taller than
  // the window, hiding the bar's position controls.
  const css = readFileSync(path.join(source, "styles.css"), "utf8");
  assert.match(css, /\.page > \*[^{]*\{[^}]*flex:\s*none/);
});

test("clearing the wallpaper invalidates the cached preview", async () => {
  let previews = 0;
  const invoke = async (name) => {
    if (name === "wallpaper_preview") {
      previews += 1;
      return `preview-${previews}`;
    }
    if (name === "clear_wallpaper") return null;
    throw new Error(`unexpected invoke: ${name}`);
  };
  const { clearWallpaper, loadWallpaperPreview } = await load("config.ts", {
    "@tauri-apps/api/core": { invoke },
  });
  assert.equal(await loadWallpaperPreview(), "preview-1");
  assert.equal(await loadWallpaperPreview(), "preview-1");
  await clearWallpaper();
  assert.equal(await loadWallpaperPreview(), "preview-2");
});

test("ordered bar editor renders drag handles and toggles; separators are optional", async () => {
  const { ListEditor, moveListEntry } = await load("controls.tsx");
  const items = [{ id: "logo", enabled: true }, { id: "spacer", enabled: false }, { id: "clock", enabled: true }, { id: "spacer", enabled: true }];
  const html = renderToStaticMarkup(React.createElement(ListEditor, {
    items, names: { logo: "Logo", clock: "Clock", spacer: "Space" },
    upLabel: "Up", downLabel: "Down", dragLabel: "Reorder",
    addSpacerLabel: "Add separator", removeSpacerLabel: "Remove separator", onChange: () => {},
  }));
  assert.match(html, /ordered-preview/);
  assert.match(html, /data-enabled="false"/);
  assert.equal((html.match(/role="switch"/g) ?? []).length, 4);
  assert.equal((html.match(/class="editor-handle"/g) ?? []).length, 4);
  assert.match(html, /aria-keyshortcuts="ArrowUp ArrowDown"/);
  assert.match(html, /Add separator/);
  assert.equal((html.match(/aria-label="Remove separator"/g) ?? []).length, 2);
  assert.deepEqual(moveListEntry(items, 3, 1), [items[0], items[3], items[1], items[2]]);
  assert.deepEqual(moveListEntry(items, -1, 1), items);
  const status = renderToStaticMarkup(React.createElement(ListEditor, {
    items: [{ id: "battery", enabled: true }], names: { battery: "Battery" },
    upLabel:"Up", downLabel:"Down", onChange:()=>{},
  }));
  assert.doesNotMatch(status, /editor-add|editor-remove/);
});

test("adding or removing a separator preserves the hidden control centre", async () => {
  const { mergeVisibleBarEntries, restoreEntryOrder } = await load("settingsVisibility.ts");
  const power = { id:"power", enabled:true };
  const logo = { id:"logo", enabled:true };
  const spacer = { id:"spacer", enabled:false };
  assert.deepEqual(mergeVisibleBarEntries([logo, power, spacer], [logo], false), [logo, power]);
  assert.deepEqual(mergeVisibleBarEntries([logo,power], [logo,spacer], false), [logo,power,spacer]);
  assert.deepEqual(restoreEntryOrder([power,spacer,logo,spacer], [logo,spacer,power]), [logo,spacer,power,spacer]);
});

test("Settings material fallback has a uniform readable tint without native blur", async () => {
  const css = readFileSync(path.join(source, "styles.css"), "utf8");
  const fallback = css.slice(css.indexOf("/* No live wallpaper capture or native Windows blur."));
  assert.match(fallback, /background: color-mix\(in srgb, var\(--fallback-base\) var\(--fallback-opacity\), transparent\)/);
  assert.match(fallback, /data-material="glass"\]:not\(\[data-lens\]\)/);
  assert.match(fallback, /data-material="liquid"\]:not\(\[data-lens\]\)/);
  assert.doesNotMatch(fallback, /(?:linear|radial)-gradient|backdrop-filter:\s*blur/);
  const { settingsFallbackOpacity } = await load("config.ts", tauri);
  assert.equal(settingsFallbackOpacity("solid", 1), 100);
  assert.equal(settingsFallbackOpacity("glass", 1), 90);
  assert.equal(settingsFallbackOpacity("liquid", 1), 82);
  assert.equal(settingsFallbackOpacity("liquid", 0), 100);
  assert.ok(settingsFallbackOpacity("liquid", .86) >= 82);
});

test("the stepper clamps to its range", async () => {
  const { Stepper } = await load("controls.tsx");
  const html = renderToStaticMarkup(React.createElement(Stepper, {
    value: 1, min: 1, max: 10, label: "Shown", onChange: () => {},
  }));
  assert.match(html, /aria-label="−" disabled/);
  assert.match(html, /<output class="stepper-value">1<\/output>/);
});

test("every text is used somewhere", () => {
  const code = readdirSync(source).filter((file) => /\.tsx?$/.test(file))
    .map((file) => readFileSync(path.join(source, file), "utf8")).join("\n");
  const english = JSON.parse(readFileSync(path.join(source, "i18n", "en.json"), "utf8"));
  const unused = Object.keys(english).filter((key) => !new RegExp(`\\b${key}\\b`).test(code));
  assert.deepEqual(unused, []);
});

test("every command with a shortcut has a name in every language", async () => {
  const { SHORTCUT_COMMANDS } = await load("shortcuts.ts");
  const dir = path.join(source, "i18n");
  for (const file of readdirSync(dir)) {
    const { commandNames } = JSON.parse(readFileSync(path.join(dir, file), "utf8"));
    assert.deepEqual(Object.keys(commandNames).sort(), [...SHORTCUT_COMMANDS].sort(), file);
  }
});

test("shortcuts are read as the shell writes them, and never take a typing key", async () => {
  const { shortcutOf, sameShortcut, showShortcut } = await load("shortcuts.ts");
  const press = (keyCode, held = {}) =>
    shortcutOf({ keyCode, ctrlKey: false, altKey: false, shiftKey: false, metaKey: false, ...held });
  assert.deepEqual(press(87, { ctrlKey: true, shiftKey: true }), { keys: "ctrl+shift+w" });
  assert.deepEqual(press(32, { altKey: true }), { keys: "alt+space" });
  assert.deepEqual(press(119), { keys: "f8" });
  assert.equal(press(17, { ctrlKey: true }), "pending");
  assert.equal(press(87), "typing");
  assert.equal(press(87, { shiftKey: true }), "typing");
  assert.ok(sameShortcut("shift+ctrl+w", "ctrl+shift+w"));
  assert.ok(!sameShortcut("", ""));
  assert.equal(showShortcut("ctrl+shift+w"), "Ctrl + Shift + W");
});

test("compact collections render only actual categories and mark no image when external is visible", async () => {
  const config = await load("config.ts", tauri);
  const controls = await load("controls.tsx");
  const { WallpaperGallery } = await load("WallpaperGallery.tsx", {
    "./config": config, "./controls": controls, "./wallpaper-catalog": { WALLPAPERS: [
      { id: 1, preview: "a.jpg", collection: "other", name: "First" },
      { id: 12, preview: "b.jpg", collection: "mewons", name: "New art" },
    ] },
  });
  const texts = { ...JSON.parse(readFileSync(path.join(source, "i18n", "en.json"), "utf8")) };
  const html = renderToStaticMarkup(React.createElement(WallpaperGallery, {
    texts, ownWallpaper: false, externalVisible: true, desktopEnabled: true,
    onApplied: () => {}, onImportFile: () => {}, library: null,
  }));
  assert.match(html, /data-wallpaper-id="1"[^>]*aria-pressed="false"/);
  assert.match(html, /data-wallpaper-id="12"[^>]*aria-pressed="false"/);
  assert.match(html, /Mewon&#x27;s/);
  assert.match(html, />Other<\/button>/);
  assert.match(html, />Menucito<\/button>/);
  assert.doesNotMatch(html, /class="wallpaper-name"/);
  assert.doesNotMatch(html, /Use Windows wallpaper/);
  assert.match(html, /Import custom wallpapers/);
  const gallery = readFileSync(path.join(source, "WallpaperGallery.tsx"), "utf8");
  assert.doesNotMatch(gallery, /clearWallpaper|onUseWindows/);
  const manifest = readFileSync(path.join(source, "wallpaper-catalog.tsv"), "utf8")
    .split(/\r?\n/).filter(line => line.trim() && !line.startsWith("#")).map(line => line.split("\t"));
  assert.ok(manifest.length > 0 && manifest.every(row => row.length === 4));
  assert.equal(new Set(manifest.map(row => row[0])).size, manifest.length);
});

test("the glass lines the wallpaper up with the window's place on the screen", async () => {
  const { coverage, channels } = await load("lens.ts");
  // Same shape as the screen: the window's corner falls where it is.
  const [sx, sy, x, y] = coverage(480, 270, 1920, 1080, 3840, 2160);
  assert.deepEqual([x, y].map((v) => v.toFixed(3)), ["0.250", "0.250"]);
  assert.ok(Math.abs(sx * 1920 - 1) < 1e-9 && Math.abs(sy * 1080 - 1) < 1e-9);
  // A taller picture is cropped above and below, never at the sides.
  const [tx, ty, left, top] = coverage(0, 0, 1920, 1080, 1000, 1000);
  assert.ok(Math.abs(left) < 1e-9 && top > 0.2 && Math.abs(tx - ty) < 1e-9);
  assert.deepEqual(channels("#ff0080"), [1, 0, 128 / 255]);
});

test("glass drag coalesces native queries and rejects obsolete positions", async () => {
  const { settleWindowMoves } = await load("lens.ts", {
    ...tauri, "@tauri-apps/api/window": {},
  });
  const sleep = (ms) => new Promise(resolve => setTimeout(resolve, ms));
  const requests = [];
  let pauses = 0;
  const moves = settleWindowMoves(current => new Promise(resolve => {
    requests.push({current, resolve});
  }), () => { pauses++; }, 15);
  try {
    for (let i = 0; i < 30; i++) moves.moved();
    assert.equal(pauses, 30);
    assert.equal(requests.length, 0);
    await sleep(40);
    assert.equal(requests.length, 1);
    assert.equal(requests[0].current(), true);
    moves.moved();
    await sleep(40);
    assert.equal(requests.length, 1, "no concurrent position queries");
    assert.equal(requests[0].current(), false, "reject stale position");
    requests[0].resolve();
    await sleep(40);
    assert.equal(requests.length, 2);
    assert.equal(requests[1].current(), true);
    moves.stop();
    assert.equal(requests[1].current(), false);
    requests[1].resolve();
    moves.moved();
    await sleep(40);
    assert.equal(requests.length, 2);
  } finally {
    moves.stop();
    for (const request of requests) request.resolve();
  }
});


test("live glass uses physical move coordinates, including negative monitor origins", async () => {
  const { moveCoverage, moveFrameDue } = await load("lens.ts", { ...tauri, "@tauri-apps/api/window": {} });
  assert.deepEqual(moveCoverage({x:-1420,y:240},{x:8,y:10},{x:-1920,y:0}), {x:508,y:250});
  assert.deepEqual(moveCoverage({x:-1410,y:241},{x:8,y:10},{x:-1920,y:0}), {x:518,y:251});
  assert.equal(moveFrameDue(1020, 1000), false);
  assert.equal(moveFrameDue(1030, 1000), true);
  const app = readFileSync(path.join(source, "App.tsx"), "utf8");
  assert.doesNotMatch(app, /className="nav-subtitle"/);
  assert.match(app, /className="nav-title"/);
});


test("lifecycle action stays outside the independently scrolling navigation", () => {
  const app = readFileSync(path.join(source, "App.tsx"), "utf8");
  const css = readFileSync(path.join(source, "styles.css"), "utf8");
  const navStart = app.indexOf('<nav className="nav"');
  const nav = app.slice(navStart, app.indexOf("</nav>", navStart));
  assert.equal((app.match(/id="shell-lifecycle"/g) ?? []).length, 1);
  assert.match(nav, /className="nav-links"[\s\S]*?<\/div>\s*<button id="shell-lifecycle"/);
  assert.match(nav, /onClick=\{\(\) => void changeShell\(shellState === "stopped"\)\}/);
  assert.match(nav, /disabled=\{!shellActionEnabled\}/);
  assert.match(app, /shellActionEnabled = !shellBusy && \(shellState === "running" \|\| shellState === "stopped"\)/);
  assert.match(app, /shellState === "running" \? t\.shellStop : t\.shellStart/);
  assert.match(app, /if \(target === "shell-lifecycle"\)[\s\S]*?\.focus\(\)/);
  assert.doesNotMatch(app, /const SECTIONS:[^\n]*"about"/);
  assert.match(css, /\.nav-links\s*\{[^}]*overflow:\s*hidden auto/);
  assert.match(css, /\.nav-action\.tonal-button\s*\{[^}]*flex:\s*none/);
});

test("Spanish menu names describe the actual controls, and the configuration keys stay intact", () => {
  const app = readFileSync(path.join(source, "App.tsx"), "utf8");
  const es = JSON.parse(readFileSync(path.join(source, "i18n", "es.json"), "utf8"));
  assert.equal(es.barLogo, "Botón de inicio");
  assert.equal(es.barLogoIcon, "Icono del botón de inicio");
  assert.equal(es.navDesktop, "Escritorio y widgets");
  assert.equal(es.navBar, "Barra de tareas");
  assert.equal(es.launcher, "Menú de inicio");
  assert.equal((app.match(/onChange=\{\(wallpaper\) => change\(\{ desktop: \{ wallpaper \} \}\)\}/g) ?? []).length, 1);
  assert.equal((app.match(/onChange=\{\(sampleScreen\) => change\(\{ desktop: \{ sampleScreen \} \}\)\}/g) ?? []).length, 1);
});


test("Settings corners are a separate reversible preference in visual effects", () => {
  const app = readFileSync(path.join(source, "App.tsx"), "utf8");
  const css = readFileSync(path.join(source, "styles.css"), "utf8");
  const config = readFileSync(path.join(source, "config.ts"), "utf8");
  assert.match(app, /section: "look", label: t.settingsCorners,.*target: "settings-window-corners"/);
  assert.match(app, /<Card id="settings-window-corners">[\s\S]*?disabled=\{!corners \|\| cornerBusy \|\| corners.systemManaged\}/);
  assert.match(app, /onChange=\{changeCorners\}/);
  assert.match(app, /corners\?\.systemManaged \? t.settingsCornersNative/);
  assert.match(config, /invoke<CornerPreference>\("set_settings_corners", \{ enabled \}\)/);
  assert.match(css, /\.nav-title\s*\{[^}]*translateY\(2px\)/);
});


test("soft corner compositing follows the native rounded region; glass stays stable on maximize", () => {
  const app = readFileSync(path.join(source, "App.tsx"), "utf8");
  const css = readFileSync(path.join(source, "styles.css"), "utf8");
  const config = readFileSync(path.join(source, "config.ts"), "utf8");
  assert.match(app, /listen<boolean>\("settings-corners-shape"/);
  assert.match(app, /wantsSoftEdge = lensed && cornerApplied && !!corners\?\.enabled/);
  assert.match(app, /data-soft-corners=\{\(wantsSoftEdge && softEdge\) \|\| undefined\}/);
  assert.match(app, /await setSettingsSoftCorners\(lensed\)/);
  assert.doesNotMatch(app, /await setSettingsSoftCorners\(wantsSoftEdge\)/);
  assert.match(css, /\.app\[data-lens\]\[data-soft-corners\] \{ clip-path: inset\(0 round 14px\); \}/);
  assert.match(config, /invoke<boolean>\("set_settings_soft_corners", \{ enabled \}\)/);
});


test("shared desktop settings reconcile without reverting local changes", async () => {
  const { reconcileConfig, merge } = await load("config.ts", tauri);
  const original = {
    theme: { liquidGlass: true, mode: "dark", glassTint: 0 },
    appearance: { neonFrame: true },
    desktop: { icons: true, arrange: "free", liveWallpaper: "" },
    dashboard: { lyrics: false }, bar: { entries: [{ id: "clock", enabled: true }] },
  };
  const menuEdit = merge(original, {
    theme: { liquidGlass: false, mode: "light" },
    appearance: { neonFrame: false },
    desktop: { icons: false, arrange: "categories", liveWallpaper: "movie.mp4" },
    dashboard: { lyrics: true }, bar: { entries: [{ id: "clock", enabled: false }] },
  });
  assert.deepEqual(reconcileConfig(original, menuEdit, 3, 3, {}), menuEdit);
  assert.equal(reconcileConfig(original, structuredClone(original), 3, 3, {}), original);
  assert.equal(reconcileConfig(original, menuEdit, 2, 3, {}), original);
  assert.equal(reconcileConfig(original, menuEdit, 3, 3, { theme: { glassTint: 0.3 } }), original);
  assert.equal(reconcileConfig(null, original, 0, 0, {}), original);
});

test("shared configuration refreshes outside the wallpaper page and protects save responses", () => {
  const app = readFileSync(path.join(source, "App.tsx"), "utf8");
  const effect = app.slice(app.indexOf("// The desktop menu, launcher and Settings share"), app.indexOf("// The window's own material"));
  assert.match(effect, /await saveQueue.current/);
  assert.match(effect, /onFocusChanged/);
  assert.match(effect, /document.hidden/);
  assert.doesNotMatch(effect, /section !==/);
  assert.match(effect, /reconcileConfig/);
  assert.doesNotMatch(app, /setConfigState\(saved\)/);
});


test("global material selection, migration and transparency use the same reference", async () => {
  const { selectedMaterial, effectiveMaterial, materialTransparency, materialFill, materialStrength } = await load("config.ts", tauri);
  const config = { theme: { liquidGlass: true }, appearance: { performance: "balanced" } };
  assert.equal(selectedMaterial(config.theme), "liquid");
  assert.equal(materialTransparency(config.theme), 0.75);
  config.theme.material = "glass";
  assert.equal(effectiveMaterial(config), "glass");
  config.theme.materialTransparency = 0;
  assert.equal(effectiveMaterial(config), "solid");
  config.theme.materialTransparency = 0.75;
  config.appearance.performance = "max";
  assert.equal(effectiveMaterial(config), "solid");
  assert.equal(selectedMaterial(config.theme), "glass");
  assert.equal(materialFill(0.75), 0);
  assert.equal(materialFill(0), 1);
  assert.equal(materialStrength(0.75), 1);
  assert.ok(materialStrength(1) < materialStrength(0.75));
});

test("appearance exposes one global material card and one transparency slider", () => {
  const app = readFileSync(path.join(source, "App.tsx"), "utf8");
  const card = app.slice(app.indexOf('<Card id="liquid-glass"'), app.indexOf('<Card id="fonts"'));
  assert.match(card, /VisualChoices<SystemMaterial>/);
  for (const material of ["solid", "glass", "liquid"]) assert.ok(card.includes(`value: "${material}"`));
  assert.equal((card.match(/<Slider /g) ?? []).length, 1);
  assert.match(card, /materialTransparency: v \/ 100/);
  assert.doesNotMatch(card, /glassTint|glassFrame|frameTransparency/);
  assert.match(app, /data-material=\{material\}/);
  assert.match(app, /if \(!showGlass \|\| !canvas.current/);
  assert.match(app, /ownWallpaperShown, externalVisible/);
  assert.match(app, /data-lens=\{\(showGlass && lensed\)/);
});

test("external wallpaper samples feed the same lens without a hidden-window capture loop", () => {
  const lens = readFileSync(path.join(source, "lens.ts"), "utf8");
  assert.match(lens, /externalWallpaper \? "external_wallpaper_picture" : "wallpaper_picture"/);
  assert.match(lens, /document.hidden \|\| sampling/);
  assert.match(lens, /sampling = true/);
  assert.match(lens, /if \(upload\(data\)\)/);
  assert.match(lens, /else onUnavailable\?\.\(\)/);
  assert.match(lens, /clearTimeout\(sampleTimer\)/);
});

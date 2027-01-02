import { useCallback, useEffect, useMemo, useRef, useState, type CSSProperties, type ReactNode } from "react";
import { listen } from "@tauri-apps/api/event";
import { getVersion } from "@tauri-apps/api/app";
import { getCurrentWindow } from "@tauri-apps/api/window";
import {
  checkUpdate, updatesAvailable, defaultConfig, forgetWallpaperPreview, getAutostart, installUpdate, loadConfig, loadWallpaperPreview, listFonts, logoPreview, merge, reconcileConfig,
  editDesktop, openReleaseNotes, openRepository, pickLogo, saveConfig, schemePreview, setAutostart, getShellState, setShellRunning, type ShellState,
  getSettingsCorners, setSettingsCorners, setSettingsSoftCorners, wallpaperEngineRunning, type CornerPreference,
  selectedMaterial, effectiveMaterial, materialTransparency, materialFill, materialStrength, settingsFallbackOpacity, type SystemMaterial,
  DESKTOP_ICON_SIZES, HOVER_EFFECTS, LYRICS_ANIMATIONS, VARIANTS, type Config, type DesktopIconSize, type HoverEffect, type LyricsAnimation, type Palette, type Patch, type UpdateInfo,
} from "./config";
import { Card, ColourInput, ListEditor, Row, Segmented, Select, Slider, Stepper, SubRow, Toggle, VisualChoices } from "./controls";
import { barVisibility, visibleBarEntries, mergeVisibleBarEntries, restoreEntryOrder } from "./settingsVisibility";
import { LANGUAGE_OPTIONS, resolveLanguage, textsFor, type Texts } from "./i18n";
import { UpdateBanner } from "./UpdateBanner";
import { WallpaperGallery } from "./WallpaperGallery";
import { WallpaperFolderCard } from "./WallpaperSettings";
import { CommandShortcuts } from "./CommandShortcuts";
import { showShortcut } from "./shortcuts";
import { DesktopThemes } from "./DesktopThemes";
import { FONTS_CHANGED, GoogleFonts } from "./GoogleFonts";
import { Plugins } from "./Plugins";
import { startLens, type Lens, type Look } from "./lens";
import mewonLogo from "./assets/mewon-logo.png";
import windowsLogo from "./assets/windows-start.png";

export type Section = "wallpaper" | "style" | "look" | "desktop" | "bar" | "panels" | "sound" | "shortcuts" | "performance" | "plugins" | "general";
/** Quick choices for the system's main colour (`theme.sourceColor`). */
const MAIN_COLOURS = ["#d32f2f", "#f57c00", "#fbc02d", "#388e3c", "#00897b", "#1e88e5", "#5e35b1", "#d81b60"];

const SECTIONS: readonly Section[] = ["wallpaper", "style", "look", "desktop", "bar", "panels", "sound", "shortcuts", "performance", "plugins", "general"];

type GlyphName = "search" | "moon" | "sun" | "bolt" | "sparkles" | "speed" | "balance" | "eye" | "power" | "wallpaper";

function Glyph({ name, size = 18 }: { name: GlyphName; size?: number }) {
  const paths: Record<GlyphName, ReactNode> = {
    wallpaper: <><rect x="3.5" y="4.5" width="17" height="15" rx="3" /><circle cx="9" cy="10" r="1.6" /><path d="m4 17 5-4.5 4 3.5 2.5-2 4.5 3.5" /></>,
    search: <><circle cx="11" cy="11" r="7" /><path d="m20 20-3.5-3.5" /></>,
    moon: <path d="M20 14.5A8.5 8.5 0 0 1 9.5 4a8.5 8.5 0 1 0 10.5 10.5Z" />,
    sun: <><circle cx="12" cy="12" r="4" /><path d="M12 2v2M12 20v2M4.9 4.9l1.4 1.4M17.7 17.7l1.4 1.4M2 12h2M20 12h2M4.9 19.1l1.4-1.4M17.7 6.3l1.4-1.4" /></>,
    bolt: <path d="M13 2 4 14h7l-1 8 9-12h-7l1-8Z" />,
    sparkles: <><path d="m12 3 1.6 4.4L18 9l-4.4 1.6L12 15l-1.6-4.4L6 9l4.4-1.6L12 3Z" /><path d="m19 15 .8 2.2L22 18l-2.2.8L19 21l-.8-2.2L16 18l2.2-.8L19 15Z" /></>,
    speed: <><path d="M4 17a8 8 0 1 1 16 0" /><path d="m12 13 4-4" /><circle cx="12" cy="13" r="1.5" /></>,
    balance: <><path d="M12 3v18" /><path d="M5 7h14" /><path d="m5 7-3 6h6L5 7Zm14 0-3 6h6l-3-6Z" /></>,
    power: <><path d="M12 3v9M6.1 5.9a8.4 8.4 0 1 0 11.8 0" /></>,
    eye: <><path d="M2 12s3.5-7 10-7 10 7 10 7-3.5 7-10 7S2 12 2 12Z" /><circle cx="12" cy="12" r="3" /></>,
  };
  return <svg className="glyph" width={size} height={size} viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.7" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">{paths[name]}</svg>;
}

/** A font family picker (every font installed) with a preview of the one
 * chosen. */
function FontRow({ label, value, onChange }: { label: string; value: string; onChange: (font: string) => void }) {
  const [fonts, setFonts] = useState<string[]>([]);
  useEffect(() => {
    const load = () => listFonts().then(setFonts).catch(() => { /* The typed name still works. */ });
    void load();
    // A font installed from Google Fonts joins the list.
    window.addEventListener(FONTS_CHANGED, load);
    return () => window.removeEventListener(FONTS_CHANGED, load);
  }, []);
  // The configured font may not be installed: keep it visible as the choice.
  const options = fonts.includes(value) || !value ? fonts : [value, ...fonts];
  return <Row label={label} stacked>
    {fonts.length === 0
      ? <input className="text-input" value={value} aria-label={label}
        onChange={(event) => onChange(event.target.value)} />
      : <Select label={label} value={value}
        options={options.map((font) => ({ value: font, label: font }))}
        onChange={onChange} />}
    <span className="font-preview" style={{ fontFamily: `"${value}", sans-serif` }} aria-hidden="true">
      Aa Bb Cc · 0123 · The quick brown fox
    </span>
  </Row>;
}

interface SearchEntry {
  section: Section;
  label: string;
  hint?: string;
  target?: string;
  keywords?: string;
  available?: boolean;
}

const normalizeText = (value: string) =>
  value.normalize("NFD").replace(/[\u0300-\u036f]/g, "").toLowerCase();
/** Line icons for the navigation pane, drawn on a 24-unit grid. */
function NavIcon({ section }: { section: Section }) {
  const paths: Record<Section, ReactNode> = {
    style: <><circle cx="12" cy="12" r="8.5" /><circle cx="8.5" cy="10" r="1.3" /><circle cx="12" cy="7.5" r="1.3" /><circle cx="15.5" cy="10" r="1.3" /><path d="M12 20.5c-1.5 0-2-1.2-1.4-2.3.7-1.3-.1-2.7-1.6-2.7H7" /></>,
    desktop: <><rect x="3.5" y="4.5" width="17" height="12" rx="3" /><path d="M9 20h6M12 16.5V20M7 8.5h3M7 11.5h3" /></>,
    wallpaper: <><rect x="3.5" y="4.5" width="17" height="15" rx="3.5" /><circle cx="9" cy="10" r="1.6" /><path d="m4 17 5-4.5 4 3.5 2.5-2 4.5 3.5" /></>,
    shortcuts: <><rect x="3" y="6" width="18" height="12" rx="3" /><path d="M7 10h.01M10.5 10h.01M14 10h.01M17 10h.01M8.5 14h7" /></>,
    sound: <><path d="M4 9.5v5h3.5L12 18.5v-13L7.5 9.5z" /><path d="M15.5 9a4.2 4.2 0 0 1 0 6M18 6.5a7.8 7.8 0 0 1 0 11" /></>,
    bar: <><rect x="3.5" y="3.5" width="17" height="17" rx="4" /><path d="M8.5 3.5v17" /><circle cx="6" cy="7.5" r=".6" /><circle cx="6" cy="10.5" r=".6" /></>,
    panels: <><rect x="3.5" y="3.5" width="17" height="17" rx="4" /><path d="M8 3.5v4.5a2 2 0 0 0 2 2h4a2 2 0 0 0 2-2V3.5M9 20.5V17a2 2 0 0 1 2-2h2a2 2 0 0 1 2 2v3.5" /></>,
    look: <><path d="M4 7h10M18 7h2M4 17h4M12 17h8" /><circle cx="16" cy="7" r="2" /><circle cx="10" cy="17" r="2" /></>,
    performance: <><path d="M4 17a8 8 0 1 1 16 0" /><path d="m12 13 4-4" /><circle cx="12" cy="13" r="1.5" /></>,
    plugins: <><path d="M9 4.5v4M15 4.5v4M6.5 8.5h11v3.5a5.5 5.5 0 0 1-11 0z" /><path d="M12 17.5v3" /></>,
    general: <><circle cx="12" cy="12" r="3" /><path d="M12 3.5v2.5M12 18v2.5M3.5 12H6M18 12h2.5M6 6l1.8 1.8M16.2 16.2 18 18M6 18l1.8-1.8M16.2 7.8 18 6" /></>,
  };
  return <svg className="nav-icon" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.7" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">{paths[section]}</svg>;
}

function sectionLabel(t: Texts, section: Section): string {
  return {
    style: t.navStyle, look: t.navLook, desktop: t.navDesktop, wallpaper: t.navWallpaper, shortcuts: t.navShortcuts, bar: t.navBar, panels: t.navPanels,
    sound: t.navSound, performance: t.performance,
    plugins: t.navPlugins, general: t.navGeneral,
  }[section];
}

/** Maps the shell's Material roles onto the window's CSS variables. */
function paletteStyle(palette: Palette | null): CSSProperties {
  if (!palette) return {};
  const vars: Record<string, string> = {};
  for (const [role, colour] of Object.entries(palette)) {
    vars[`--m3-${role.replace(/[A-Z]/g, (c) => `-${c.toLowerCase()}`)}`] = colour;
  }
  return vars as CSSProperties;
}

/** Whether the scheme is a light one, judged by its surface colour, so the
    window's native parts (scrollbar, dropdowns) and the logo follow it. */
function isLightPalette(palette: Palette | null): boolean {
  const hex = palette?.surface?.replace("#", "");
  if (!hex || hex.length !== 6) return false;
  const [r, g, b] = [0, 2, 4].map((i) => parseInt(hex.slice(i, i + 2), 16) / 255);
  return 0.2126 * r + 0.7152 * g + 0.0722 * b > 0.5;
}

function hoverLabel(t: Texts, value: HoverEffect): string {
  return { lift: t.hoverLift, glow: t.hoverGlow, tile: t.hoverTile, none: t.hoverNone }[value];
}

function lyricsAnimationLabel(t: Texts, value: LyricsAnimation): string {
  return { beautiful: t.lyricsBeautiful, sweep: t.lyricsSweep, word: t.lyricsWord, line: t.lyricsLine, fade: t.lyricsFade }[value];
}

/** The choices, with one written by hand in `shell.json` too. */
const withCurrent = (options: readonly string[], current: string) =>
  options.includes(current) ? options : [current, ...options];

const HOTKEYS = ["super", "alt+space", "ctrl+space", "none"] as const;

export function App() {
  const [config, setConfigState] = useState<Config | null>(null);
  const [palette, setPalette] = useState<Palette | null>(null);
  const [autostart, setAutostartState] = useState<boolean | undefined>(undefined);
  const [section, setSection] = useState<Section>("wallpaper");
  const [shellState, setShellState] = useState<ShellState | null>(null);
  const [shellBusy, setShellBusy] = useState(false);
  const shellBusyRef = useRef(false);
  const shellPollGeneration = useRef(0);
  const [error, setError] = useState<string | null>(null);
  const [corners, setCorners] = useState<CornerPreference | null>(null);
  const [cornerBusy, setCornerBusy] = useState(false);
  const [cornerApplied, setCornerApplied] = useState(false);
  const [softEdge, setSoftEdge] = useState(false);
  const softEdgeQueue = useRef<Promise<void>>(Promise.resolve());
  const [wallpaper, setWallpaper] = useState<string | null>(null);
  const [externalRunning, setExternalRunning] = useState(false);
  const desktopEnabled = config?.desktop?.enabled ?? true;
  const hasOwnWallpaper = !!config?.desktop?.wallpaperPath;
  const ownWallpaper = desktopEnabled && hasOwnWallpaper && (config?.desktop?.wallpaper ?? false);
  const ownWallpaperShown = ownWallpaper && shellState !== "stopped";
  const externalVisible = externalRunning && !ownWallpaperShown;
  const [update, setUpdate] = useState<UpdateInfo | null>(null);
  const [canUpdate, setCanUpdate] = useState(false);
  const [updateHidden, setUpdateHidden] = useState(false);
  const [checking, setChecking] = useState<"idle" | "checking" | "current" | "failed">("idle");
  const [installing, setInstalling] = useState(false);
  const [installFailed, setInstallFailed] = useState(false);
  const [progress, setProgress] = useState<number | null>(null);
  const [version, setVersion] = useState("");
  const [customLogo, setCustomLogo] = useState<string | null>(null);
  const pending = useRef<Patch<Config>>({});
  const timer = useRef<number | undefined>(undefined);
  const saveQueue = useRef<Promise<void>>(Promise.resolve());
  const changeGeneration = useRef(0);
  const [search, setSearch] = useState("");
  const [searchOpen, setSearchOpen] = useState(false);
  const [searchIndex, setSearchIndex] = useState(0);
  const [jump, setJump] = useState<{ section: Section; target?: string } | null>(null);
  const searchInput = useRef<HTMLInputElement>(null);
  const searchWrap = useRef<HTMLDivElement>(null);

  const t = useMemo(
    () => textsFor(resolveLanguage(config?.general.language ?? "system", navigator.language)),
    [config?.general.language],
  );

  useEffect(() => {
    let active = true;
    let observed = false;
    let unlisten: (() => void) | undefined;
    const ready = listen<boolean>("settings-corners-shape", ({ payload }) => {
      if (!active) return;
      observed = true;
      setCornerApplied(payload);
    }).then(stop => { if (active) unlisten = stop; else stop(); }).catch(() => {});
    ready.then(getSettingsCorners).then(value => {
      if (!active) return;
      setCorners(value);
      if (!observed) setCornerApplied(value.applied);
    }).catch(() => {});
    return () => { active = false; unlisten?.(); };
  }, []);
  const changeCorners = (enabled: boolean) => {
    setCornerBusy(true);
    setSettingsCorners(enabled)
      .then(setCorners)
      .catch(error => setError(String(error)))
      .finally(() => setCornerBusy(false));
  };

  useEffect(() => {
    getAutostart().then(setAutostartState).catch(() => setAutostartState(false));
    loadWallpaperPreview().then(setWallpaper);
    getVersion().then(setVersion).catch(() => {});
  }, []);

  useEffect(() => {
    let active = true;
    let polling = false;
    const poll = async () => {
      if (document.hidden || polling || shellBusyRef.current) return;
      polling = true;
      const generation = shellPollGeneration.current;
      try {
        const [state, external] = await Promise.all([
          getShellState(), wallpaperEngineRunning().catch(() => false),
        ]);
        if (active && generation === shellPollGeneration.current) {
          setShellState(state);
          setExternalRunning(external);
        }
      } catch {
        if (active && generation === shellPollGeneration.current) setShellState(null);
      } finally {
        polling = false;
      }
    };
    void poll();
    const interval = window.setInterval(poll, 5000);
    window.addEventListener("focus", poll);
    document.addEventListener("visibilitychange", poll);
    return () => {
      active = false;
      window.clearInterval(interval);
      window.removeEventListener("focus", poll);
      document.removeEventListener("visibilitychange", poll);
    };
  }, []);

  // Back in Settings after changing the wallpaper elsewhere: show the new one
  // and the colours made from it.
  useEffect(() => {
    let stop: (() => void) | undefined;
    getCurrentWindow().onFocusChanged(({ payload: focused }) => {
      if (!focused) return;
      forgetWallpaperPreview();
      loadWallpaperPreview().then(setWallpaper);
    }).then((unlisten) => { stop = unlisten; }).catch(() => {});
    return () => stop?.();
  }, []);

  // The desktop menu, launcher and Settings share the saved configuration.
  // Refresh every section, including on return to the native Settings window.
  // Wait for local writes and discard snapshots made before a newer local edit.
  useEffect(() => {
    let active = true;
    let reading = false;
    let loaded = false;
    let stopFocus: (() => void) | undefined;
    const refresh = async () => {
      if (document.hidden || reading || Object.keys(pending.current).length) return;
      reading = true;
      const generation = changeGeneration.current;
      try {
        await saveQueue.current;
        if (!active || generation !== changeGeneration.current || Object.keys(pending.current).length) return;
        const saved = await loadConfig();
        if (!active || generation !== changeGeneration.current || Object.keys(pending.current).length) return;
        setConfigState(current => reconcileConfig(current, saved, generation, changeGeneration.current, pending.current));
        if (!loaded) setError(null);
        loaded = true;
      } catch (error) {
        // Keep the last known values during temporary read errors.
        if (active && !loaded) setError(String(error));
      } finally {
        reading = false;
      }
    };
    void refresh();
    const interval = window.setInterval(refresh, 2000);
    window.addEventListener("focus", refresh);
    document.addEventListener("visibilitychange", refresh);
    getCurrentWindow().onFocusChanged(({ payload: focused }) => {
      if (focused) void refresh();
    }).then(stop => { if (active) stopFocus = stop; else stop(); }).catch(() => {});
    return () => {
      active = false;
      window.clearInterval(interval);
      window.removeEventListener("focus", refresh);
      document.removeEventListener("visibilitychange", refresh);
      stopFocus?.();
    };
  }, []);

  // The window's own material (acrylic) is dark or light by Windows' mode:
  // it follows the shell's instead, or dark glass would look grey.
  const lightScheme = isLightPalette(palette);
  useEffect(() => {
    if (palette) getCurrentWindow().setTheme(lightScheme ? "light" : "dark").catch(() => {});
  }, [palette, lightScheme]);

  // Older settings infer the selection from the custom path.
  const logoKind = config?.bar.logoKind ?? (config?.bar.logo?.trim() ? "custom" : "mewon");
  const logoPath = logoKind === "custom" ? config?.bar.logo ?? "" : "";
  useEffect(() => {
    let alive = true;
    if (!logoPath) { setCustomLogo(null); return; }
    logoPreview(logoPath).then((uri) => { if (alive) setCustomLogo(uri); }).catch(() => { if (alive) setCustomLogo(null); });
    return () => { alive = false; };
  }, [logoPath]);

  // Existing config reconciliation also sees selections made in the quick
  // gallery even if this window stays open above another application.
  useEffect(() => {
    let alive = true;
    forgetWallpaperPreview();
    loadWallpaperPreview().then(preview => { if (alive) setWallpaper(preview); });
    return () => { alive = false; };
  }, [config?.desktop?.wallpaperPath, ownWallpaper, externalVisible]);

  // The window wears the colours the shell will use.
  const theme = config?.theme;
  useEffect(() => {
    if (!theme) return;
    let alive = true;
    schemePreview(theme, ownWallpaperShown).then((p) => { if (alive) setPalette(p); }).catch(() => {});
    return () => { alive = false; };
  }, [theme?.source, theme?.sourceColor, theme?.mode, theme?.variant, wallpaper, ownWallpaperShown, externalVisible]);

  // Liquid glass: the wallpaper bent through every pane.
  const app = useRef<HTMLDivElement>(null);
  const canvas = useRef<HTMLCanvasElement>(null);
  const lens = useRef<Lens | null>(null);
  const [lensed, setLensed] = useState(false);
  // Native blur is a fallback for a missing lens, not for a square window.
  // Keep the material stable across maximize/restore; only round the CSS
  // edge when the native controller confirms a rounded shape.
  const wantsSoftEdge = lensed && cornerApplied && !!corners?.enabled;
  useEffect(() => {
    let active = true;
    if (!lensed) setSoftEdge(false);
    softEdgeQueue.current = softEdgeQueue.current.catch(() => {}).then(async () => {
      if (!active) return;
      const applied = await setSettingsSoftCorners(lensed);
      if (active) setSoftEdge(applied);
    }).catch(() => { if (active) setSoftEdge(false); });
    return () => { active = false; };
  }, [lensed]);
  const selected = selectedMaterial(config?.theme);
  const material = effectiveMaterial(config);
  const transparency = materialTransparency(config?.theme);
  const showGlass = material !== "solid";
  const fill = materialFill(transparency);
  const strength = materialStrength(transparency);
  const liquid = material === "liquid";
  const look: Look = { surface: palette?.surface ?? "#101418", dark: !lightScheme, material, transparency };
  const latestLook = useRef(look);
  latestLook.current = look;
  useEffect(() => {
    if (!showGlass || !canvas.current || !app.current) return;
    let alive = true;
    let starting = false;
    let retry: ReturnType<typeof setTimeout> | undefined;
    const controller = new AbortController();
    const schedule = () => {
      clearTimeout(retry);
      if (alive && externalVisible && !document.hidden) retry = setTimeout(begin, 3000);
    };
    const unavailable = () => {
      if (!alive) return;
      lens.current?.stop();
      lens.current = null;
      setLensed(false);
      schedule();
    };
    async function begin() {
      if (!alive || starting || lens.current || document.hidden || !canvas.current || !app.current) return;
      starting = true;
      try {
        const made = await startLens(canvas.current, app.current, latestLook.current,
          controller.signal, unavailable, ownWallpaperShown, externalVisible);
        if (!alive) { made?.stop(); return; }
        lens.current = made;
        made?.look(latestLook.current);
        setLensed(made !== null);
        if (!made) schedule();
      } catch { schedule(); }
      finally { starting = false; }
    }
    const visible = () => {
      if (document.hidden) clearTimeout(retry);
      else void begin();
    };
    document.addEventListener("visibilitychange", visible);
    void begin();
    return () => {
      alive = false;
      clearTimeout(retry);
      document.removeEventListener("visibilitychange", visible);
      controller.abort();
      lens.current?.stop();
      lens.current = null;
      setLensed(false);
    };
  }, [showGlass, externalVisible, wallpaper, ownWallpaperShown]);
  useEffect(() => { lens.current?.look(latestLook.current); }, [look.surface, look.dark, look.material, look.transparency]);

  const checkForUpdate = useCallback(() => {
    setChecking("checking");
    checkUpdate()
      .then((info) => { setUpdate(info); setChecking(info ? "idle" : "current"); })
      .catch(() => setChecking("failed"));
  }, []);

  useEffect(() => {
    let alive = true;
    updatesAvailable().then((available) => { if (alive) setCanUpdate(available); }).catch(() => {});
    return () => { alive = false; };
  }, []);

  useEffect(() => {
    let unlisten: (() => void) | undefined;
    let alive = true;
    listen<{ downloaded: number; total: number | null }>("update-progress", (event) => {
      if (!alive) return;
      const { downloaded, total } = event.payload;
      setProgress(total ? downloaded / total : null);
    }).then((stop) => { if (alive) unlisten = stop; else stop(); }).catch(() => {});
    return () => { alive = false; unlisten?.(); };
  }, []);

  // Ctrl+K opens the settings search from anywhere.
  useEffect(() => {
    const onKey = (event: KeyboardEvent) => {
      if ((event.ctrlKey || event.metaKey) && event.key.toLowerCase() === "k") {
        event.preventDefault();
        setSearchOpen(true);
        requestAnimationFrame(() => searchInput.current?.focus());
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, []);

  // A click outside the search closes its results.
  useEffect(() => {
    if (!searchOpen) return;
    const onDown = (event: MouseEvent) => {
      if (searchWrap.current && !searchWrap.current.contains(event.target as Node)) {
        setSearchOpen(false);
        setSearch("");
      }
    };
    document.addEventListener("mousedown", onDown);
    return () => document.removeEventListener("mousedown", onDown);
  }, [searchOpen]);

  // Scroll to the setting a search result points at, once its page is up.
  useEffect(() => {
    if (!jump) return;
    const handle = window.setTimeout(() => {
      if (jump.target) {
        const target = document.getElementById(jump.target);
        if (target) {
          // Search targets inside the compact source/quick-gallery sections.
          for (let node: HTMLElement | null = target; node; node = node.parentElement) {
            if (node instanceof HTMLDetailsElement) node.open = true;
          }
          target.scrollIntoView({ behavior: "smooth", block: "center" });
          target.classList.add("search-target");
          window.setTimeout(() => target.classList.remove("search-target"), 1800);
        }
      }
      setJump(null);
    }, 60);
    return () => window.clearTimeout(handle);
  }, [jump, section]);

  /** Applies a change at once and saves it shortly after (sliders send bursts). */
  const change = useCallback((patch: Patch<Config>) => {
    ++changeGeneration.current;
    setConfigState((current) => current && merge(current, patch));
    pending.current = merge(pending.current as Config, patch) as Patch<Config>;
    window.clearTimeout(timer.current);
    timer.current = window.setTimeout(() => {
      const send = pending.current;
      const generation = changeGeneration.current;
      pending.current = {};
      saveQueue.current = saveQueue.current.then(async () => {
        try {
          const saved = await saveConfig(send);
          setConfigState(current => reconcileConfig(current, saved, generation, changeGeneration.current, pending.current));
          if (generation === changeGeneration.current) setError(null);
        } catch (e) {
          setError(t.saveError.replace("{error}", String(e)));
        }
      });
    }, 140);
  }, [t]);

  const changeShell = useCallback(async (running: boolean) => {
    if (shellBusyRef.current) return;
    shellBusyRef.current = true;
    ++shellPollGeneration.current;
    setShellBusy(true);
    try {
      window.clearTimeout(timer.current);
      const send = pending.current;
      const generation = changeGeneration.current;
      pending.current = {};
      const save = saveQueue.current.then(async () => {
        if (Object.keys(send).length) {
          const saved = await saveConfig(send);
          setConfigState(current => reconcileConfig(current, saved, generation, changeGeneration.current, pending.current));
        }
      });
      saveQueue.current = save.catch(() => {});
      await save;
      setShellState(await setShellRunning(running));
      setError(null);
    } catch (e) {
      setError(String(e));
      try { setShellState(await getShellState()); } catch { setShellState(null); }
    } finally {
      shellBusyRef.current = false;
      setShellBusy(false);
    }
  }, []);

  const jumpTo = useCallback((next: Section, target?: string) => {
    setSearchOpen(false);
    setSearch("");
    setSearchIndex(0);
    // The lifecycle action is global, not a page: leave the current page open.
    if (target === "shell-lifecycle") {
      setJump(null);
      requestAnimationFrame(() => document.getElementById("shell-lifecycle")?.focus());
      return;
    }
    setJump({ section: next, target });
    setSection(next);
  }, []);

  const reset = useCallback(() => {
    const generation = ++changeGeneration.current;
    window.clearTimeout(timer.current);
    pending.current = {};
    saveQueue.current = saveQueue.current.then(async () => {
      try {
        const defaults = await defaultConfig();
        // A patch merges: shortcuts go only if each is emptied.
        const { launcher } = await loadConfig();
        const shortcuts = Object.fromEntries(Object.keys(launcher.shortcuts ?? {}).map((id) => [id, ""]));
        const saved = await saveConfig({ ...defaults, launcher: { ...defaults.launcher, shortcuts } } as Patch<Config>);
        setConfigState(current => reconcileConfig(current, saved, generation, changeGeneration.current, pending.current));
        if (generation === changeGeneration.current) setError(null);
      } catch (e) {
        setError(String(e));
      }
    });
  }, []);

  if (!config) {
    return <div className="app loading">{error ?? "…"}</div>;
  }

  const entryNames = t.entryNames as Record<string, string>;
  const hasBarEntry = (id: string) => config.bar.entries.some((entry) => entry.id === id && entry.enabled);
  const statusEnabled = hasBarEntry("statusIcons");
  const powerEnabled = hasBarEntry("power");
  const showPowerPosition = config.session.enabled && !statusEnabled;
  const barItems = visibleBarEntries(config.bar.entries, showPowerPosition);
  const neonAvailable = config.appearance.performance !== "max";
  const neonDetails = neonAvailable && (config.appearance.neonFrame ?? true);
  const iconsAvailable = (config.desktop?.enabled ?? true) && (config.desktop?.icons ?? true);
  const statusNames = t.statusNames as Record<string, string>;
  const hotkeyLabel = (value: string) =>
    value === "super" ? t.hotkeySuper : value === "none" ? t.hotkeyNone : showShortcut(value);

  const shellStatusText = shellBusy || shellState === "busy" ? t.shellBusy : shellState === "running" ? t.shellRunning : shellState === "stopped" ? t.shellStopped : shellState === "other" ? t.shellOther : t.shellUnknown;
  const shellActionEnabled = !shellBusy && (shellState === "running" || shellState === "stopped");
  const shellActionText = shellActionEnabled ? (shellState === "running" ? t.shellStop : t.shellStart) : shellStatusText;

  // Everything the search can jump to. Keywords carry both English and
  // Spanish names so a query still finds the setting in either language.
  const searchEntries: SearchEntry[] = [
    { section: "style", label: t.colourSource, hint: t.colourSourceHint, target: "theme-colour", keywords: "theme colour color palette tema color principal" },
    { section: "style", label: t.musicPalette, hint: t.musicPaletteHint, target: "theme-colour", keywords: "music musical song theme neon color palette cancion tema dinamico portada" },
    { section: "style", label: t.mode, target: "theme-colour", keywords: "dark light system oscuro claro sistema" },
    { section: "style", label: t.systemMaterial, hint: t.systemMaterialHint, target: "liquid-glass", keywords: "liquid glass cristal liquido vidrio sólido solid material transparente barra marco panel" },
    { section: "style", label: t.transparency, available: selected !== "solid", target: "liquid-glass", keywords: "transparency opacity tint blur glass transparencia opacidad tinte desenfoque" },
    { section: "style", label: t.variant, target: "theme-colour", keywords: "variant variante esquema scheme" },
    { section: "wallpaper", label: t.wallpaperGalleryTitle, target: "wallpaper", keywords: "wallpaper background fondo pantalla imagen" },
    { section: "style", label: t.resetThemeColour, target: "theme-colour", keywords: "reset colour color restablecer tema" },
    { section: "bar", label: t.barPersistent, hint: t.barPersistentHint, target: "bar-position", keywords: "bar persistent siempre visible" },
    { section: "bar", label: t.barSide, target: "bar-position", keywords: "bar side position izquierda derecha arriba abajo" },
    { section: "bar", label: t.barCentered, target: "bar-position", keywords: "bar centered centrada" },
    { section: "bar", label: t.barFloatingDesktop, hint: t.barFloatingDesktopHint, target: "bar-position", keywords: "desktop floating rounded dock escritorio flotante redondeada circular" },
    { section: "bar", label: t.barLogo, target: "bar-logo", keywords: "logo icon imagen boton inicio start button" },
    { section: "bar", label: t.barLogoIcon, target: "bar-logo", keywords: "logo icon imagen personalizar" },
    { section: "bar", label: t.barLogoColor, target: "bar-logo", keywords: "start button color colour neon inicio color música" },
    { section: "bar", label: t.barLogoSize, target: "bar-logo", keywords: "start button size inicio tamaño" },
    { section: "bar", label: t.barEntries, target: "bar-elements", keywords: "bar items elementos iconos" },
    { section: "bar", label: t.barAppIconSize, available: hasBarEntry("workspaces"), target: "bar-app-icon-size", keywords: "app icon size tamaño iconos aplicaciones barra" },
    { section: "bar", label: t.workspaces, available: hasBarEntry("workspaces"), target: "bar-workspaces", keywords: "workspaces escritorios spaces" },
    { section: "bar", label: t.clock, target: "bar-clock", keywords: "clock reloj hora time" },
    { section: "bar", label: t.statusIcons, available: statusEnabled, target: "bar-status", keywords: "status icons estado iconos wifi bluetooth bateria" },
    { section: "bar", label: t.keyboardLanguage, available: statusEnabled, hint: t.keyboardLanguageHint, target: "bar-status", keywords: "keyboard language layout teclado idioma distribucion español ingles win espacio space" },
    { section: "bar", label: t.scroll, target: "bar-scroll", keywords: "scroll rueda barra" },
    { section: "bar", label: t.clockIcon, available: hasBarEntry("clock"), target: "bar-clock", keywords: "clock icon reloj icono" },
    { section: "bar", label: t.clockDate, available: hasBarEntry("clock"), target: "bar-clock", keywords: "clock date fecha reloj" },
    { section: "bar", label: t.clockSeconds, available: hasBarEntry("clock"), target: "bar-clock", keywords: "clock seconds segundos reloj" },
    { section: "bar", label: t.workspacesApps, available: hasBarEntry("workspaces"), target: "bar-workspaces", keywords: "workspaces apps iconos espacios" },
    { section: "bar", label: t.workspacesPerMonitor, available: hasBarEntry("workspaces"), target: "bar-workspaces", keywords: "monitor monitors pantalla screen apps" },
    { section: "bar", label: t.workspacesShowWindows, available: hasBarEntry("workspaces"), target: "bar-workspaces", keywords: "workspaces windows ventanas espacios" },
    { section: "bar", label: t.scrollWorkspaces, target: "bar-scroll", keywords: "scroll workspaces rueda espacios" },
    { section: "bar", label: t.scrollVolume, target: "bar-scroll", keywords: "scroll volume rueda volumen" },
    { section: "bar", label: t.scrollBrightness, target: "bar-scroll", keywords: "scroll brightness rueda brillo" },
    { section: "desktop", label: t.desktop, hint: t.desktopHint, target: "desktop", keywords: "desktop escritorio widgets iconos wallpaper" },
    { section: "desktop", label: t.desktopThemes, available: config.desktop?.enabled ?? true, target: "desktop-themes", keywords: "desktop themes temas escritorio" },
    { section: "panels", label: t.dashboard, hint: t.dashboardHint, target: "dashboard", keywords: "dashboard panel reloj calendario" },
    { section: "panels", label: t.dashboardSize, available: config.dashboard.enabled, target: "dashboard", keywords: "dashboard size tamano panel" },
    { section: "panels", label: t.showOnHover, available: config.dashboard.enabled, target: "dashboard", keywords: "show on hover mostrar al pasar" },
    { section: "panels", label: t.dashboardHoverDelay, available: config.dashboard.enabled && config.dashboard.showOnHover, target: "dashboard-hover-delay", keywords: "hover delay dwell retraso espera puntero" },
    { section: "panels", label: t.lyricsAnimation, available: Boolean(config.dashboard.lyrics), target: "music", keywords: "lyrics animation animacion letras" },
    { section: "panels", label: t.mediaStyle, available: config.dashboard.enabled && (config.dashboard.sections ?? ["media"]).includes("media"), target: "music", keywords: "media style estilo multimedia" },
    { section: "panels", label: t.lyricsIsland, hint: t.lyricsIslandHint, target: "music", keywords: "lyrics letras island isla" },
    { section: "panels", label: t.launcher, hint: t.launcherHint, target: "launcher", keywords: "launcher lanzador apps aplicaciones" },
    { section: "panels", label: t.galleryStyle, target: "wallpaper-gallery", keywords: "gallery style estilo galeria" },
    { section: "panels", label: t.calculator, available: config.launcher.enabled, target: "launcher", keywords: "calculator calculadora" },
    { section: "panels", label: t.smartLauncherIcons, hint: t.smartLauncherIconsHint, available: config.launcher.enabled, target: "launcher", keywords: "app icons transparent size normalize iconos tamaño inteligentes" },
    { section: "panels", label: t.galleryAnimation, target: "wallpaper-gallery", keywords: "gallery wallpaper animation galeria animacion" },
    { section: "sound", label: t.osd, hint: t.osdHint, target: "osd", keywords: "osd volume brightness volumen brillo" },
    { section: "sound", label: t.hideDelay, available: config.osd.enabled, target: "osd", keywords: "hide delay ocultar retraso" },
    { section: "sound", label: t.brightness, available: config.osd.enabled, target: "osd", keywords: "brightness brillo" },
    { section: "sound", label: t.mixer, available: config.osd.enabled, hint: t.mixerHint, target: "osd", keywords: "mixer mezclador volumen apps" },
    { section: "sound", label: t.osdSide, available: config.osd.enabled, hint: t.osdSideHint, target: "osd", keywords: "side left right lado izquierda derecha" },
    { section: "sound", label: t.osdPosition, available: config.osd.enabled, hint: t.osdPositionHint, target: "osd", keywords: "position posición borde edge arriba abajo top bottom" },
    { section: "panels", label: t.session, hint: t.sessionHint, target: "session", keywords: "session sesion power apagar control centre centro wifi bluetooth temporizador timer bloquear" },
    { section: "desktop", label: t.editDesktop, target: "desktop", keywords: "edit desktop editar escritorio" },
    { section: "desktop", label: t.iconSize, available: iconsAvailable, target: "desktop", keywords: "desktop icon size tamaño iconos escritorio" },
    { section: "desktop", label: t.folderStyle, available: iconsAvailable, target: "desktop", keywords: "themed glass folders carpetas tema cristal vidrio transparentes" },
    { section: "desktop", label: t.desktopIcons, target: "desktop", keywords: "desktop icons iconos escritorio ocultar hide show" },
    { section: "style", label: t.desktopSampleScreen, available: config.desktop?.enabled ?? true, target: "theme-colour", keywords: "sample screen colours colores pantalla" },
    { section: "wallpaper", label: t.desktopWallpaper, available: config.desktop?.enabled ?? true, target: "desktop-wallpaper", keywords: "desktop wallpaper fondo escritorio mostrar ocultar" },
    { section: "desktop", label: t.hoverEffect, available: iconsAvailable, target: "desktop", keywords: "hover effect efecto pasar raton" },
    { section: "look", label: t.settingsCorners, hint: t.settingsCornersHint, target: "settings-window-corners", keywords: "rounded corners round bordes esquinas ventana ajustes" },
    { section: "look", label: t.border, target: "border", keywords: "border frame marco borde ventana" },
    { section: "look", label: t.borderThickness, target: "border", keywords: "border thickness grosor marco" },
    { section: "look", label: t.borderRounding, target: "border", keywords: "border rounding redondeo marco" },
    { section: "look", label: t.borderSmoothing, target: "border", keywords: "border smoothing suavizado marco" },
    { section: "look", label: t.keepDuringCapture, hint: t.keepDuringCaptureHint, target: "capture-visibility", keywords: "screenshot snipping tool capture bar frame captura recortes barra marco" },
    { section: "style", label: t.scale, target: "scale", keywords: "scale escala rounding spacing padding" },
    { section: "style", label: t.scaleRounding, target: "scale", keywords: "scale rounding escala redondeo" },
    { section: "style", label: t.scaleSpacing, target: "scale", keywords: "scale spacing escala espacio" },
    { section: "style", label: t.scalePadding, target: "scale", keywords: "scale padding escala relleno" },
    { section: "style", label: t.scaleFont, target: "scale", keywords: "font size text tamano fuente" },
    { section: "look", label: t.neonFrame, hint: t.neonFrameHint, target: "neon", keywords: "neon neon frame marco neon" },
    { section: "look", label: t.neonSpeed, available: neonDetails, hint: t.neonSpeedHint, target: "neon", keywords: "neon speed rhythm ritmo onda wave" },
    { section: "look", label: t.neonWidth, available: neonDetails, hint: t.neonWidthHint, target: "neon", keywords: "neon width ancho grosor tube" },
    { section: "look", label: t.neonHeight, available: neonDetails, hint: t.neonHeightHint, target: "neon", keywords: "neon height altura reach glow brillo" },
    { section: "look", label: t.neonExpand, available: neonDetails, hint: t.neonExpandHint, target: "neon", keywords: "neon expand expansion expandir beat ritmo" },
    { section: "look", label: t.neonIntensity, available: neonDetails, hint: t.neonIntensityHint, target: "neon", keywords: "neon intensity intensidad brightness brillo" },
    { section: "style", label: t.fonts, target: "fonts", keywords: "fonts fuentes tipografia tipografía" },
    { section: "style", label: t.fontSans, target: "fonts", keywords: "font text fuente texto" },
    { section: "style", label: t.fontMono, target: "fonts", keywords: "font mono monospace fuente monoespaciada" },
    { section: "performance", label: t.performance, hint: t.performanceIntro, target: "performance-profile", keywords: "performance rendimiento speed velocidad" },
    { section: "performance", label: t.performanceMax, target: "performance-profile", keywords: "maximum max maximo rendimiento" },
    { section: "performance", label: t.performanceBalanced, target: "performance-profile", keywords: "balanced equilibrado" },
    { section: "performance", label: t.performanceVisual, target: "performance-profile", keywords: "visual visual" },
    { section: "look", label: t.animationsTitle, target: "animations", keywords: "animations animaciones animacion" },
    { section: "look", label: t.animations, target: "animations", keywords: "animation speed velocidad animacion" },
    { section: "look", label: t.startupAnimation, target: "animations", keywords: "startup inicio animacion" },
    { section: "look", label: t.shutdownAnimation, target: "animations", keywords: "exit salida despedida animacion" },
    { section: "plugins", label: t.pluginsAdd, hint: t.pluginsHint, target: "plugins-add", keywords: "plugins github repository repositorio aplicacion extension" },
    { section: "plugins", label: t.pluginsMine, target: "plugins-list", keywords: "plugins installed instalados" },
    { section: "general", label: shellActionEnabled ? shellActionText : t.shellControl, hint: t.shellControlHint, target: "shell-lifecycle", keywords: `${t.shellStart} ${t.shellStop} start stop exit iniciar salir volver abrir windows norbanner` },
    { section: "general", label: t.language, target: "general", keywords: "language idioma idiomas" },
    { section: "general", label: t.autostart, target: "general", keywords: "autostart inicio windows" },
    { section: "bar", label: t.replaceTaskbar, target: "bar-position", keywords: "taskbar barra tareas windows" },
    { section: "bar", label: t.reserveSpace, target: "bar-position", keywords: "reserve reserve space area trabajo" },
    { section: "sound", label: t.audio, target: "audio", keywords: "audio sound sonido volumen brillo" },
    { section: "sound", label: t.maxVolume, target: "audio", keywords: "volume volumen max" },
    { section: "sound", label: t.audioStep, target: "audio", keywords: "audio step paso volumen" },
    { section: "sound", label: t.brightnessStep, target: "audio", keywords: "brightness step paso brillo" },
    { section: "wallpaper", label: t.wallpaperDir, hint: t.wallpaperDirHint, target: "wallpaper-dir", keywords: "wallpaper folder carpeta fondos" },
    { section: "shortcuts", label: t.launcher, target: "shortcut-main", keywords: "hotkey shortcut atajo tecla windows super launcher lanzador" },
    { section: "shortcuts", label: t.session, target: "shortcut-main", keywords: "hotkey shortcut atajo sesion session" },
    ...Object.entries(t.commandNames as Record<string, string>).map(([id, label]) => ({
      section: "shortcuts" as Section, label, target: "shortcut-commands", keywords: `shortcut hotkey command atajo tecla comando ${id}`,
    })),
    { section: "general", label: t.updates, target: "updates", keywords: "updates update actualizaciones actualizar" },
    { section: "general", label: t.checkUpdates, target: "updates", keywords: "check updates buscar actualizaciones" },
    { section: "general", label: t.autoUpdate, target: "updates", keywords: "auto update actualizar automatico" },
    { section: "general", label: t.reset, target: "reset", keywords: "reset restore restablecer restaurar" },
    { section: "general", label: t.navAbout, target: "about", keywords: "about version github repository" },
    { section: "general", label: t.checkNow, target: "updates", keywords: "check now buscar actualizacion" },
    { section: "general", label: t.repository, target: "about", keywords: "github repository repositorio" },
    ...Object.entries(t.entryNames as Record<string, string>).filter(([id]) => id !== "power" || config.session.enabled).map(([id, label]) => ({
      section: "bar" as Section, label, target: "bar-elements", keywords: `bar item ${id}`,
    })),
    ...Object.entries(t.statusNames as Record<string, string>).filter(([id]) => statusEnabled && id !== "kbLayout").map(([id, label]) => ({
      section: "bar" as Section, label, target: "bar-status", keywords: `status ${id}`,
    })),
  ];
  const query = normalizeText(search.trim());
  const tokens = query.split(/\s+/).filter(Boolean);
  const matchScore = (entry: SearchEntry) => {
    const label = normalizeText(entry.label);
    if (label === query) return 4;
    if (label.startsWith(query)) return 3;
    if (label.includes(query)) return 2;
    return 1;
  };
  const searchResults = tokens.length === 0 ? [] : searchEntries
    .filter((entry) => entry.available !== false && tokens.every((token) => normalizeText(
      [entry.label, entry.hint ?? "", entry.keywords ?? "", sectionLabel(t, entry.section)].join(" "),
    ).includes(token)))
    .sort((a, b) => matchScore(b) - matchScore(a))
    .slice(0, 14);

  const pages: Record<Section, ReactNode> = {
    wallpaper: <>
      {desktopEnabled && <Card id="desktop-wallpaper">
        <Row label={t.desktopWallpaper} hint={hasOwnWallpaper ? t.desktopWallpaperHint : t.wallpaperEngineHint}>
          <Toggle label={t.desktopWallpaper} checked={ownWallpaper} disabled={!hasOwnWallpaper}
            onChange={(wallpaper) => change({ desktop: { wallpaper } })} />
        </Row>
      </Card>}
      <div id="wallpaper">
        <WallpaperGallery texts={t} ownWallpaper={ownWallpaper} externalVisible={externalVisible}
          desktopEnabled={desktopEnabled} selectedPath={config.desktop.wallpaperPath}
          library={<WallpaperFolderCard t={t} config={config} change={change} inline />}
          onImportFile={(path) => {
            const files = config.paths.wallpaperFiles ?? [];
            if (!files.some(file => file.toLowerCase() === path.toLowerCase())) {
              change({ paths: { wallpaperFiles: [...files, path] } });
            }
          }}
          onApplied={(preview) => {
            setWallpaper(preview);
            // The backend saves both source and activation atomically.
            void loadConfig().then(saved => setConfigState(current => current ? merge(current, {
              desktop: { wallpaper: saved.desktop.wallpaper, wallpaperPath: saved.desktop.wallpaperPath }
            }) : saved)).catch(() => {});
          }} />
      </div>
    </>,
    style: <>
      <Card id="theme-colour" title={t.colourSource}>
        <Row label={t.colourSource} hint={t.colourSourceHint} stacked>
          <Segmented label={t.colourSource} value={config.theme.source}
            options={[
              { value: "wallpaper", label: t.sourceWallpaper },
              { value: "accent", label: t.sourceAccent },
              { value: "custom", label: t.sourceCustom },
            ]}
            onChange={(source) => change({ theme: { source } })} />
        </Row>
        <SubRow open={config.desktop?.enabled ?? true} label={t.desktopSampleScreen}>
          <Toggle label={t.desktopSampleScreen} checked={config.desktop?.sampleScreen ?? false}
            onChange={(sampleScreen) => change({ desktop: { sampleScreen } })} />
        </SubRow>
        <Row label={t.musicPalette} hint={t.musicPaletteHint}>
          <Toggle label={t.musicPalette} checked={config.theme.musicPalette ?? false}
            onChange={(musicPalette) => change({ theme: { musicPalette } })} />
        </Row>
        <Row label={t.mainColours} hint={t.mainColoursHint} stacked>
          <div className="colour-choices" role="radiogroup" aria-label={t.mainColours}>
            {MAIN_COLOURS.map((colour) => {
              const chosen = config.theme.source === "custom" && config.theme.sourceColor.toLowerCase() === colour;
              return (
                <button key={colour} type="button" role="radio" aria-checked={chosen} aria-label={colour}
                  className="colour-choice" style={{ background: colour, "--c": colour } as CSSProperties}
                  onClick={() => change({ theme: { source: "custom", sourceColor: colour } })} />
              );
            })}
          </div>
        </Row>
        <SubRow open={config.theme.source === "custom"} label={t.customColour}>
          <ColourInput label={t.customColour} value={config.theme.sourceColor}
            onChange={(sourceColor) => change({ theme: { sourceColor } })} />
        </SubRow>
        <Row label={t.resetThemeColour}>
          <button type="button" className="tonal-button"
            onClick={() => void defaultConfig().then((d) => change({
              theme: { source: d.theme.source, sourceColor: d.theme.sourceColor, variant: d.theme.variant },
            }))}>{t.resetThemeColour}</button>
        </Row>
        <Row label={t.mode}>
          <Segmented label={t.mode} value={config.theme.mode}
            options={[
              { value: "dark", label: t.modeDark },
              { value: "light", label: t.modeLight },
              { value: "system", label: t.modeSystem },
            ]}
            onChange={(mode) => change({ theme: { mode } })} />
        </Row>
        <Row label={t.variant} stacked>
          <div className="chips" role="radiogroup" aria-label={t.variant}>
            {VARIANTS.map((variant, i) => (
              <button key={variant} type="button" role="radio" aria-checked={config.theme.variant === variant}
                className="chip" onClick={() => change({ theme: { variant } })}>
                {(t.variantNames as string[])[i] ?? variant}
              </button>
            ))}
          </div>
        </Row>
      </Card>
      <Card id="liquid-glass" title={t.systemMaterial}>
        <div className="material-choices">
          <VisualChoices<SystemMaterial> label={t.systemMaterial} hideLabel value={selected}
            options={[
              { value: "solid", label: t.materialSolid, preview: <span className="material-sample" data-material="solid"><i /></span> },
              { value: "glass", label: t.materialGlass, preview: <span className="material-sample" data-material="glass"><i /></span> },
              { value: "liquid", label: t.liquidGlass, preview: <span className="material-sample" data-material="liquid"><i /></span> },
            ]}
            onChange={(material) => change({ theme: { material, liquidGlass: material === "liquid" } })} />
        </div>
        <SubRow open={selected !== "solid"} label={t.transparency}>
          <Slider label={t.transparency} unit="%" min={0} max={100} value={Math.round(transparency * 100)}
            onChange={(v) => change({ theme: { materialTransparency: v / 100 } })} />
        </SubRow>
        <div className="material-hint">
          {t.systemMaterialHint}
          {config.appearance.performance === "max" ? <div>{t.performanceHint}</div>
            : selected === "liquid" ? <div>{t.materialReference}</div> : null}
        </div>
      </Card>
      <Card id="fonts" title={t.fonts}>
        <FontRow label={t.fontSans} value={config.appearance.font.family.sans}
          onChange={(sans) => change({ appearance: { font: { family: { sans } } } })} />
        <FontRow label={t.fontMono} value={config.appearance.font.family.mono}
          onChange={(mono) => change({ appearance: { font: { family: { mono } } } })} />
        <Row label={t.googleFonts} stacked>
          <GoogleFonts t={t} onUse={(sans) => change({ appearance: { font: { family: { sans } } } })} />
        </Row>
      </Card>
      <Card id="scale" title={t.scale}>
        {([
          ["rounding", t.scaleRounding],
          ["spacing", t.scaleSpacing],
          ["padding", t.scalePadding],
        ] as const).map(([key, label]) => (
          <Row key={key} label={label}>
            <Slider label={label} unit="%" min={50} max={200} value={Math.round(config.appearance[key].scale * 100)}
              onChange={(v) => change({ appearance: { [key]: { scale: v / 100 } } })} />
          </Row>
        ))}
        <Row label={t.scaleFont}>
          <Slider label={t.scaleFont} unit="%" min={75} max={175} value={Math.round(config.appearance.font.size.scale * 100)}
            onChange={(v) => change({ appearance: { font: { size: { scale: v / 100 } } } })} />
        </Row>
      </Card>
    </>,
    look: <>
      <Card id="settings-window-corners">
        <Row label={t.settingsCorners} hint={corners?.systemManaged ? t.settingsCornersNative : t.settingsCornersHint}>
          <Toggle label={t.settingsCorners} checked={corners?.enabled ?? false}
            disabled={!corners || cornerBusy || corners.systemManaged} onChange={changeCorners} />
        </Row>
      </Card>
      <Card id="border" title={t.border}>
        <Row label={t.borderThickness}>
          <Slider label={t.borderThickness} unit="px" min={0} max={40} value={config.border.thickness}
            onChange={(thickness) => change({ border: { thickness } })} />
        </Row>
        <Row label={t.borderRounding}>
          <Slider label={t.borderRounding} min={0} max={60} value={config.border.rounding}
            onChange={(rounding) => change({ border: { rounding } })} />
        </Row>
        <Row label={t.borderSmoothing} hint={t.borderSmoothingHint}>
          <Slider label={t.borderSmoothing} min={0} max={60} value={config.border.smoothing}
            onChange={(smoothing) => change({ border: { smoothing } })} />
        </Row>
        <Row id="capture-visibility" label={t.keepDuringCapture} hint={t.keepDuringCaptureHint}>
          <Toggle label={t.keepDuringCapture} checked={config.border.keepDuringCapture ?? true}
            onChange={(keepDuringCapture) => change({ border: { keepDuringCapture } })} />
        </Row>
      </Card>
      <Card id="neon" title={t.neonFrame}>
        <Row id="neon-toggle" label={t.enabled} hint={neonAvailable ? t.neonFrameHint : t.performanceHint}>
          <Toggle label={t.neonFrame} checked={neonDetails} disabled={!neonAvailable}
            onChange={(neonFrame) => change({ appearance: { neonFrame } })} />
        </Row>
        {neonDetails ? <>
          <Row id="neon-speed" label={t.neonSpeed} hint={t.neonSpeedHint}>
            <Slider label={t.neonSpeed} min={25} max={400} value={Math.round((config.appearance.neonSpeed ?? 1) * 100)}
              format={(v) => `${(v / 100).toFixed(2)}×`}
              onChange={(v) => change({ appearance: { neonSpeed: v / 100 } })} />
          </Row>
          <Row id="neon-width" label={t.neonWidth} hint={t.neonWidthHint}>
            <Slider label={t.neonWidth} unit="%" min={25} max={400} value={Math.round((config.appearance.neonWidth ?? 1) * 100)}
              onChange={(v) => change({ appearance: { neonWidth: v / 100 } })} />
          </Row>
          <Row id="neon-height" label={t.neonHeight} hint={t.neonHeightHint}>
            <Slider label={t.neonHeight} unit="%" min={25} max={400} value={Math.round((config.appearance.neonHeight ?? 1) * 100)}
              onChange={(v) => change({ appearance: { neonHeight: v / 100 } })} />
          </Row>
          <Row id="neon-expand" label={t.neonExpand} hint={t.neonExpandHint}>
            <Slider label={t.neonExpand} unit="%" min={0} max={300} value={Math.round((config.appearance.neonExpand ?? 1) * 100)}
              onChange={(v) => change({ appearance: { neonExpand: v / 100 } })} />
          </Row>
          <Row id="neon-intensity" label={t.neonIntensity} hint={t.neonIntensityHint}>
            <Slider label={t.neonIntensity} unit="%" min={20} max={200} value={Math.round((config.appearance.neonIntensity ?? 1) * 100)}
              onChange={(v) => change({ appearance: { neonIntensity: v / 100 } })} />
          </Row>
        </> : null}
      </Card>
      <Card id="animations" title={t.animationsTitle} hint={t.animationsHint}>
        <Row label={t.animations}>
          <Slider label={t.animations} min={0} max={300} value={Math.round(config.appearance.animScale * 100)}
            format={(v) => (v === 0 ? "—" : `${(v / 100).toFixed(1)}×`)}
            onChange={(v) => change({ appearance: { animScale: v / 100 } })} />
        </Row>
        <Row label={t.startupAnimation} hint={t.startupAnimationHint}>
          <Toggle label={t.startupAnimation} checked={config.appearance.mascotStartupAnimation ?? true}
            onChange={(mascotStartupAnimation) => change({ appearance: { mascotStartupAnimation } })} />
        </Row>
        <Row label={t.shutdownAnimation} hint={t.shutdownAnimationHint}>
          <Toggle label={t.shutdownAnimation} checked={config.appearance.mascotExitAnimation ?? true}
            onChange={(mascotExitAnimation) => change({ appearance: { mascotExitAnimation } })} />
        </Row>
      </Card>
    </>,
    desktop: <>
      <Card id="desktop" title={t.desktop}>
        <Row label={t.enabled} hint={t.desktopHint}>
          <Toggle label={t.desktop} checked={config.desktop?.enabled ?? true}
            onChange={(enabled) => change({ desktop: { enabled } })} />
        </Row>
        <SubRow open={config.desktop?.enabled ?? true} label={t.desktopIcons}>
          <Toggle label={t.desktopIcons} checked={config.desktop?.icons ?? true}
            onChange={(icons) => change({ desktop: { icons } })} />
        </SubRow>
        <SubRow open={iconsAvailable} label={t.iconSize} hint={t.iconSizeHint}>
          <Select<DesktopIconSize> label={t.iconSize}
            value={config.desktop?.iconSize ?? "medium"}
            options={DESKTOP_ICON_SIZES.map((value) => ({
              value,
              label: value === "small" ? t.iconSizeSmall
                : value === "large" ? t.iconSizeLarge
                  : value === "custom" ? t.iconSizeCustom : t.iconSizeMedium,
            }))}
            onChange={(iconSize) => change({ desktop: { iconSize } })} />
        </SubRow>
        <SubRow open={iconsAvailable && config.desktop?.iconSize === "custom"}
          label={t.iconSizeCustom}>
          <Slider label={t.iconSizeCustom} min={16} max={64}
            value={config.desktop?.customIconSize ?? 46}
            onChange={(customIconSize) => change({ desktop: { customIconSize } })} />
        </SubRow>
        <SubRow open={config.desktop?.enabled ?? true} label={t.editDesktop}>
          <button type="button" className="tonal-button" onClick={() => void editDesktop()}>{t.editDesktop}</button>
        </SubRow>
        <SubRow open={iconsAvailable} label={t.folderStyle}>
          <Segmented<"glass" | "theme" | "windows"> label={t.folderStyle}
            value={!(config.desktop?.themedFolders ?? true) ? "windows" : config.desktop?.glassFolders ?? true ? "glass" : "theme"}
            options={[
              { value: "glass", label: t.folderGlass },
              { value: "theme", label: t.folderTheme },
              { value: "windows", label: t.folderWindows },
            ]}
            onChange={(style) => change({ desktop: { themedFolders: style !== "windows", glassFolders: style === "glass" } })} />
        </SubRow>
        <SubRow open={iconsAvailable} label={t.hoverEffect}>
          <Select label={t.hoverEffect} value={config.desktop?.hoverEffect ?? "lift"}
            options={HOVER_EFFECTS.map((value) => ({ value, label: hoverLabel(t, value) }))}
            onChange={(hoverEffect) => change({ desktop: { hoverEffect } })} />
        </SubRow>
      </Card>
      {(config.desktop?.enabled ?? true) && (
        <Card id="desktop-themes" title={t.desktopThemes}>
          <Row label={t.desktopThemes} hint={t.desktopThemesHint} stacked>
            <DesktopThemes t={t} config={config} change={change} />
          </Row>
        </Card>
      )}
    </>,
    bar: <>
      <Card id="bar-position">
        <Row label={t.barPersistent} hint={t.barPersistentHint}>
          <Toggle label={t.barPersistent} checked={config.bar.persistent}
            onChange={(persistent) => change({ bar: barVisibility(persistent) })} />
        </Row>
        <Row label={t.barSide}>
          <Segmented label={t.barSide} value={config.bar.side}
            options={[
              { value: "left", label: t.barSideLeft },
              { value: "right", label: t.barSideRight },
              { value: "top", label: t.barSideTop },
              { value: "bottom", label: t.barSideBottom },
            ]}
            onChange={(side) => change({ bar: { side } })} />
        </Row>
        <Row label={t.barCentered} hint={t.barCenteredHint}>
          <Toggle label={t.barCentered} checked={config.bar.centered ?? false}
            onChange={(centered) => change({ bar: { centered } })} />
        </Row>
        <Row label={t.barFloatingDesktop} hint={t.barFloatingDesktopHint}>
          <Toggle label={t.barFloatingDesktop} checked={config.bar.floatingDesktop ?? false}
            onChange={(floatingDesktop) => change({ bar: { floatingDesktop } })} />
        </Row>
        <Row label={t.replaceTaskbar} hint={t.replaceTaskbarHint}>
          <Toggle label={t.replaceTaskbar} checked={config.general.replaceTaskbar}
            onChange={(replaceTaskbar) => change({ general: { replaceTaskbar } })} />
        </Row>
        <Row label={t.reserveSpace} hint={t.reserveSpaceHint}>
          <Toggle label={t.reserveSpace} checked={config.general.reserveSpace}
            onChange={(reserveSpace) => change({ general: { reserveSpace } })} />
        </Row>
      </Card>
      <Card id="bar-logo" title={t.barLogo}>
        <Row label={t.barLogoIcon} stacked>
          <Segmented<"mewon" | "windows" | "custom"> label={t.barLogoIcon} value={logoKind}
            options={[
              { value: "mewon", label: "Mewon's" },
              { value: "windows", label: "Windows" },
              { value: "custom", label: t.logoCustom },
            ]}
            onChange={(logoKind) => {
              if (logoKind === "custom" && !config.bar.logo.trim()) {
                pickLogo(t.logoImages).then((path) => {
                  if (path) change({ bar: { logo: path, logoKind: "custom" } });
                }).catch(() => {});
              } else {
                change({ bar: { logoKind } });
              }
            }} />
        </Row>
        <Row label={t.barLogoSize}>
          <Segmented label={t.barLogoSize} value={config.bar.logoSize ?? "medium"}
            options={[
              { value: "small", label: t.barLogoSizeSmall },
              { value: "medium", label: t.barLogoSizeMedium },
              { value: "large", label: t.barLogoSizeLarge },
            ]}
            onChange={(logoSize) => change({ bar: { logoSize } })} />
        </Row>
        <Row label={t.barLogoColor} hint={t.barLogoColorHint} stacked>
          <Segmented label={t.barLogoColor} value={config.bar.logoColorMode ?? "adaptive"}
            options={[
              { value: "adaptive", label: t.barLogoColorAdaptive },
              { value: "white", label: t.barLogoColorWhite },
              { value: "custom", label: t.barLogoColorCustom },
              { value: "original", label: t.barLogoColorOriginal },
            ]}
            onChange={(logoColorMode) => change({ bar: { logoColorMode } })} />
        </Row>
        <SubRow open={config.bar.logoColorMode === "custom"} label={t.barLogoColorCustom}>
          <ColourInput label={t.barLogoColorCustom} value={config.bar.logoColor ?? "#ffffff"}
            onChange={(logoColor) => change({ bar: { logoColor } })} />
        </SubRow>
        <div className="logo-picker">
          <img className={logoKind === "custom" && customLogo ? "logo-preview" : "logo-preview brand-logo"}
            src={logoKind === "windows" ? windowsLogo : logoKind === "custom" ? customLogo ?? mewonLogo : mewonLogo} alt="" />
          <div className="logo-text">
            <span className="row-label">{logoKind === "windows" ? "Windows" : logoKind === "custom" ? t.logoCustom : t.logoDefault}</span>
            <span className={logoPath ? "row-hint logo-path" : "row-hint"} title={logoPath || undefined}>{logoPath || t.barLogoHint}</span>
          </div>
          <div className="logo-actions">
            <button type="button" className="tonal-button"
              onClick={() => { pickLogo(t.logoImages).then((path) => { if (path) change({ bar: { logo: path, logoKind: "custom" } }); }).catch(() => {}); }}>
              {t.logoChoose}
            </button>
          </div>
        </div>
      </Card>
      <Card id="bar-elements" title={t.barEntries}>
        <Row label={t.barDistribution}>
          <Segmented<"compact" | "balanced" | "custom"> label={t.barDistribution}
            value={config.bar.distribution ?? "balanced"}
            options={[
              { value: "compact", label: t.barCompact },
              { value: "balanced", label: t.barBalanced },
              { value: "custom", label: t.barCustom },
            ]}
            onChange={(distribution) => change({ bar: { distribution } })} />
        </Row>
        <SubRow open={config.bar.distribution === "custom"} label={t.barSpacing}>
          <Slider label={t.barSpacing} value={config.bar.customSpacing ?? 10} min={4} max={100}
            format={(v) => `${Math.round((v - 4) / 96 * 100)} %`}
            onChange={(customSpacing) => change({ bar: { customSpacing } })} />
        </SubRow>
        {hasBarEntry("workspaces") && <Row id="bar-app-icon-size" label={t.barAppIconSize}>
            <Segmented<"small" | "medium" | "large"> label={t.barAppIconSize}
              value={config.bar.appIconSize ?? "medium"}
              options={[
                { value: "small", label: t.barLogoSizeSmall },
                { value: "medium", label: t.barLogoSizeMedium },
                { value: "large", label: t.barLogoSizeLarge },
              ]}
              onChange={(appIconSize) => change({ bar: { appIconSize } })} />
        </Row>}
        <ListEditor items={barItems} names={entryNames} upLabel={t.moveUp} downLabel={t.moveDown}
          dragLabel={t.dragToReorder} addSpacerLabel={t.addBarSpacer} removeSpacerLabel={t.removeBarSpacer}
          resetLabel={t.resetBarOrder} onReset={() => change({ bar: { entries: restoreEntryOrder(config.bar.entries,
            ["logo","workspaces","spacer","activeWindow","spacer","music","tray","weather","clock","statusIcons","power"].map(id => ({ id, enabled: false }))) } })}
          onChange={(entries) => change({ bar: { entries: mergeVisibleBarEntries(config.bar.entries, entries, showPowerPosition) } })} />
        {config.session.enabled && statusEnabled ? (
          <Row label={entryNames.power} hint={t.groupedControlCentre}>
            <Toggle label={entryNames.power} checked={powerEnabled}
              onChange={(enabled) => change({ bar: {
                entries: config.bar.entries.map((entry) => entry.id === "power" ? { ...entry, enabled } : entry),
              } })} />
          </Row>
        ) : null}
      </Card>
      {statusEnabled ? <Card id="bar-status" title={t.statusIcons} hint={t.keyboardLanguageHint}>
        <ListEditor items={config.bar.statusIcons} names={statusNames} upLabel={t.moveUp} downLabel={t.moveDown} dragLabel={t.dragToReorder}
          resetLabel={t.resetBarOrder} onReset={() => change({ bar: { statusIcons: restoreEntryOrder(config.bar.statusIcons,
            ["lockStatus","audio","microphone","kbLayout","network","bluetooth","battery"].map(id => ({ id, enabled: false }))) } })}
          onChange={(statusIcons) => change({ bar: { statusIcons } })} />
      </Card> : null}
      {hasBarEntry("workspaces") ? <Card id="bar-workspaces" title={t.workspaces}>
        <Row label={t.workspacesShowWindows}>
          <Toggle label={t.workspacesShowWindows} checked={config.bar.workspaces.showWindows}
            onChange={(showWindows) => change({ bar: { workspaces: { showWindows } } })} />
        </Row>
        <SubRow open={config.bar.workspaces.showWindows} label={t.workspacesApps}>
          <Stepper label={t.workspacesApps} min={1} max={20} value={config.bar.workspaces.maxWindowIcons}
            onChange={(maxWindowIcons) => change({ bar: { workspaces: { maxWindowIcons } } })} />
        </SubRow>
        <SubRow open={config.bar.workspaces.showWindows} label={t.workspacesPerMonitor}>
          <Toggle label={t.workspacesPerMonitor} checked={config.bar.workspaces.perMonitor}
            onChange={(perMonitor) => change({ bar: { workspaces: { perMonitor } } })} />
        </SubRow>
      </Card> : null}
      <Card id="bar-clock" title={t.clock}>
        <SubRow open={hasBarEntry("clock")} label={t.clockIcon}>
          <Toggle label={t.clockIcon} checked={config.bar.clock.showIcon}
            onChange={(showIcon) => change({ bar: { clock: { showIcon } } })} />
        </SubRow>
        <SubRow open={hasBarEntry("clock")} label={t.clockDate}>
          <Toggle label={t.clockDate} checked={config.bar.clock.showDate}
            onChange={(showDate) => change({ bar: { clock: { showDate } } })} />
        </SubRow>
        <SubRow open={hasBarEntry("clock")} label={t.clockSeconds}>
          <Toggle label={t.clockSeconds} checked={config.bar.clock.showSeconds}
            onChange={(showSeconds) => change({ bar: { clock: { showSeconds } } })} />
        </SubRow>
        <Row label={t.clock12}>
          <Toggle label={t.clock12} checked={config.services.useTwelveHourClock}
            onChange={(useTwelveHourClock) => change({ services: { useTwelveHourClock } })} />
        </Row>
      </Card>
      <Card id="bar-scroll" title={t.scroll}>
        <Row label={t.scrollWorkspaces}>
          <Toggle label={t.scrollWorkspaces} checked={config.bar.scrollActions.workspaces}
            onChange={(workspaces) => change({ bar: { scrollActions: { workspaces } } })} />
        </Row>
        <Row label={t.scrollVolume}>
          <Toggle label={t.scrollVolume} checked={config.bar.scrollActions.volume}
            onChange={(volume) => change({ bar: { scrollActions: { volume } } })} />
        </Row>
        <Row label={t.scrollBrightness}>
          <Toggle label={t.scrollBrightness} checked={config.bar.scrollActions.brightness}
            onChange={(brightness) => change({ bar: { scrollActions: { brightness } } })} />
        </Row>
      </Card>
    </>,
    panels: <>
      <details id="wallpaper-gallery" className="wallpaper-quick-options">
        <summary>{t.wallpaperQuickGallery}</summary>
      <Card>
        <Row label={t.galleryStyle}>
          <Segmented label={t.galleryStyle} value={config.launcher.galleryStyle}
            options={[
              { value: "cinematic", label: t.galleryCinematic },
              { value: "minimal", label: t.galleryMinimal },
              { value: "neon", label: t.galleryNeon },
            ]}
            onChange={(galleryStyle) => change({ launcher: { galleryStyle: galleryStyle as "cinematic" | "minimal" | "neon" } })} />
        </Row>
        <Row label={t.galleryAnimation}>
          <Toggle label={t.galleryAnimation} checked={config.launcher.galleryAnimation}
            onChange={(galleryAnimation) => change({ launcher: { galleryAnimation } })} />
        </Row>
      </Card>
      </details>
      <Card id="launcher" title={t.launcher}>
        <Row label={t.enabled} hint={t.launcherHint}>
          <Toggle label={t.launcher} checked={config.launcher.enabled}
            onChange={(enabled) => change({ launcher: { enabled } })} />
        </Row>
        <SubRow open={config.launcher.enabled} label={t.side}>
          <Segmented label={t.side} value={config.launcher.side}
            options={[
              { value: "bottom", label: t.barSideBottom },
              { value: "top", label: t.barSideTop },
              { value: "left", label: t.barSideLeft },
              { value: "right", label: t.barSideRight },
            ]}
            onChange={(side) => change({ launcher: { side } })} />
        </SubRow>
        <SubRow open={config.launcher.enabled} label={t.smartLauncherIcons} hint={t.smartLauncherIconsHint}>
          <Toggle label={t.smartLauncherIcons} checked={config.launcher.smartIcons ?? false}
            onChange={(smartIcons) => change({ launcher: { smartIcons } })} />
        </SubRow>
        <SubRow open={config.launcher.enabled} label={t.calculator}>
          <Toggle label={t.calculator} checked={config.launcher.enableCalculator}
            onChange={(enableCalculator) => change({ launcher: { enableCalculator } })} />
        </SubRow>
      </Card>
      <Card id="session" title={t.session}>
        <Row label={t.enabled} hint={t.sessionHint}>
          <Toggle label={t.session} checked={config.session.enabled}
            onChange={(enabled) => change({ session: { enabled } })} />
        </Row>
      </Card>
      <Card id="dashboard" title={t.dashboard}>
        <Row label={t.enabled} hint={t.dashboardHint}>
          <Toggle label={t.dashboard} checked={config.dashboard.enabled}
            onChange={(enabled) => change({ dashboard: { enabled } })} />
        </Row>
        <SubRow open={config.dashboard.enabled} label={t.dashboardSections} stacked>
          <div className="dashboard-sections">
            {([
              ["dashboard", t.dashboardOverview], ["media", t.dashboardMedia], ["performance", t.dashboardPerformance],
              ["weather", t.dashboardWeather], ["workspaces", t.dashboardWorkspaces], ["terminal", t.dashboardTerminal],
            ] as const).map(([id, label]) => {
              const enabledSections = config.dashboard.sections ?? ["dashboard", "media", "performance", "weather", "workspaces"];
              const enabled = enabledSections.includes(id);
              return <Row key={id} label={label}>
                <Toggle label={label} checked={enabled}
                  disabled={enabled && enabledSections.length <= 1}
                  onChange={(next) => change({ dashboard: { sections: next
                    ? [...enabledSections, id]
                    : enabledSections.filter((section) => section !== id) } })} />
              </Row>;
            })}
          </div>
        </SubRow>
        <SubRow open={config.dashboard.enabled} label={t.showOnHover}>
          <Toggle label={t.showOnHover} checked={config.dashboard.showOnHover}
            onChange={(showOnHover) => change({ dashboard: { showOnHover } })} />
        </SubRow>
        <SubRow id="dashboard-hover-delay" open={config.dashboard.enabled && config.dashboard.showOnHover} label={t.dashboardHoverDelay}>
          <Slider label={t.dashboardHoverDelay} unit="ms" min={0} max={2000} step={50}
            value={config.dashboard.hoverDelayMs ?? 400}
            onChange={(hoverDelayMs) => change({ dashboard: { hoverDelayMs } })} />
        </SubRow>
        <SubRow open={config.dashboard.enabled} label={t.dashboardSize}>
          <Slider label={t.dashboardSize} unit="%" min={70} max={150}
            value={Math.round((config.dashboard.scale ?? 1) * 100)}
            onChange={(v) => change({ dashboard: { scale: v / 100 } })} />
        </SubRow>
        <SubRow open={config.dashboard.enabled} label={t.side}>
          <Segmented label={t.side} value={config.dashboard.side}
            options={[
              { value: "top", label: t.barSideTop },
              { value: "bottom", label: t.barSideBottom },
              { value: "left", label: t.barSideLeft },
              { value: "right", label: t.barSideRight },
            ]}
            onChange={(side) => change({ dashboard: { side } })} />
        </SubRow>
        <SubRow open={config.dashboard.enabled && (config.dashboard.sections ?? ["performance"]).includes("performance")} label={t.performanceLayout} hint={t.performanceLayoutHint}>
          <Select label={t.performanceLayout} value={config.dashboard.performanceStyle ?? "rings"}
            options={[
              { value: "rings", label: t.performanceOrbit },
              { value: "tiles", label: t.performanceTiles },
              { value: "caelestia", label: t.performanceCaelestia },
            ]}
            onChange={(performanceStyle) => change({ dashboard: { performanceStyle: performanceStyle as "rings" | "tiles" | "caelestia" } })} />
        </SubRow>
      </Card>
      <Card id="music" title={t.musicTitle}>
        <Row label={t.lyricsIsland} hint={t.lyricsIslandHint}>
          <Toggle label={t.lyricsIsland} checked={config.dashboard.lyrics ?? false}
            onChange={(lyrics) => change({ dashboard: { lyrics } })} />
        </Row>
        <SubRow open={config.dashboard.lyrics ?? false} label={t.lyricsAnimation}>
          <Select label={t.lyricsAnimation} value={config.dashboard.lyricsAnimation ?? "sweep"}
            options={LYRICS_ANIMATIONS.map((value) => ({ value, label: lyricsAnimationLabel(t, value) }))}
            onChange={(lyricsAnimation) => change({ dashboard: { lyricsAnimation } })} />
        </SubRow>
        <SubRow open={config.dashboard.enabled && (config.dashboard.sections ?? ["media"]).includes("media")} label={t.mediaStyle}>
          <Select label={t.mediaStyle} value={config.dashboard.mediaStyle ?? "front"}
            options={[
              { value: "front", label: t.mediaFront },
              { value: "classic", label: t.mediaClassic },
            ]}
            onChange={(mediaStyle) => change({ dashboard: { mediaStyle: mediaStyle as "front" | "classic" } })} />
        </SubRow>
      </Card>
    </>,
    sound: <>
      <Card id="osd" title={t.osd}>
        <Row label={t.enabled} hint={t.osdHint}>
          <Toggle label={t.osd} checked={config.osd.enabled}
            onChange={(enabled) => change({ osd: { enabled } })} />
        </Row>
        <SubRow open={config.osd.enabled} label={t.hideDelay}>
          <Stepper label={t.hideDelay} min={500} max={8000} step={500} value={config.osd.hideDelay}
            format={(v) => `${(v / 1000).toFixed(1)} s`} onChange={(hideDelay) => change({ osd: { hideDelay } })} />
        </SubRow>
        <SubRow open={config.osd.enabled} label={t.brightness}>
          <Toggle label={t.brightness} checked={config.osd.enableBrightness}
            onChange={(enableBrightness) => change({ osd: { enableBrightness } })} />
        </SubRow>
        <SubRow open={config.osd.enabled} label={t.mixer} hint={t.mixerHint}>
          <Toggle label={t.mixer} checked={config.osd.enableMixer ?? true}
            onChange={(enableMixer) => change({ osd: { enableMixer } })} />
        </SubRow>
        <SubRow open={config.osd.enabled} label={t.osdSide} hint={t.osdSideHint}>
          <Segmented<"auto" | "left" | "right"> label={t.osdSide} value={config.osd.side ?? "auto"}
            options={[
              { value: "auto", label: t.osdAuto },
              { value: "left", label: t.osdLeft },
              { value: "right", label: t.osdRight },
            ]}
            onChange={(side) => change({ osd: { side } })} />
        </SubRow>
        <SubRow open={config.osd.enabled} label={t.osdPosition} hint={t.osdPositionHint}>
          <Segmented<"top" | "center" | "bottom"> label={t.osdPosition} value={config.osd.position ?? "center"}
            options={[
              { value: "top", label: t.osdTop },
              { value: "center", label: t.osdCenter },
              { value: "bottom", label: t.osdBottom },
            ]}
            onChange={(position) => change({ osd: { position } })} />
        </SubRow>
      </Card>
      <Card id="audio" title={t.audio}>
        <Row label={t.maxVolume}>
          <Slider label={t.maxVolume} unit="%" min={10} max={100} value={Math.round(config.services.maxVolume * 100)}
            onChange={(v) => change({ services: { maxVolume: v / 100 } })} />
        </Row>
        <Row label={t.audioStep}>
          <Stepper label={t.audioStep} min={1} max={20} value={Math.round(config.services.audioIncrement * 100)}
            format={(v) => `${v} %`} onChange={(v) => change({ services: { audioIncrement: v / 100 } })} />
        </Row>
        <Row label={t.brightnessStep}>
          <Stepper label={t.brightnessStep} min={1} max={25} value={Math.round(config.services.brightnessIncrement * 100)}
            format={(v) => `${v} %`} onChange={(v) => change({ services: { brightnessIncrement: v / 100 } })} />
        </Row>
      </Card>
    </>,
    shortcuts: <>
      <Card id="shortcut-main" title={t.navShortcuts}>
        <Row label={t.launcher}>
          <Select label={t.launcher} value={config.launcher.hotkey}
            options={withCurrent(HOTKEYS, config.launcher.hotkey).map((value) => ({ value, label: hotkeyLabel(value) }))}
            onChange={(hotkey) => change({ launcher: { hotkey } })} />
        </Row>
        <Row label={t.session}>
          <Select label={t.session} value={config.session.hotkey}
            options={withCurrent(["ctrl+alt+end", "ctrl+alt+home", "none"], config.session.hotkey).map((value) => ({ value, label: hotkeyLabel(value) }))}
            onChange={(hotkey) => change({ session: { hotkey } })} />
        </Row>
      </Card>
      <CommandShortcuts t={t} config={config} change={change} />
    </>,
    performance: <>
      <Card id="performance-profile" title={t.performance} hint={t.performanceIntro}>
        <div className="performance-choices">
          <VisualChoices label={t.performance} hideLabel value={config.appearance.performance ?? "balanced"}
            columns={3}
            options={[
              { value: "max", label: t.performanceMax, preview: <Glyph name="bolt" size={22} /> },
              { value: "balanced", label: t.performanceBalanced, preview: <Glyph name="balance" size={22} /> },
              { value: "visual", label: t.performanceVisual, preview: <Glyph name="sparkles" size={22} /> },
            ]}
            onChange={(performance) => change({ appearance: { performance } })} />
          <p className="card-note">{t.performanceHint}</p>
        </div>
      </Card>
    </>,
    general: <>
      <Card id="general">
        <Row label={t.language}>
          <Select label={t.language} value={config.general.language}
            options={[{ value: "system", label: t.languageSystem }, ...LANGUAGE_OPTIONS]}
            onChange={(language) => change({ general: { language } })} />
        </Row>
        <Row label={t.autostart} hint={t.experimentalManaged}>
          <Toggle label={t.autostart} checked={autostart} disabled
            onChange={(enabled) => {
              setAutostartState(enabled);
              setAutostart(enabled).catch((e) => { setAutostartState(!enabled); setError(String(e)); });
            }} />
        </Row>
      </Card>
      <Card id="updates" title={t.updates}>
        <Row label={t.checkUpdates} hint={canUpdate ? undefined : t.experimentalManaged}>
          <Toggle label={t.checkUpdates} checked={config.general.checkUpdates} disabled={!canUpdate}
            onChange={(checkUpdates) => change({ general: { checkUpdates } })} />
        </Row>
        <SubRow open={config.general.checkUpdates} label={t.autoUpdate}>
          <Toggle label={t.autoUpdate} checked={config.general.autoUpdate} disabled={!canUpdate}
            onChange={(autoUpdate) => change({ general: { autoUpdate } })} />
        </SubRow>
        <Row label={t.checkNow} hint={checking === "checking" ? t.checking : checking === "current" ? t.upToDate : checking === "failed" ? t.checkFailed : canUpdate ? undefined : t.experimentalManaged}>
          <button type="button" className="tonal-button" disabled={!canUpdate || checking === "checking" || installing} onClick={checkForUpdate}>{t.checkNow}</button>
        </Row>
      </Card>
      <Card id="about" title={t.navAbout}>
        <div className="about">
          <img className="about-logo" src={mewonLogo} alt="" />
          <div>
            <h2 className="about-title">Mewon's</h2>
            <p className="about-body">{t.aboutBody}</p>
            <p className="about-version">{t.version} {version}</p>
            <p className="about-body">Norbanner · Caelestia · Muelle</p>
          </div>
        </div>
        <Row label={t.repository}>
          <button type="button" className="tonal-button" onClick={() => void openRepository()}>GitHub</button>
        </Row>
      </Card>
      <div id="reset" className="danger-zone">
        <button type="button" className="text-button" onClick={reset}>{t.reset}</button>
      </div>
    </>,
    plugins: <Plugins t={t} />,
  };

  return (
    <div className="app" ref={app} style={{ ...paletteStyle(palette),
      "--fallback-opacity": `${settingsFallbackOpacity(material, transparency)}%`,
      "--material-root": `${Math.round((fill + (1 - fill) * (liquid ? 0.20 : 0.45) * strength) * 100)}%`,
      "--material-pane": `${Math.round((fill + (1 - fill) * (liquid ? 0.10 : 0.22) * strength) * 100)}%`,
    } as CSSProperties} data-mode={config.theme.mode}
      data-scheme={isLightPalette(palette) ? "light" : "dark"}
      data-external-wallpaper={externalVisible || undefined} data-material={material} data-glass={liquid ? "liquid" : undefined} data-lens={(showGlass && lensed) || undefined}
      data-soft-corners={(wantsSoftEdge && softEdge) || undefined}>
      {showGlass ? <canvas key={wallpaper} ref={canvas} className="lens" aria-hidden="true" /> : null}
      <nav className="nav" data-tauri-drag-region>
        <div className="nav-header" data-tauri-drag-region>
          <img className="nav-logo" src={mewonLogo} alt="" />
          <span className="nav-titles" data-tauri-drag-region>
            <span className="nav-title">{t.title}</span>
          </span>
        </div>
        <div className="nav-links">
          {SECTIONS.map((id) => (
            <button key={id} type="button" className="nav-item" aria-current={section === id ? "page" : undefined}
              aria-label={sectionLabel(t, id)} title={sectionLabel(t, id)}
              onClick={() => { setSection(id); setSearchOpen(false); setSearch(""); setJump(null); }}>
              <NavIcon section={id} />
              <span>{sectionLabel(t, id)}</span>
            </button>
          ))}
        </div>
        <button id="shell-lifecycle" type="button" className="tonal-button nav-action"
          aria-label={shellActionText} aria-busy={shellBusy || shellState === "busy"}
          title={`${shellActionText} · ${shellStatusText}\n${t.shellControlHint}`}
          disabled={!shellActionEnabled} onClick={() => void changeShell(shellState === "stopped")}>
          <Glyph name="power" size={17} />
          <span>{shellActionText}</span>
        </button>
      </nav>
      <main className="content">
        <header className="content-header" data-tauri-drag-region>
          <div className="header-title" data-tauri-drag-region>
            <h1 data-tauri-drag-region title={sectionLabel(t, section)}>{sectionLabel(t, section)}</h1>
          </div>
          <div className="header-search" ref={searchWrap}>
            <div className={searchOpen ? "search-box is-open" : "search-box"}>
              <Glyph name="search" size={17} />
              <input
                ref={searchInput}
                value={search}
                placeholder={t.searchPlaceholder}
                aria-label={t.searchPlaceholder}
                spellCheck={false}
                onChange={(event) => { setSearch(event.target.value); setSearchOpen(true); setSearchIndex(0); }}
                onFocus={() => setSearchOpen(true)}
                onKeyDown={(event) => {
                  if (event.key === "Escape") {
                    event.preventDefault();
                    setSearchOpen(false);
                    setSearch("");
                    searchInput.current?.blur();
                  } else if (query && searchResults.length > 0) {
                    if (event.key === "ArrowDown") {
                      event.preventDefault();
                      setSearchIndex((current) => (current + 1) % searchResults.length);
                    } else if (event.key === "ArrowUp") {
                      event.preventDefault();
                      setSearchIndex((current) => (current - 1 + searchResults.length) % searchResults.length);
                    } else if (event.key === "Enter") {
                      event.preventDefault();
                      const result = searchResults[searchIndex] ?? searchResults[0];
                      if (result) jumpTo(result.section, result.target);
                    }
                  }
                }}
              />
              <kbd>Ctrl K</kbd>
            </div>
            {searchOpen ? (
              <div className="search-popover" role="dialog" aria-label={t.searchPlaceholder}
                onMouseDown={(event) => event.preventDefault()}>
                {query === "" ? <>
                  <p className="search-heading">{t.searchSections}</p>
                  <div className="search-sections">
                    {SECTIONS.map((id) => (
                      <button key={id} type="button" className="search-section" onClick={() => jumpTo(id)}>
                        <NavIcon section={id} />
                        <span>{sectionLabel(t, id)}</span>
                      </button>
                    ))}
                  </div>
                </> : searchResults.length ? (
                  <div className="search-results">
                    {searchResults.map((result, index) => (
                      <button key={`${result.section}-${result.label}-${result.target ?? ""}`} type="button"
                        className="search-result" data-active={index === Math.min(searchIndex, searchResults.length - 1)}
                        onMouseEnter={() => setSearchIndex(index)}
                        onClick={() => jumpTo(result.section, result.target)}>
                        <span className="search-result-icon"><NavIcon section={result.section} /></span>
                        <span className="search-result-text">
                          <strong>{result.label}</strong>
                          {result.hint ? <small>{result.hint}</small> : null}
                        </span>
                        <span className="search-result-section">{sectionLabel(t, result.section)}</span>
                      </button>
                    ))}
                  </div>
                ) : <p className="search-empty">{t.searchNoResults}</p>}
              </div>
            ) : null}
          </div>
          <span className="window-buttons">
            <button type="button" aria-label="—" onClick={() => void getCurrentWindow().minimize()}>—</button>
            <button type="button" aria-label="✕" onClick={() => void getCurrentWindow().close()}>✕</button>
          </span>
        </header>
        {update && !updateHidden ? (
          <UpdateBanner t={t} info={update} progress={progress} installing={installing} failed={installFailed}
            onInstall={() => {
              setInstalling(true);
              setInstallFailed(false);
              installUpdate().catch(() => { setInstalling(false); setInstallFailed(true); });
            }}
            onLater={() => setUpdateHidden(true)}
            onNotes={() => { if (update.notes) void openReleaseNotes(update.notes); }} />
        ) : null}
        {error ? <p className="error" role="alert">{error}</p> : null}
        <div className="page" key={section}>{pages[section]}</div>
      </main>
    </div>
  );
}

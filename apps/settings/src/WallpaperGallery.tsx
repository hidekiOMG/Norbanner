import { useEffect, useRef, useState, type ReactNode } from "react";
import { Card } from "./controls";
import { applyWallpaper, applyWallpaperFile, loadWallpaperPreview, loadWallpaperSelection, pickWallpaper } from "./config";
import { WALLPAPERS } from "./wallpaper-catalog";

interface WallpaperTexts {
  wallpaperCollections: string;
  wallpaperCollectionAll: string;
  wallpaperCollectionOther: string;
  wallpaperImport: string;
  wallpaperApplyLabel: string;
  wallpaperApplying: string;
  wallpaperApplied: string;
  wallpaperApplyError: string;
  wallpaperNames: readonly string[];
  wallpaperFromPc: string;
  wallpaperFromPcLabel: string;
  wallpaperEngineHint: string;
  wallpaperFiles: string;
}

/** Marks the computer's own image tile while it is being applied. */
const FROM_PC = 0;
interface GalleryProps {
  texts: WallpaperTexts;
  onApplied: (preview: string | null) => void;
  ownWallpaper: boolean;
  externalVisible: boolean;
  desktopEnabled: boolean;
  selectedPath?: string;
  library: ReactNode;
  onImportFile: (path: string) => void;
}

/** Mounted only in Wallpapers. No polling, full-size image decoding or remote URLs. */
export function WallpaperGallery({ texts, onApplied, ownWallpaper, externalVisible, desktopEnabled, selectedPath, library, onImportFile }: GalleryProps) {
  const [collection, setCollection] = useState("all");
  const collections = [...new Set(["mewons", "menucito", "other", ...WALLPAPERS.map(item => item.collection)])];
  const displayCollection = (key: string) => key === "all" ? texts.wallpaperCollectionAll
    : key === "other" ? texts.wallpaperCollectionOther : key === "mewons" ? "Mewon's"
    : key === "menucito" ? "Menucito" : key;
  const visible = collection === "all" ? WALLPAPERS : WALLPAPERS.filter(item => item.collection === collection);
  const [selected, setSelected] = useState<number | null>(null);
  const [pending, setPending] = useState<number | null>(null);
  const [failed, setFailed] = useState(false);
  const [applied, setApplied] = useState(false);
  const busy = useRef(false);
  const revision = useRef(0);
  const mounted = useRef(true);

  useEffect(() => {
    let alive = true;
    mounted.current = true;
    const current = revision.current;
    void (async () => {
      const id = await loadWallpaperSelection().catch(() => null);
      if (alive && revision.current === current) setSelected(id);
    })();
    return () => { alive = false; mounted.current = false; };
  }, [selectedPath]);

  /** One change at a time: `action` sets the wallpaper and returns the
   * preview of it. */
  const apply = async (id: number, action: () => Promise<string | null>) => {
    // A ref closes the gap before React paints the disabled buttons.
    if (busy.current) return;
    busy.current = true;
    revision.current += 1;
    setPending(id);
    setFailed(false);
    setApplied(false);
    try {
      // Keep other Settings previews current even if the user has navigated away.
      onApplied(await action());
      if (mounted.current) { setSelected(id > 0 ? id : null); setApplied(true); }
    } catch {
      if (mounted.current) setFailed(true);
    } finally {
      busy.current = false;
      if (mounted.current) setPending(null);
    }
  };

  const choose = (id: number, preview: string) =>
    apply(id, async () => { await applyWallpaper(id, preview); return preview; });

  /** A file from the computer: Windows' dialog, then what its kind needs. */
  const chooseFromPc = async () => {
    if (busy.current) return;
    busy.current = true;
    setPending(FROM_PC);
    setFailed(false);
    setApplied(false);
    let picked: Awaited<ReturnType<typeof pickWallpaper>>;
    try {
      picked = await pickWallpaper(texts.wallpaperFiles);
    } catch {
      if (mounted.current) setFailed(true);
      return;
    } finally {
      busy.current = false;
      if (mounted.current) setPending(null);
    }
    if (!picked || !mounted.current) return;
    await apply(FROM_PC, async () => { await applyWallpaperFile(picked.path); onImportFile(picked.path); return loadWallpaperPreview(); });
  };

  const chosen = ownWallpaper && !externalVisible ? selected : null;

  return <Card title={texts.wallpaperCollections}>
    <div className="wallpaper-filters" role="group" aria-label={texts.wallpaperCollections}>
      {["all", ...collections].map(key =>
        <button key={key} type="button" aria-pressed={collection === key}
          className="wallpaper-filter" onClick={() => setCollection(key)}>{displayCollection(key)}</button>)}
    </div>
    <div className="wallpaper-grid">
      {visible.length === 0 && <span className="wallpaper-status">{texts.wallpaperFiles}: 0</span>}
      {visible.map(({ id, preview, name: fallback }) => {
        const name = (id <= 6 ? texts.wallpaperNames[id - 1] : undefined) ?? fallback;
        return <button type="button" className="wallpaper-choice" key={id}
          data-wallpaper-id={id} title={name}
          aria-label={texts.wallpaperApplyLabel.replace("{name}", name)}
          aria-pressed={chosen === id} aria-busy={pending === id || undefined}
          disabled={pending !== null || !desktopEnabled} onClick={() => choose(id, preview)}>
          <span className="wallpaper-image">
            <img src={preview} width="400" height="225" loading="lazy" decoding="async" alt="" />
            {chosen === id ? <span className="wallpaper-check" aria-hidden="true">
              <svg viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth="2"><path d="m4 8 2.5 2.5L12 5" /></svg>
            </span> : null}
          </span>
        </button>;
      })}
    </div>
    <details className="wallpaper-import" id="wallpaper-import">
      <summary>
        <svg viewBox="0 0 24 24" width="20" height="20" fill="none" stroke="currentColor" strokeWidth="1.7" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
          <path d="M3 7a2 2 0 0 1 2-2h5l2 2h7a2 2 0 0 1 2 2v9a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z"/><path d="M12 10v6m-3-3h6"/>
        </svg>
        <span>{texts.wallpaperImport}</span>
        <svg className="wallpaper-chevron" viewBox="0 0 16 16" width="16" height="16" fill="none" stroke="currentColor" strokeWidth="1.8" aria-hidden="true"><path d="m6 3 5 5-5 5"/></svg>
      </summary>
      <div className="wallpaper-import-body">
        <button type="button" className="tonal-button"
          aria-label={texts.wallpaperFromPcLabel} aria-busy={pending === FROM_PC || undefined}
          disabled={pending !== null || !desktopEnabled} onClick={() => void chooseFromPc()}>
          + {texts.wallpaperFromPc}
        </button>
        {library}
      </div>
    </details>
    <p className="wallpaper-status" role={failed ? "alert" : "status"}>
      {pending !== null ? texts.wallpaperApplying : failed ? texts.wallpaperApplyError : applied && ownWallpaper ? texts.wallpaperApplied : externalVisible ? texts.wallpaperEngineHint : ""}
    </p>
  </Card>;
}

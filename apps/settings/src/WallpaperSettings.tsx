import { useEffect, useState } from "react";
import { Card, Row, Select } from "./controls";
import { pickAnimation, pickFolder, wallpaperFolder, type Config, type Patch, type WallpaperFolder } from "./config";
import type { Texts } from "./i18n";

interface Props { t: Texts; config: Config; change: (patch: Patch<Config>) => void }

/** The video or GIF the desktop plays: chosen by hand, one thing at a time
 * with the picture. */
export function AnimatedWallpaper({ t, config, change }: Props) {
  const playing = config.desktop.liveWallpaper ?? "";
  const set = (liveWallpaper: string) => change({ desktop: { liveWallpaper } });
  return <Card id="wallpaper-animated" title={t.wallpaperAnimated} hint={t.wallpaperAnimatedHint}>
    <Row label={t.wallpaperQuality} hint={t.wallpaperQualityHint} stacked>
      <Select label={t.wallpaperQuality} value={config.desktop.liveWallpaperQuality ?? "balanced"}
        options={[
          { value: "performance", label: t.wallpaperQualityPerformance },
          { value: "balanced", label: t.wallpaperQualityBalanced },
          { value: "original", label: t.wallpaperQualityOriginal },
        ]}
        onChange={(liveWallpaperQuality) => change({ desktop: { liveWallpaperQuality } })} />
    </Row>
    <div className="folder-status" title={playing || undefined}>{playing ? fileName(playing) : t.hotkeyNone}</div>
    <div className="folder-actions">
      {playing ? <button type="button" className="text-link" onClick={() => set("")}>{t.wallpaperAnimatedOff}</button> : null}
      <button type="button" className="tonal-button"
        onClick={() => { pickAnimation(t.wallpaperFiles).then((path) => { if (path) set(path); }).catch(() => {}); }}>
        {t.wallpaperAnimatedChoose}
      </button>
    </div>
  </Card>;
}

/** Where the launcher's `>wallpaper` looks, and whether it has been chosen. */
export function WallpaperFolderCard({ t, config, change }: Props) {
  const configured = config.paths.wallpaperDir;
  const [folder, setFolder] = useState<WallpaperFolder | null>(null);
  useEffect(() => {
    let alive = true;
    wallpaperFolder(configured).then((found) => { if (alive) setFolder(found); }).catch(() => {});
    return () => { alive = false; };
  }, [configured]);
  const text = !folder ? "…"
    : (folder.kind === "chosen" ? t.folderFiles : folder.kind === "missing" ? t.folderMissing : t.folderUnset)
      .replace("{path}", folder.path).replace("{count}", String(folder.count));
  const set = (wallpaperDir: string) => change({ paths: { wallpaperDir } });
  return <Card id="wallpaper-dir" title={t.wallpaperDir} hint={t.wallpaperDirHint}>
    <div className="folder-status" data-kind={folder?.kind} role="status">{text}</div>
    <div className="folder-actions">
      {configured ? <button type="button" className="text-link" onClick={() => set("")}>{t.folderDefault}</button> : null}
      <button type="button" className="tonal-button"
        onClick={() => { pickFolder().then((path) => { if (path) set(path); }).catch(() => {}); }}>
        {t.folderChoose}
      </button>
    </div>
  </Card>;
}

const fileName = (path: string) => path.split(/[\\/]/).pop() || path;

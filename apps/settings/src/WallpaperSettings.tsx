import { useEffect, useState } from "react";
import { Card } from "./controls";
import { pickFolder, wallpaperFolder, type Config, type Patch, type WallpaperFolder } from "./config";
import type { Texts } from "./i18n";

interface Props { t: Texts; config: Config; change: (patch: Patch<Config>) => void; inline?: boolean }

/** Where the launcher's `>wallpaper` looks, and whether it has been chosen. */
export function WallpaperFolderCard({ t, config, change, inline = false }: Props) {
  const configured = config.paths.wallpaperDir;
  const disabled = !configured && !!config.paths.wallpaperDefaultDisabled;
  const [folder, setFolder] = useState<WallpaperFolder | null>(null);
  useEffect(() => {
    let alive = true;
    if (!disabled) wallpaperFolder(configured).then((found) => { if (alive) setFolder(found); }).catch(() => {});
    return () => { alive = false; };
  }, [configured, disabled]);
  const text = disabled ? t.hotkeyNone : !folder ? "…"
    : (folder.kind === "chosen" ? t.folderFiles : folder.kind === "missing" ? t.folderMissing : t.folderUnset)
      .replace("{path}", folder.path).replace("{count}", String(folder.count));
  const dirs = config.paths.wallpaperDirs ?? [];
  const files = config.paths.wallpaperFiles ?? [];
  const add = (path: string) => {
    if ([configured, ...dirs].some((item) => item.toLowerCase() === path.toLowerCase())) return;
    change({ paths: configured ? { wallpaperDirs: [...dirs, path] } : { wallpaperDir: path } });
  };
  const remove = (path: string, file: boolean) => {
    if (file) change({ paths: { wallpaperFiles: files.filter((p) => p !== path) } });
    else if (path === configured) change({ paths: { wallpaperDir: dirs[0] ?? "", wallpaperDirs: dirs.slice(1), wallpaperDefaultDisabled: dirs.length === 0 || config.paths.wallpaperDefaultDisabled } });
    else change({ paths: { wallpaperDirs: dirs.filter((p) => p !== path) } });
  };
  const source = (path: string, file: boolean) => <div key={path} className="folder-actions">
    <span title={path} style={{ flex: 1, minWidth: 0, overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>
      {file ? fileName(path) : path}
    </span>
    <button type="button" className="text-link" aria-label={t.wallpaperRemoveSource + " " + path}
      onClick={() => remove(path, file)}>{t.wallpaperRemoveSource}</button>
  </div>;
  const content = <>
    <div className="folder-status" data-kind={folder?.kind} role="status">{text}</div>
    <div className="folder-actions">
      {configured ? <button type="button" className="text-link" onClick={() => remove(configured, false)}>
        {t.wallpaperRemoveSource}
      </button> : <button type="button" className="text-link" onClick={() => change({ paths: { wallpaperDefaultDisabled: !disabled } })}>
        {disabled ? t.folderDefault : t.wallpaperRemoveSource}
      </button>}
      <button type="button" className="tonal-button"
        onClick={() => { pickFolder().then((path) => { if (path) add(path); }).catch(() => {}); }}>
        + {t.folderChoose}
      </button>
    </div>
    {dirs.map((dir) => source(dir, false))}
    {files.length > 0 && <details>
      <summary>{t.wallpaperFiles} ({files.length})</summary>
      <div style={{ maxHeight: 208, overflowY: "auto" }}>{files.map((file) => source(file, true))}</div>
    </details>}
  </>;
  return inline ? <div id="wallpaper-dir" className="wallpaper-library">{content}</div>
    : <Card id="wallpaper-dir" title={t.wallpaperDir} hint={t.wallpaperDirHint}>{content}</Card>;
}

const fileName = (path: string) => path.split(/[\\/]/).pop() || path;

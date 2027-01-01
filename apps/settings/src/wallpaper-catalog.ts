// One shared manifest: the native build embeds originals using the same IDs.
// Add a row and the two matching image files; no UI or Rust edit is needed.
import manifest from "./wallpaper-catalog.tsv?raw";
const previews = import.meta.glob<string>("./assets/wallpapers/*.jpg", {
  query: "?url", import: "default", eager: true,
});
export interface WallpaperEntry {
  id: number;
  collection: string;
  name: string;
  preview: string;
}
export const WALLPAPERS: readonly WallpaperEntry[] = manifest.split(/\r?\n/)
  .filter(line => line.trim() && !line.startsWith("#"))
  .map(line => {
    const [id, collection, file, name] = line.split("\t");
    const preview = previews[`./assets/wallpapers/${file}`];
    if (!preview) throw new Error(`Missing wallpaper preview: ${file}`);
    return { id: Number(id), collection, name, preview };
  });

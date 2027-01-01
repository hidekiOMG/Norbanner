/** Keyboard shortcuts as `shell.json` keeps them: `ctrl+shift+w`. */

/** Launcher commands that can have a shortcut, in the order they show. */
export const SHORTCUT_COMMANDS = [
  "wallpaper", "next", "walls",
  "dark", "light", "variant", "neon", "glass",
  "widgets", "icons", "folder",
  "calc", "keyboard", "screenshot", "dashboard", "tasks", "settings",
  "lock", "sleep",
] as const;

/** Keys the shell knows by name, by Windows' key codes. */
const NAMED: Record<number, string> = {
  9: "tab", 13: "enter", 32: "space", 35: "end", 36: "home",
  37: "left", 38: "up", 39: "right", 40: "down", 45: "insert", 46: "delete",
};

export interface Keys {
  keyCode: number;
  ctrlKey: boolean; altKey: boolean; shiftKey: boolean; metaKey: boolean;
}

function keyName(code: number): string | null {
  if ((code >= 48 && code <= 57) || (code >= 65 && code <= 90)) return String.fromCharCode(code).toLowerCase();
  if (code >= 112 && code <= 135) return `f${code - 111}`;
  return NAMED[code] ?? null;
}

/**
 * The shortcut of a key press. `pending`: only modifiers so far, or a key the
 * shell does not know. `typing`: a key that writes text, which alone (or with
 * Shift) must keep doing so.
 */
export function shortcutOf(event: Keys): { keys: string } | "pending" | "typing" {
  const key = keyName(event.keyCode);
  if (!key) return "pending";
  if (!event.ctrlKey && !event.altKey && !event.metaKey && !/^f\d+$/.test(key)) return "typing";
  return {
    keys: [event.ctrlKey && "ctrl", event.altKey && "alt", event.shiftKey && "shift", event.metaKey && "win", key]
      .filter(Boolean).join("+"),
  };
}

/** `ctrl+shift+w` as `Ctrl + Shift + W`. */
export const showShortcut = (keys: string) =>
  keys.split("+").map((part) => part.charAt(0).toUpperCase() + part.slice(1)).join(" + ");

/** Modifiers in one order, so the same keys always compare equal. */
export function sameShortcut(a: string, b: string): boolean {
  const sorted = (keys: string) => keys.toLowerCase().split("+").map((part) => part.trim()).sort().join("+");
  return a !== "" && sorted(a) === sorted(b);
}

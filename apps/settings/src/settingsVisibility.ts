import type { Entry } from "./config";

/** Hiding the bar must always leave a way to reveal it again. */
export function barVisibility(persistent: boolean) {
  return persistent ? { persistent } : { persistent, showOnHover: true };
}

/** The centre shares the status slot when status is visible, and otherwise
 * has its own position. It has no slot when the session panel is disabled. */
export function visibleBarEntries(entries: Entry[], showPowerPosition: boolean): Entry[] {
  return showPowerPosition ? entries : entries.filter((entry) => entry.id !== "power");
}

/** Preserve hidden values and positions, including duplicate spacer IDs. */
export function mergeVisibleBarEntries(original: Entry[], visible: Entry[], showPowerPosition: boolean): Entry[] {
  if (showPowerPosition) return visible;
  let index = 0;
  return original.map((entry) => entry.id === "power" ? entry : visible[index++] ?? entry);
}

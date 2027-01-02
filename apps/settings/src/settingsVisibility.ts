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
  const next = [...visible];
  for (let i = 0; i < original.length; i++) {
    if (original[i].id === "power") next.splice(Math.min(i, next.length), 0, original[i]);
  }
  return next;
}

/** Restore the stock order without losing any visibility choices or extra spacers. */
export function restoreEntryOrder(items: Entry[], defaults: Entry[]): Entry[] {
  const remaining = [...items];
  const result: Entry[] = [];
  for (const entry of defaults) {
    const index = remaining.findIndex(item => item.id === entry.id);
    if (index >= 0) result.push(...remaining.splice(index, 1));
  }
  return result.concat(remaining);
}

import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { barVisibility, visibleBarEntries, mergeVisibleBarEntries } from "../src/settingsVisibility.ts";

test("auto-hide always leaves the hover entry point", () => {
  assert.deepEqual(barVisibility(false), { persistent: false, showOnHover: true });
  assert.deepEqual(barVisibility(true), { persistent: true });
});
test("grouped and disabled control centre preserve its saved independent position", () => {
  const entries = [{id:"spacer",enabled:false},{id:"power",enabled:true},{id:"statusIcons",enabled:true},{id:"spacer",enabled:true}];
  const visible = visibleBarEntries(entries, false);
  assert.deepEqual(visible, [entries[0], entries[2], entries[3]]);
  const reordered = [visible[2],visible[1],visible[0]];
  assert.deepEqual(mergeVisibleBarEntries(entries,reordered,false), [entries[3],entries[1],entries[2],entries[0]]);
  assert.deepEqual(visibleBarEntries(entries,true),entries);
  assert.deepEqual(mergeVisibleBarEntries(entries,reordered,true),reordered);
  assert.equal(entries[0].enabled,false);
});
test("removed duplicates and destructive shortcuts are no longer displayed or searchable", () => {
  const source = readFileSync(new URL("../src/App.tsx", import.meta.url), "utf8");
  for (const id of ["quick-actions", "performance-quick", "swapAppsNameButton", "QuickActions", "t.quickActions"]) assert.ok(!source.includes(id));
  assert.ok(source.includes('id !== "kbLayout"'));
  assert.ok(source.includes('entry.available !== false'));
});

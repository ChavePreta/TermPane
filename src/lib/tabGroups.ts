import { writable } from "svelte/store";
import { api, onTabGroupsChanged, type TabGroup, type TerminalSnapshot } from "./api";

/** Sidebar tab groups; membership lives on each terminal's `groupId`. */
export const tabGroups = writable<TabGroup[]>([]);

export const DEFAULT_GROUP_COLOR = "navy";

/** Muted colors that sit quietly next to the system chrome in both themes. */
export const GROUP_COLORS: { key: string; label: string; value: string }[] = [
  { key: "navy", label: "Navy", value: "#34456b" },
  { key: "slate", label: "Slate", value: "#55606e" },
  { key: "blue", label: "Blue", value: "#3a6591" },
  { key: "teal", label: "Teal", value: "#2f6f6b" },
  { key: "green", label: "Green", value: "#466f48" },
  { key: "olive", label: "Olive", value: "#7a6d32" },
  { key: "orange", label: "Orange", value: "#94603a" },
  { key: "red", label: "Red", value: "#8c4545" },
  { key: "pink", label: "Pink", value: "#86476a" },
  { key: "purple", label: "Purple", value: "#5d4f8a" },
];

export function groupColor(key: string | undefined): string {
  return (GROUP_COLORS.find((c) => c.key === key) ?? GROUP_COLORS[0]).value;
}

/** The group a terminal shows under: its top-level ancestor's. */
export function groupOfTerminal(
  list: TerminalSnapshot[],
  terminal: TerminalSnapshot,
): string | null {
  const byId = new Map(list.map((t) => [t.id, t]));
  let cur: TerminalSnapshot | undefined = terminal;
  for (let hops = 0; cur?.parentId && hops < list.length; hops++) {
    cur = byId.get(cur.parentId);
  }
  return cur?.groupId ?? null;
}

export async function installTabGroups(): Promise<() => void> {
  const unlisten = await onTabGroupsChanged((groups) => tabGroups.set(groups));
  tabGroups.set(await api.listTabGroups());
  return unlisten;
}

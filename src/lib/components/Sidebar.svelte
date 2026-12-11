<script lang="ts">
  import { untrack } from "svelte";
  import {
    terminals,
    activeId,
    selectTerminal,
    terminalDepths,
    subtreeIds,
    needsYou,
    terminalPorts,
  } from "../store";
  import type { TabGroup, TerminalSnapshot } from "../api";
  import { api } from "../api";
  import { preferences } from "../preferences";
  import { dropTargetPaneId } from "../dragState";
  import { platform, shortcut } from "../platform";
  import TerminalCard from "./TerminalCard.svelte";
  import ThemeSwitcher from "./ThemeSwitcher.svelte";
  import PinButton from "./PinButton.svelte";
  import LinkButtons from "./LinkButtons.svelte";
  import CustomTerminalMenu from "./CustomTerminalMenu.svelte";
  import TabContextMenu from "./TabContextMenu.svelte";
  import GroupEditor from "./GroupEditor.svelte";
  import { attentionTerminals } from "../attention";
  import { uiRequest } from "../uiRequests";
  import { tabGroups, groupColor, groupOfTerminal, DEFAULT_GROUP_COLOR } from "../tabGroups";
  import {
    sidebarCollapsed,
    sidebarWidth,
    collapsedTabs,
    toggleCollapsedTab,
  } from "../sidebarLayout";

  type Props = {
    onRequestClose: (id: string) => void;
    onOpenPreferences: () => void;
    onManageShortcuts: () => void;
    onOpenResume: () => void;
  };

  let {
    onRequestClose,
    onOpenPreferences,
    onManageShortcuts,
    onOpenResume,
  }: Props = $props();

  let depths = $derived(terminalDepths($terminals));
  let parentIds = $derived(
    new Set($terminals.map((t) => t.parentId).filter((p): p is string => !!p)),
  );
  let groupsById = $derived(new Map($tabGroups.map((g) => [g.id, g])));
  // The group each terminal shows under (sub-tabs follow their top-level tab).
  let groupOf = $derived.by(() => {
    const out = new Map<string, TabGroup>();
    for (const t of $terminals) {
      const gid = groupOfTerminal($terminals, t);
      const g = gid ? groupsById.get(gid) : undefined;
      if (g) out.set(t.id, g);
    }
    return out;
  });
  // First member of each group in display order: its header goes above it.
  let groupStarts = $derived.by(() => {
    const out = new Map<string, TabGroup>();
    const seen = new Set<string>();
    for (const t of $terminals) {
      const g = groupOf.get(t.id);
      if (g && !seen.has(g.id)) {
        seen.add(g.id);
        out.set(t.id, g);
      }
    }
    return out;
  });
  let groupStats = $derived.by(() => {
    const out = new Map<string, { count: number; alert: boolean }>();
    for (const t of $terminals) {
      const g = groupOf.get(t.id);
      if (!g) continue;
      const s = out.get(g.id) ?? { count: 0, alert: false };
      s.count++;
      if (t.markedUnread || needsYou(t) || $attentionTerminals.get(t.id)?.persistent) s.alert = true;
      out.set(g.id, s);
    }
    return out;
  });

  // Cards shown in the sidebar: everything except descendants of a collapsed
  // tab and the tabs of a collapsed group.
  let visible = $derived.by(() => {
    const hidden = new Set<string>();
    for (const t of $terminals) {
      if (
        groupOf.get(t.id)?.collapsed ||
        (t.parentId && (hidden.has(t.parentId) || $collapsedTabs.has(t.parentId)))
      ) {
        hidden.add(t.id);
      }
    }
    return $terminals.filter((t) => !hidden.has(t.id));
  });

  // Rows of the list: group headers (collapsed groups keep theirs) and cards.
  type Row =
    | { kind: "group"; group: TabGroup }
    | { kind: "card"; terminal: TerminalSnapshot; index: number };
  let rows = $derived.by((): Row[] => {
    const out: Row[] = [];
    const visibleIds = new Set(visible.map((t) => t.id));
    let index = 0;
    for (const t of $terminals) {
      const start = groupStarts.get(t.id);
      if (start) out.push({ kind: "group", group: start });
      if (visibleIds.has(t.id)) out.push({ kind: "card", terminal: t, index: index++ });
    }
    return out;
  });

  // Selecting a tab inside a collapsed group (⌘J, a notification) opens it;
  // collapsing the active tab's group by hand is left alone.
  let lastActive: string | null = null;
  $effect(() => {
    const id = $activeId;
    if (id === lastActive) return;
    lastActive = id;
    const g = id ? untrack(() => groupOf.get(id)) : undefined;
    if (g?.collapsed) setGroupCollapsed(g, false);
  });

  function setGroupCollapsed(g: TabGroup, collapsed: boolean) {
    tabGroups.update((list) => list.map((x) => (x.id === g.id ? { ...x, collapsed } : x)));
    api.updateTabGroup(g.id, { collapsed }).catch((e) => console.error("updateTabGroup:", e));
  }

  let menu = $state<{ x: number; y: number; terminal: TerminalSnapshot } | null>(null);
  let groupMenu = $state<{ x: number; y: number; group: TabGroup } | null>(null);
  let editor = $state<{
    x: number;
    y: number;
    title: string;
    name: string;
    color: string;
    save: (name: string, color: string) => void;
  } | null>(null);

  function newGroupFor(t: TerminalSnapshot, x: number, y: number) {
    editor = {
      x,
      y,
      title: "New group",
      name: "",
      color: DEFAULT_GROUP_COLOR,
      save: (name, color) =>
        api.createTabGroup(t.id, name, color).catch((e) => console.error("createTabGroup:", e)),
    };
  }

  function editGroup(g: TabGroup, x: number, y: number) {
    editor = {
      x,
      y,
      title: "Edit group",
      name: g.name,
      color: g.color,
      save: (name, color) =>
        api.updateTabGroup(g.id, { name, color }).catch((e) => console.error("updateTabGroup:", e)),
    };
  }

  let groupMenuItems = $derived.by((): MenuItem[] => {
    if (!groupMenu) return [];
    const g = groupMenu.group;
    const { x, y } = groupMenu;
    return [
      { label: "Rename and color…", run: () => editGroup(g, x, y) },
      { label: g.collapsed ? "Expand group" : "Collapse group", run: () => setGroupCollapsed(g, !g.collapsed) },
      {
        label: "Suspend group",
        run: () =>
          uiRequest.set({
            kind: "suspend",
            terminalIds: $terminals.filter((t) => groupOf.get(t.id)?.id === g.id).map((t) => t.id),
          }),
      },
      {
        label: "Ungroup",
        run: () => api.ungroupTabGroup(g.id).catch((e) => console.error("ungroupTabGroup:", e)),
      },
    ];
  });

  const mod = (mac: string, linux: string) => shortcut($platform, mac, linux);

  type MenuItem = {
    label: string;
    hint?: string;
    danger?: boolean;
    dividerBefore?: boolean;
    run: () => void;
  };

  let menuItems = $derived.by((): MenuItem[] => {
    if (!menu) return [];
    const t = menu.terminal;
    const items: MenuItem[] = [
      {
        label: "New sub-tab",
        hint: mod("⌘⇧T", "Ctrl+Shift+Alt+T"),
        run: () => openSubTab(t.id),
      },
      {
        label: "New sub-tab browser",
        run: () => openSubTab(t.id, true),
      },
      ...browserTargets(t).map(({ port, url, label }, i, all) => ({
        label: all.length > 1 ? `Open browser · ${label ?? "port " + port}` : "Open browser",
        hint: all.length > 1 ? undefined : label ?? `:${port}`,
        run: () => openSubTab(t.id, true, url, label ?? undefined),
      })),
      {
        label: t.markedUnread ? "Mark as read" : "Mark as unread",
        hint: mod("⌘⇧U", "Ctrl+Shift+Alt+U"),
        run: () =>
          api.setTerminalUnread(t.id, !t.markedUnread).catch((e) =>
            console.error("setTerminalUnread:", e),
          ),
      },
    ];
    const claudePane =
      t.panes.find((p) => p.id === t.activePane && p.claude && p.claude.status !== "ended") ??
      t.panes.find((p) => p.claude && p.claude.status !== "ended");
    if (claudePane) {
      items.push({
        label: "Fork session into a sub-tab",
        hint: "/fork",
        run: () =>
          api.forkClaudeSession(claudePane.id).catch((e) => console.error("fork:", e)),
      });
    }
    items.push(
      t.suspended
        ? {
            label: "Resume tab",
            run: () => {
              void selectTerminal(t.id);
              api.resumeTerminal(t.id).catch((e) => console.error("resumeTerminal:", e));
            },
          }
        : {
            label: "Suspend tab",
            run: () => uiRequest.set({ kind: "suspend", terminalIds: [t.id] }),
          },
    );
    const devPane =
      t.panes.find((p) => p.id === t.activePane && p.devContainer) ?? t.panes.find((p) => p.devContainer);
    if (devPane) {
      items.push({
        label: `Open shell in dev container (${devPane.devContainer})`,
        run: () =>
          api
            .openDevcontainerShell(devPane.id)
            .then((snap) => selectTerminal(snap.id))
            .catch((e) => console.error("dev container shell:", e)),
      });
    }
    if (t.parentId) {
      items.push({
        label: "Move to top level",
        run: () =>
          api
            .moveTerminal(t.id, null, null, $terminals.map((x) => x.id))
            .catch((e) => console.error("moveTerminal:", e)),
      });
    }
    const { x, y } = menu;
    const groupItems: MenuItem[] = [
      { label: "Add to new group…", run: () => newGroupFor(t, x, y) },
    ];
    for (const g of $tabGroups) {
      if (g.id === t.groupId || !groupStats.has(g.id)) continue;
      groupItems.push({
        label: `Move to group “${g.name || "Unnamed"}”`,
        run: () =>
          api.setTerminalGroup(t.id, g.id).catch((e) => console.error("setTerminalGroup:", e)),
      });
    }
    if (t.groupId) {
      groupItems.push({
        label: "Remove from group",
        run: () =>
          api.setTerminalGroup(t.id, null).catch((e) => console.error("setTerminalGroup:", e)),
      });
    }
    groupItems[0].dividerBefore = true;
    items.push(...groupItems);
    items.push({
      label: "Close",
      danger: true,
      dividerBefore: true,
      run: () => onRequestClose(t.id),
    });
    return items;
  });

  // The tab's web servers, each with the address "Open browser" goes to:
  // the Preferences template when set, else the port's own URL.
  function browserTargets(t: TerminalSnapshot) {
    // An older backend's preferences don't carry the field.
    const template = ($preferences.browserUrlTemplate ?? "").trim();
    return terminalPorts(t).flatMap((p) => {
      if (!p.url) return [];
      const port = p.address.split(":").pop() ?? "";
      const url = template ? template.replaceAll("{port}", port) : p.url;
      return [{ port, url, label: p.label }];
    });
  }

  async function openSubTab(parentId: string, browser = false, url?: string, name?: string) {
    try {
      const snap = browser
        ? await api.openBrowserTab({ parentId, url, name })
        : await api.openTerminal({ parentId });
      collapsedTabs.update((s) => {
        if (!s.has(parentId)) return s;
        const next = new Set(s);
        next.delete(parentId);
        return next;
      });
      await selectTerminal(snap.id);
    } catch (e) {
      console.error("open sub-tab:", e);
    }
  }

  let listEl: HTMLDivElement | null = $state(null);

  // Resize handle state
  let resizing = $state(false);
  let resizeStartX = 0;
  let resizeStartW = 0;

  function handleResizePointerDown(e: PointerEvent) {
    if (e.button !== 0) return;
    e.preventDefault();
    e.stopPropagation();
    resizing = true;
    resizeStartX = e.clientX;
    resizeStartW = $sidebarWidth;
    (e.target as Element).setPointerCapture?.(e.pointerId);
    window.addEventListener("pointermove", handleResizeMove);
    window.addEventListener("pointerup", handleResizeUp);
  }

  function handleResizeMove(e: PointerEvent) {
    if (!resizing) return;
    sidebarWidth.set(resizeStartW + (e.clientX - resizeStartX));
  }

  function handleResizeUp() {
    resizing = false;
    window.removeEventListener("pointermove", handleResizeMove);
    window.removeEventListener("pointerup", handleResizeUp);
  }

  // Drag state
  // Where a dragged card would land: before a tab (`beforeId`, null = the
  // end), taking that spot's parent and the given group; inside a tab as its
  // last sub-tab; or at the end of a group (dropped on its header).
  type Drop =
    | { kind: "before"; beforeId: string | null; group: string | null }
    | { kind: "into"; id: string }
    | { kind: "group"; groupId: string };
  let dragId = $state<string | null>(null);
  // A group header being dragged (the whole group moves).
  let dragGroupId = $state<string | null>(null);
  // The click that ends a header drag must not toggle the group.
  let swallowHeaderClick = false;
  let dragStarted = $state(false);
  let drop = $state<Drop | null>(null);
  let dropPaneId: string | null = null;
  let lastShift = false;
  let dragStartX = 0;
  let dragStartY = 0;
  const DRAG_THRESHOLD = 5;

  function paneIdUnderPointer(clientX: number, clientY: number): string | null {
    let el: Element | null = document.elementFromPoint(clientX, clientY);
    while (el) {
      if (el instanceof HTMLElement && el.dataset.paneId) return el.dataset.paneId;
      el = el.parentElement;
    }
    return null;
  }

  async function handleNew() {
    try {
      const snap = await api.openTerminal();
      activeId.set(snap.id);
    } catch (e) {
      console.error("openTerminal falhou:", e);
    }
  }

  async function handleNewBrowser() {
    try {
      const snap = await api.openBrowserTab();
      activeId.set(snap.id);
    } catch (e) {
      console.error("openBrowserTab failed:", e);
    }
  }

  function handleListPointerDown(e: PointerEvent) {
    if (e.button !== 0) return;
    const target = e.target as HTMLElement;
    if (!target) return;
    // Ignore pointerdown on input (edit mode) and on the close button.
    if (target.closest(".card-edit")) return;
    if (target.closest(".card-close")) return;
    if (target.closest(".card-toggle, .card-info")) return;
    const header = target.closest<HTMLElement>(".group-header[data-group-id]");
    if (header) {
      dragGroupId = header.dataset.groupId!;
      dragStarted = false;
      drop = null;
      dragStartX = e.clientX;
      dragStartY = e.clientY;
      window.addEventListener("pointermove", handleMove);
      window.addEventListener("pointerup", handleUp);
      return;
    }
    const card = target.closest<HTMLElement>(".card[data-card-id]");
    if (!card) return;
    // Prevents the browser from starting text selection while dragging over cards.
    e.preventDefault();
    dragId = card.dataset.cardId!;
    dragStarted = false;
    drop = null;
    dragStartX = e.clientX;
    dragStartY = e.clientY;
    window.addEventListener("pointermove", handleMove);
    window.addEventListener("pointerup", handleUp);
  }

  function handleMove(e: PointerEvent) {
    if (!dragId && !dragGroupId) return;
    if (!dragStarted) {
      const dx = e.clientX - dragStartX;
      const dy = e.clientY - dragStartY;
      if (dx * dx + dy * dy < DRAG_THRESHOLD * DRAG_THRESHOLD) return;
      dragStarted = true;
      document.body.classList.add("termpane-dragging");
    }
    lastShift = e.shiftKey;
    if (dragGroupId) {
      drop = computeGroupDrop(e.clientY);
      return;
    }
    const pane = paneIdUnderPointer(e.clientX, e.clientY);
    if (pane) {
      // Cards belonging to the dragged terminal would be inside its own pane area
      // (none right now — sidebar cards are outside .pane). But the backend also
      // refuses self-merge, so we only suppress here to avoid the highlight.
      const term = $terminals.find((t) =>
        t.panes.some((p) => p.id === pane),
      );
      if (term && term.id !== dragId) {
        dropPaneId = pane;
        dropTargetPaneId.set(pane);
        drop = null;
        return;
      }
    }
    dropPaneId = null;
    dropTargetPaneId.set(null);
    drop = computeDrop(e.clientY);
  }

  // The tab right after `id`'s rows as shown: its first sub-tab when those
  // are visible, else whatever follows its whole subtree.
  function nextAfter(id: string): string | null {
    const all = $terminals;
    const idx = all.findIndex((t) => t.id === id);
    if (!$collapsedTabs.has(id) && all[idx + 1]?.parentId === id) return all[idx + 1].id;
    const sub = new Set(subtreeIds(all, id));
    return all.slice(idx + 1).find((t) => !sub.has(t.id))?.id ?? null;
  }

  function computeDrop(clientY: number): Drop | null {
    if (!listEl || !dragId) return null;
    const moving = new Set(subtreeIds($terminals, dragId));
    const els = Array.from(
      listEl.querySelectorAll<HTMLElement>(".card[data-card-id], .group-header[data-group-id]"),
    );
    for (const el of els) {
      const r = el.getBoundingClientRect();
      if (clientY >= r.bottom) continue;
      const rel = (clientY - r.top) / r.height;
      const gid = el.dataset.groupId;
      if (gid) {
        if (rel < 0.4) {
          const first = $terminals.find((t) => groupOf.get(t.id)?.id === gid && !t.parentId);
          return { kind: "before", beforeId: first?.id ?? null, group: null };
        }
        return { kind: "group", groupId: gid };
      }
      const id = el.dataset.cardId!;
      const group = groupOf.get(id)?.id ?? null;
      if (rel < 0.3) return { kind: "before", beforeId: id, group };
      if (rel > 0.7) return { kind: "before", beforeId: nextAfter(id), group };
      if (moving.has(id)) return null;
      return { kind: "into", id };
    }
    return { kind: "before", beforeId: null, group: null };
  }

  // The first top-level tab after `id`'s subtree.
  function nextTopLevelAfter(id: string): string | null {
    const all = $terminals;
    const idx = all.findIndex((t) => t.id === id);
    return all.slice(idx + 1).find((t) => !t.parentId)?.id ?? null;
  }

  function topLevelOf(id: string): string {
    const byId = new Map($terminals.map((t) => [t.id, t]));
    let cur = byId.get(id);
    for (let hops = 0; cur?.parentId && hops < $terminals.length; hops++) {
      cur = byId.get(cur.parentId);
    }
    return cur?.id ?? id;
  }

  // A dragged group lands between top-level tabs and other groups, never
  // inside one: before or after the tab (or group) under the pointer.
  function computeGroupDrop(clientY: number): Drop | null {
    if (!listEl || !dragGroupId) return null;
    const members = (gid: string) =>
      $terminals.filter((t) => !t.parentId && groupOf.get(t.id)?.id === gid);
    const before = (beforeId: string | null): Drop => ({ kind: "before", beforeId, group: null });
    const els = Array.from(
      listEl.querySelectorAll<HTMLElement>(".card[data-card-id], .group-header[data-group-id]"),
    );
    for (const el of els) {
      const r = el.getBoundingClientRect();
      if (clientY >= r.bottom) continue;
      const upper = clientY < r.top + r.height / 2;
      const id = el.dataset.groupId ? null : el.dataset.cardId!;
      const gid = el.dataset.groupId ?? (id ? groupOf.get(id)?.id : undefined);
      if (gid === dragGroupId) return null;
      if (gid) {
        const m = members(gid);
        const isHeader = !id;
        if (upper && (isHeader || m[0]?.id === id)) return before(m[0]?.id ?? null);
        return before(m.length ? nextTopLevelAfter(m[m.length - 1].id) : null);
      }
      const top = topLevelOf(id!);
      if (upper && top === id) return before(id);
      return before(nextTopLevelAfter(top));
    }
    return before(null);
  }

  // Where the drop line is drawn: above the group header when the tab would
  // land just before the group, else above the card.
  function lineBeforeHeader(g: TabGroup): boolean {
    if (!dragStarted || drop?.kind !== "before" || drop.group === g.id) return false;
    const first = $terminals.find((t) => groupOf.get(t.id)?.id === g.id);
    return !!first && drop.beforeId === first.id;
  }

  function lineBeforeCard(t: TerminalSnapshot): boolean {
    if (!dragStarted || drop?.kind !== "before" || drop.beforeId !== t.id) return false;
    const start = groupStarts.get(t.id);
    return !start || drop.group === start.id;
  }

  async function handleUp() {
    window.removeEventListener("pointermove", handleMove);
    window.removeEventListener("pointerup", handleUp);
    document.body.classList.remove("termpane-dragging");
    const wasDragging = dragStarted;
    const draggedId = dragId;
    const draggedGroup = dragGroupId;
    dragGroupId = null;
    const target = drop;
    const droppedOnPane = dropPaneId;
    const shift = lastShift;
    dragId = null;
    dragStarted = false;
    drop = null;
    dropPaneId = null;
    dropTargetPaneId.set(null);
    if (draggedGroup) {
      if (!wasDragging) return;
      swallowHeaderClick = true;
      setTimeout(() => (swallowHeaderClick = false), 0);
      if (target?.kind === "before") {
        api
          .moveTabGroup(draggedGroup, target.beforeId)
          .catch((e) => console.error("moveTabGroup:", e));
      }
      return;
    }
    if (!wasDragging || draggedId === null) return;

    if (droppedOnPane) {
      try {
        const snap = await api.mergeTerminalIntoPane(
          draggedId,
          droppedOnPane,
          shift ? "vertical" : "horizontal",
        );
        activeId.set(snap.id);
      } catch (e) {
        console.error("mergeTerminalIntoPane:", e);
      }
      return;
    }

    if (!target) return;
    if (target.kind === "group") {
      api
        .setTerminalGroup(draggedId, target.groupId)
        .catch((e) => console.error("setTerminalGroup:", e));
      return;
    }

    // The dragged card moves with its whole subtree.
    const all = $terminals;
    const moving = new Set(subtreeIds(all, draggedId));
    const order = all.filter((t) => !moving.has(t.id)).map((t) => t.id);
    const block = all.filter((t) => moving.has(t.id)).map((t) => t.id);
    let newParent: string | null;
    let newGroup: string | null;
    if (target.kind === "into") {
      // The last sub-tab of the tab it was dropped on.
      const sub = new Set(subtreeIds(all, target.id));
      let at = order.indexOf(target.id) + 1;
      while (at < order.length && sub.has(order[at])) at++;
      order.splice(at, 0, ...block);
      newParent = target.id;
      newGroup = null;
      collapsedTabs.update((s) => {
        if (!s.has(target.id)) return s;
        const next = new Set(s);
        next.delete(target.id);
        return next;
      });
    } else {
      // Before the tab under the drop line, taking its parent — so dropping
      // between a tab and its first sub-tab nests it.
      const start = target.beforeId ? all.findIndex((t) => t.id === target.beforeId) : all.length;
      const below = all.slice(start).find((t) => !moving.has(t.id)) ?? null;
      newParent = below?.parentId ?? null;
      newGroup = newParent ? null : target.group;
      order.splice(below ? order.indexOf(below.id) : order.length, 0, ...block);
    }
    const old = all.find((t) => t.id === draggedId);
    if (
      newParent === (old?.parentId ?? null) &&
      newGroup === (old?.groupId ?? null) &&
      order.every((id, i) => all[i].id === id)
    ) {
      return;
    }
    try {
      await api.moveTerminal(draggedId, newParent, newGroup, order);
    } catch (e) {
      console.error("moveTerminal:", e);
    }
  }
</script>

<aside class="sidebar" style="width: {$sidebarWidth}px">
  <div class="sidebar-header">
    <span>TermPane</span>
    <div class="sidebar-tools">
      <PinButton />
      <button
        class="icon-btn"
        title={`Resume a Claude session (${mod("⌘⇧O", "Ctrl+Shift+Alt+O")})`}
        aria-label="Resume a Claude session"
        onclick={onOpenResume}
      >
        <svg viewBox="0 0 24 24" width="14" height="14" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
          <path d="M3 3v5h5" />
          <path d="M3.05 13A9 9 0 1 0 6 5.3L3 8" />
          <path d="M12 7v5l3 2" />
        </svg>
      </button>
      <button
        class="icon-btn"
        title="Preferences"
        aria-label="Preferences"
        onclick={onOpenPreferences}
      >
        <svg viewBox="0 0 24 24" width="14" height="14" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
          <circle cx="12" cy="12" r="3" />
          <path d="M19.4 15a1.65 1.65 0 0 0 .33 1.82l.06.06a2 2 0 1 1-2.83 2.83l-.06-.06a1.65 1.65 0 0 0-1.82-.33 1.65 1.65 0 0 0-1 1.51V21a2 2 0 1 1-4 0v-.09a1.65 1.65 0 0 0-1-1.51 1.65 1.65 0 0 0-1.82.33l-.06.06a2 2 0 1 1-2.83-2.83l.06-.06a1.65 1.65 0 0 0 .33-1.82 1.65 1.65 0 0 0-1.51-1H3a2 2 0 1 1 0-4h.09a1.65 1.65 0 0 0 1.51-1 1.65 1.65 0 0 0-.33-1.82l-.06-.06a2 2 0 1 1 2.83-2.83l.06.06a1.65 1.65 0 0 0 1.82.33h0a1.65 1.65 0 0 0 1-1.51V3a2 2 0 1 1 4 0v.09a1.65 1.65 0 0 0 1 1.51h0a1.65 1.65 0 0 0 1.82-.33l.06-.06a2 2 0 1 1 2.83 2.83l-.06.06a1.65 1.65 0 0 0-.33 1.82v0a1.65 1.65 0 0 0 1.51 1H21a2 2 0 1 1 0 4h-.09a1.65 1.65 0 0 0-1.51 1z" />
        </svg>
      </button>
      <ThemeSwitcher />
      <button
        class="icon-btn"
        title={`Hide sidebar (${shortcut($platform, "⌘B", "Ctrl+Shift+B")})`}
        aria-label="Hide sidebar"
        onclick={() => sidebarCollapsed.set(true)}
      >
        <svg viewBox="0 0 24 24" width="15" height="15" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
          <rect x="3" y="4" width="18" height="16" rx="2.5" />
          <line x1="9" y1="4" x2="9" y2="20" />
        </svg>
      </button>
    </div>
  </div>
  <div
    class="sidebar-list"
    bind:this={listEl}
    onpointerdown={handleListPointerDown}
    role="list"
  >
    {#each rows as row (row.kind === "group" ? `g:${row.group.id}` : row.terminal.id)}
      {#if row.kind === "group"}
        {@const g = row.group}
        {@const stats = groupStats.get(g.id)}
        {#if lineBeforeHeader(g)}
          <div class="drop-indicator"></div>
        {/if}
        <button
          class="group-header"
          class:collapsed={g.collapsed}
          class:dragging={dragStarted && dragGroupId === g.id}
          class:drop-target={dragStarted && drop?.kind === "group" && drop.groupId === g.id}
          data-group-id={g.id}
          style="--group-color: {groupColor(g.color)}"
          title={`${g.collapsed ? "Show" : "Hide"} the group's tabs (right-click to rename or recolor)`}
          onclick={() => {
            if (!swallowHeaderClick) setGroupCollapsed(g, !g.collapsed);
          }}
          oncontextmenu={(e) => {
            e.preventDefault();
            groupMenu = { x: e.clientX, y: e.clientY, group: g };
          }}
        >
          <span class="group-name">{g.name || "Unnamed group"}</span>
          {#if g.collapsed && stats}
            {#if stats.alert}<span class="group-alert" title="A tab in this group needs you"></span>{/if}
            <span class="group-count">{stats.count}</span>
          {/if}
          <svg class="group-chevron" viewBox="0 0 24 24" width="13" height="13" fill="none" stroke="currentColor" stroke-width="3" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
            <polyline points="6 9 12 15 18 9" />
          </svg>
        </button>
      {:else}
        {@const t = row.terminal}
        {#if lineBeforeCard(t)}
          <div class="drop-indicator" style="margin-left: {4 + (depths.get(t.id) ?? 0) * 16}px"></div>
        {/if}
        <TerminalCard
          terminal={t}
          active={t.id === $activeId}
          dragging={dragId === t.id && dragStarted}
          depth={depths.get(t.id) ?? 0}
          hasChildren={parentIds.has(t.id)}
          collapsed={$collapsedTabs.has(t.id)}
          groupColor={groupOf.has(t.id) ? groupColor(groupOf.get(t.id)!.color) : null}
          dropInto={dragStarted && drop?.kind === "into" && drop.id === t.id}
          onToggleCollapse={() => toggleCollapsedTab(t.id)}
          onSelect={() => selectTerminal(t.id)}
          onRequestClose={() => onRequestClose(t.id)}
          onContextMenu={(e) => (menu = { x: e.clientX, y: e.clientY, terminal: t })}
        />
      {/if}
    {/each}
    {#if dragStarted && drop?.kind === "before" && drop.beforeId === null}
      <div class="drop-indicator"></div>
    {/if}
  </div>
  <div class="sidebar-footer">
    <div class="footer-actions">
      <button
        class="new-terminal-btn"
        title={`New terminal (${shortcut($platform, "⌘T", "Ctrl+Shift+T")})`}
        aria-label="New terminal"
        onclick={handleNew}
      >
        <svg viewBox="0 0 24 24" width="14" height="14" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
          <polyline points="5 8 9 12 5 16" /><line x1="12" y1="16" x2="19" y2="16" />
        </svg>
        <span class="footer-label">New terminal</span>
      </button>
      <button
        class="new-terminal-btn browser-btn"
        title="New browser tab"
        aria-label="New browser tab"
        onclick={handleNewBrowser}
      >
        <svg viewBox="0 0 24 24" width="14" height="14" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
          <circle cx="12" cy="12" r="9" /><line x1="3" y1="12" x2="21" y2="12" /><path d="M12 3a14 14 0 0 1 0 18a14 14 0 0 1 0-18" />
        </svg>
        <span class="footer-label">Browser</span>
      </button>
      <CustomTerminalMenu onManage={onManageShortcuts} />
    </div>
    <LinkButtons />
  </div>
  {#if menu}
    <TabContextMenu x={menu.x} y={menu.y} items={menuItems} onClose={() => (menu = null)} />
  {/if}
  {#if groupMenu}
    <TabContextMenu
      x={groupMenu.x}
      y={groupMenu.y}
      items={groupMenuItems}
      onClose={() => (groupMenu = null)}
    />
  {/if}
  {#if editor}
    <GroupEditor
      x={editor.x}
      y={editor.y}
      title={editor.title}
      name={editor.name}
      color={editor.color}
      onSave={editor.save}
      onClose={() => (editor = null)}
    />
  {/if}
  <div
    class="sidebar-resizer"
    class:active={resizing}
    onpointerdown={handleResizePointerDown}
    role="separator"
    aria-orientation="vertical"
    aria-label="Resize sidebar"
  ></div>
</aside>

<style>
  .sidebar-tools {
    display: flex;
    align-items: center;
    gap: 4px;
  }

  .icon-btn {
    -webkit-app-region: no-drag;
    width: 24px;
    height: 24px;
    border-radius: 5px;
    color: var(--fg-muted);
    display: inline-flex;
    align-items: center;
    justify-content: center;
    transition: background 0.12s, color 0.12s;
  }

  .icon-btn:hover {
    background: var(--bg-hover);
    color: var(--fg);
  }

  .drop-indicator {
    height: 2px;
    background: var(--accent);
    border-radius: 1px;
    margin: 1px 4px;
    pointer-events: none;
  }

  .group-header {
    -webkit-app-region: no-drag;
    display: flex;
    align-items: center;
    gap: 6px;
    width: 100%;
    margin: 6px 0 2px;
    padding: 4px 8px 4px 10px;
    border-radius: 6px;
    background: var(--group-color);
    color: #eef1f6;
    font-size: 12px;
    font-weight: 600;
    text-align: left;
    user-select: none;
    cursor: pointer;
    transition: filter 0.12s, box-shadow 0.12s;
  }

  .group-header:hover {
    filter: brightness(1.12);
  }

  .group-header.dragging {
    opacity: 0.45;
  }

  .group-header.drop-target {
    box-shadow: 0 0 0 2px var(--accent);
  }

  .group-name {
    flex: 1;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .group-count {
    font-size: 11px;
    font-weight: 500;
    opacity: 0.8;
    font-variant-numeric: tabular-nums;
  }

  .group-alert {
    width: 7px;
    height: 7px;
    border-radius: 50%;
    background: #e8b04a;
  }

  .group-chevron {
    flex-shrink: 0;
    opacity: 0.8;
    transition: transform 0.15s;
  }

  .group-header.collapsed .group-chevron {
    transform: rotate(-90deg);
  }

  .sidebar-resizer {
    position: absolute;
    top: 0;
    right: -2px;
    width: 4px;
    height: 100%;
    cursor: ew-resize;
    background: transparent;
    transition: background 0.12s;
    z-index: 20;
    -webkit-app-region: no-drag;
  }

  .sidebar-resizer:hover,
  .sidebar-resizer.active {
    background: var(--accent);
  }
</style>

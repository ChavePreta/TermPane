<script lang="ts">
  import { onMount, onDestroy } from "svelte";
  import { api } from "../api";
  import { terminals } from "../store";
  import { uiRequest } from "../uiRequests";
  import { dropTargetPaneId } from "../dragState";
  import { overlayCovers, onOverlayChange } from "../overlays";

  type Props = {
    paneId: string;
    terminalId: string;
    active: boolean;
    terminalActive: boolean;
    onFocus?: () => void;
  };

  let { paneId, terminalId, active, terminalActive, onFocus }: Props = $props();

  let terminal = $derived($terminals.find((t) => t.id === terminalId));
  let info = $derived(terminal?.panes.find((p) => p.id === paneId)?.browser ?? null);
  let isDropTarget = $derived($dropTargetPaneId === paneId);

  let address = $state("");
  let editing = $state(false);
  $effect(() => {
    if (!editing) address = info?.url === "about:blank" ? "" : (info?.url ?? "");
  });

  let surface: HTMLDivElement;
  let input: HTMLInputElement;

  // A fresh browser tab starts in the address bar.
  $effect(() => {
    if (terminalActive && active && input && (!info || info.url === "about:blank")) input.focus();
  });
  let resizeObs: ResizeObserver | null = null;
  let lastPlaced = "";
  let frame = 0;

  // The webview is native and drawn above the page: it follows the surface's
  // rect, and hides while this tab is hidden, a drag hovers it, or a TermPane
  // menu or dialog would land under it.
  function place() {
    frame = 0;
    if (!surface) return;
    const r = surface.getBoundingClientRect();
    const visible = terminalActive && !isDropTarget && r.width > 0 && r.height > 0 && !overlayCovers(r);
    const rect: [number, number, number, number] | null = visible
      ? [Math.round(r.left), Math.round(r.top), Math.round(r.width), Math.round(r.height)]
      : null;
    const key = JSON.stringify(rect);
    if (key === lastPlaced) return;
    lastPlaced = key;
    api.browserPlace(paneId, rect).catch((e) => {
      lastPlaced = "";
      console.error("browser place:", e);
    });
  }

  // A timer, not requestAnimationFrame: WebKit pauses frames while the window
  // is occluded, and the native view must still follow.
  function schedule() {
    if (!frame) frame = window.setTimeout(place, 0);
  }

  $effect(() => {
    void terminalActive;
    void isDropTarget;
    schedule();
  });

  let stopOverlayWatch: (() => void) | null = null;

  onMount(() => {
    resizeObs = new ResizeObserver(schedule);
    resizeObs.observe(surface);
    window.addEventListener("resize", schedule);
    stopOverlayWatch = onOverlayChange(schedule);
  });

  onDestroy(() => {
    stopOverlayWatch?.();
    resizeObs?.disconnect();
    window.removeEventListener("resize", schedule);
    if (frame) clearTimeout(frame);
    void api.browserPlace(paneId, null).catch(() => {});
  });

  function submit(e: SubmitEvent) {
    e.preventDefault();
    editing = false;
    api.browserNavigate(paneId, address).catch((err) => console.error("browser navigate:", err));
    void api.browserGo(paneId, "focus").catch(() => {});
  }

  const go = (action: "back" | "forward" | "reload") => (e: MouseEvent) => {
    e.stopPropagation();
    onFocus?.();
    api.browserGo(paneId, action).catch((err) => console.error(`browser ${action}:`, err));
  };

  function close(e: MouseEvent) {
    e.stopPropagation();
    uiRequest.set({ kind: "close", terminalId, paneId });
  }
</script>

<div
  class="browser-host"
  class:active
  class:is-drop-target={isDropTarget}
  data-pane-id={paneId}
  onclick={() => onFocus?.()}
  role="presentation"
>
  <div class="toolbar">
    <button class="tool-btn" title="Back" aria-label="Back" onclick={go("back")}>
      <svg viewBox="0 0 24 24" width="13" height="13" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><polyline points="15 18 9 12 15 6" /></svg>
    </button>
    <button class="tool-btn" title="Forward" aria-label="Forward" onclick={go("forward")}>
      <svg viewBox="0 0 24 24" width="13" height="13" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><polyline points="9 18 15 12 9 6" /></svg>
    </button>
    <button class="tool-btn" title="Reload" aria-label="Reload" onclick={go("reload")}>
      <svg viewBox="0 0 24 24" width="13" height="13" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><polyline points="23 4 23 10 17 10" /><path d="M20.49 15a9 9 0 1 1-2.12-9.36L23 10" /></svg>
    </button>
    <button
      class="tool-btn record"
      class:on={info?.debug}
      title={info?.debug
        ? "Debug mode on: console and network are being captured. Click to stop."
        : "Debug mode off. Click to capture console and network."}
      aria-label="Debug mode"
      aria-pressed={info?.debug ?? false}
      onclick={(e) => {
        e.stopPropagation();
        api.browserSetDebug(paneId, !info?.debug).catch((err) => console.error("browser debug:", err));
      }}
    >
      <svg viewBox="0 0 24 24" width="12" height="12" aria-hidden="true"><circle cx="12" cy="12" r="7" fill="currentColor" /></svg>
    </button>
    <form class="address" onsubmit={submit}>
      <input
        type="text"
        spellcheck="false"
        autocomplete="off"
        placeholder="Type a URL (localhost:5173, example.com)"
        title={info?.title ?? info?.url ?? ""}
        bind:this={input}
        bind:value={address}
        onfocus={(e) => {
          editing = true;
          onFocus?.();
          (e.currentTarget as HTMLInputElement).select();
        }}
        onblur={() => (editing = false)}
        onkeydown={(e) => {
          if (e.key === "Escape") {
            editing = false;
            (e.currentTarget as HTMLInputElement).blur();
          }
        }}
      />
    </form>
    <button class="tool-btn" title="Close pane" aria-label="Close pane" onclick={close}>
      <svg viewBox="0 0 24 24" width="13" height="13" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><line x1="18" y1="6" x2="6" y2="18" /><line x1="6" y1="6" x2="18" y2="18" /></svg>
    </button>
  </div>
  <div class="surface" bind:this={surface}>
    {#if !terminalActive || isDropTarget}
      <span class="hint">{info?.title ?? info?.url ?? ""}</span>
    {/if}
  </div>
</div>

<style>
  .browser-host {
    width: 100%;
    height: 100%;
    display: flex;
    flex-direction: column;
    background: var(--bg);
    box-sizing: border-box;
    border: 1px solid transparent;
    border-radius: 4px;
    transition: border-color 0.12s;
    position: relative;
    overflow: hidden;
  }

  .browser-host.active {
    border-color: var(--accent);
  }

  .browser-host.is-drop-target {
    border-color: var(--accent);
    border-style: dashed;
  }

  .toolbar {
    display: flex;
    align-items: center;
    gap: 4px;
    padding: 5px 6px;
    border-bottom: 1px solid var(--border);
    flex: none;
  }

  .tool-btn {
    height: 24px;
    min-width: 26px;
    padding: 0 5px;
    border-radius: 6px;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    color: var(--fg);
    background: var(--bg-elev-2);
    border: 1px solid var(--border);
    cursor: pointer;
    flex: none;
  }

  .tool-btn:hover {
    background: var(--bg-hover);
  }

  .address {
    flex: 1 1 auto;
    min-width: 0;
    display: flex;
  }

  .address input {
    flex: 1 1 auto;
    min-width: 0;
    height: 24px;
    padding: 0 8px;
    border-radius: 6px;
    border: 1px solid var(--border);
    background: var(--bg-elev-2);
    color: var(--fg);
    font-size: 12px;
    font-family: inherit;
    outline: none;
  }

  .address input:focus {
    border-color: var(--accent);
  }

  .record {
    color: var(--fg-faint);
    opacity: 0.6;
  }

  .record:hover {
    opacity: 1;
  }

  .record.on {
    color: #e5484d;
    opacity: 1;
    animation: recording 1.6s ease-in-out infinite;
  }

  @keyframes recording {
    50% {
      color: color-mix(in srgb, #e5484d 45%, transparent);
    }
  }

  .surface {
    flex: 1 1 auto;
    min-height: 0;
    display: flex;
    align-items: center;
    justify-content: center;
    background: var(--bg-elev-2, var(--bg));
  }

  .hint {
    color: var(--fg-faint);
    font-size: 12px;
    padding: 0 16px;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
</style>

<script lang="ts">
  import type { LayoutSnapshot, PaneSnapshot, TerminalSnapshot } from "../api";
  import { api } from "../api";

  type Props = { terminal: TerminalSnapshot };
  let { terminal }: Props = $props();

  let resuming = $state(false);

  // Panes in layout order (left to right, top to bottom).
  function leafIds(node: LayoutSnapshot): string[] {
    return node.type === "leaf" ? [node.id] : node.children.flatMap(leafIds);
  }

  let panes = $derived(
    leafIds(terminal.layout)
      .map((id) => terminal.panes.find((p) => p.id === id))
      .filter((p): p is PaneSnapshot => !!p),
  );

  const home = /^\/(Users|home)\/[^/]+/;
  const tidy = (path: string) => path.replace(home, "~");

  async function resume() {
    resuming = true;
    try {
      await api.resumeTerminal(terminal.id);
    } catch (e) {
      console.error("resumeTerminal:", e);
      resuming = false;
    }
  }
</script>

<div class="suspended-view">
  <div class="box">
    <div class="head">
      <div class="title">{terminal.label}</div>
      <div class="subtitle">Suspended — nothing runs in this tab until you resume it.</div>
    </div>

    <ul class="plan">
      {#each panes as pane, i (pane.id)}
        <li>
          {#if panes.length > 1}<span class="index">{i + 1}</span>{/if}
          {#if pane.browser}
            <div class="row">
              <span class="what">Browser</span>
              <span class="value mono">{pane.browser.url === "about:blank" ? "Empty page" : pane.browser.url}</span>
            </div>
            {#if pane.browser.title}
              <div class="row"><span class="what"></span><span class="value">{pane.browser.title}</span></div>
            {/if}
          {:else}
            <div class="row">
              <span class="what">Shell</span>
              <span class="value mono">{pane.cwd ? tidy(pane.cwd) : "Home directory"}</span>
            </div>
            {#if pane.resumeSession}
              <div class="row">
                <span class="what">Runs</span>
                <span class="value mono">claude --resume {pane.resumeSession}</span>
              </div>
            {:else if pane.lastCommand}
              <div class="row">
                <span class="what">Was running</span>
                <span class="value mono">{pane.lastCommand}</span>
              </div>
              <div class="row"><span class="what"></span><span class="note">Not restarted — run it again if you need it.</span></div>
            {/if}
          {/if}
        </li>
      {/each}
    </ul>

    <button class="resume" onclick={resume} disabled={resuming}>
      {resuming ? "Resuming…" : "Resume"}
    </button>
  </div>
</div>

<style>
  .suspended-view {
    position: absolute;
    inset: 0;
    display: flex;
    align-items: center;
    justify-content: center;
    background: var(--bg);
    overflow-y: auto;
    padding: 24px 16px;
  }

  .box {
    width: min(560px, 100%);
    display: flex;
    flex-direction: column;
    gap: 16px;
  }

  .head {
    display: flex;
    flex-direction: column;
    gap: 4px;
    text-align: center;
  }

  .title {
    font-size: 15px;
    font-weight: 600;
    color: var(--fg);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .subtitle {
    font-size: 12px;
    color: var(--fg-muted);
  }

  .plan {
    list-style: none;
    margin: 0;
    padding: 0;
    border: 1px solid var(--border);
    border-radius: 8px;
    background: var(--bg-elev-2);
  }

  .plan li {
    position: relative;
    display: flex;
    flex-direction: column;
    gap: 4px;
    padding: 10px 14px;
  }

  .plan li + li {
    border-top: 1px solid var(--border);
  }

  .index {
    position: absolute;
    top: 10px;
    right: 12px;
    font-size: 11px;
    color: var(--fg-faint);
  }

  .row {
    display: grid;
    grid-template-columns: 92px 1fr;
    gap: 10px;
    align-items: baseline;
    min-width: 0;
  }

  .what {
    font-size: 11px;
    text-transform: uppercase;
    letter-spacing: 0.04em;
    color: var(--fg-faint);
  }

  .value {
    min-width: 0;
    font-size: 12.5px;
    color: var(--fg);
    overflow-wrap: anywhere;
  }

  .mono {
    font-family: Menlo, Monaco, monospace;
    font-size: 11.5px;
  }

  .note {
    font-size: 11.5px;
    color: var(--fg-muted);
  }

  .resume {
    align-self: center;
    padding: 7px 22px;
    border-radius: 6px;
    background: var(--accent);
    color: #fff;
    font-weight: 600;
  }

  .resume:hover:not(:disabled) {
    filter: brightness(1.08);
  }

  .resume:disabled {
    opacity: 0.6;
  }
</style>

<script lang="ts">
  import { tick } from "svelte";
  import { shortcuts, saveShortcuts, type Shortcuts } from "../shortcuts";

  type Props = {
    open: boolean;
    onClose: () => void;
  };

  let { open, onClose }: Props = $props();

  type Row = {
    id: string;
    name: string;
    cwd: string;
    command: string;
    shell: string;
    kind: "terminal" | "browser";
    url: string;
  };

  let rows = $state<Row[]>([]);
  let selectedId = $state<string | null>(null);
  let saving = $state(false);
  let error = $state<string | null>(null);
  let nameInput = $state<HTMLInputElement | null>(null);

  let selectedIndex = $derived(rows.findIndex((r) => r.id === selectedId));
  let selected = $derived(selectedIndex >= 0 ? rows[selectedIndex] : null);

  $effect(() => {
    if (open) {
      // Built locally: reading `rows` back here would make this effect
      // depend on what it writes.
      const loaded: Row[] = $shortcuts.items.map((s) => ({
        id: s.id,
        name: s.name,
        cwd: s.cwd ?? "",
        command: s.command ?? "",
        shell: s.shell ?? "",
        kind: s.url ? "browser" : "terminal",
        url: s.url ?? "",
      }));
      rows = loaded;
      selectedId = loaded[0]?.id ?? null;
      error = null;
    }
  });

  function summary(r: Row): string {
    if (r.kind === "browser") return r.url.trim() || "No URL";
    return [r.cwd.trim(), r.command.trim()].filter(Boolean).join(" · ") || "Plain shell";
  }

  async function addRow() {
    const row: Row = {
      id: crypto.randomUUID(),
      name: "",
      cwd: "",
      command: "",
      shell: "",
      kind: "terminal",
      url: "",
    };
    rows = [...rows, row];
    selectedId = row.id;
    await tick();
    nameInput?.focus();
  }

  function removeSelected() {
    if (selectedIndex < 0) return;
    const i = selectedIndex;
    rows = rows.filter((_, j) => j !== i);
    selectedId = rows[Math.min(i, rows.length - 1)]?.id ?? null;
  }

  function move(delta: number) {
    const i = selectedIndex;
    const j = i + delta;
    if (i < 0 || j < 0 || j >= rows.length) return;
    const next = [...rows];
    [next[i], next[j]] = [next[j], next[i]];
    rows = next;
  }

  async function handleSave() {
    const unnamed = rows.find((r) => !r.name.trim());
    if (unnamed) {
      selectedId = unnamed.id;
      error = "Every shortcut needs a name.";
      await tick();
      nameInput?.focus();
      return;
    }
    saving = true;
    error = null;
    const payload: Shortcuts = {
      schemaVersion: 1,
      items: rows.map((r) => {
        const browser = r.kind === "browser";
        return {
          id: r.id,
          name: r.name.trim(),
          cwd: browser ? null : r.cwd.trim() || null,
          command: browser ? null : r.command.trim() || null,
          shell: browser ? null : r.shell.trim() || null,
          url: browser ? r.url.trim() || "about:blank" : null,
        };
      }),
    };
    try {
      await saveShortcuts(payload);
      onClose();
    } catch (e: unknown) {
      error = e instanceof Error ? e.message : String(e);
    } finally {
      saving = false;
    }
  }

  function handleKey(e: KeyboardEvent) {
    if (!open) return;
    if (e.key === "Escape") {
      e.preventDefault();
      onClose();
    }
  }
</script>

<svelte:window onkeydown={handleKey} />

{#if open}
  <div
    class="backdrop"
    onclick={onClose}
    onkeydown={(e) => e.key === "Escape" && onClose()}
    role="presentation"
  >
    <div
      class="dialog"
      role="dialog"
      tabindex="-1"
      aria-modal="true"
      aria-labelledby="shortcuts-title"
      onclick={(e) => e.stopPropagation()}
      onkeydown={(e) => e.stopPropagation()}
    >
      <header>
        <h2 id="shortcuts-title">Custom shortcuts</h2>
        <p class="hint">
          Open a terminal in a directory and/or run a command, or a browser tab on a URL,
          from the <strong>+ custom</strong> menu.
        </p>
      </header>

      <div class="body">
        <aside class="list-pane">
          <div class="list" role="listbox" aria-label="Shortcuts">
            {#each rows as row (row.id)}
              <button
                class="item"
                class:selected={row.id === selectedId}
                role="option"
                aria-selected={row.id === selectedId}
                onclick={() => (selectedId = row.id)}
              >
                <span class="kind-icon" aria-hidden="true">
                  {#if row.kind === "browser"}
                    <svg viewBox="0 0 24 24" width="14" height="14" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><circle cx="12" cy="12" r="9" /><line x1="3" y1="12" x2="21" y2="12" /><path d="M12 3a14 14 0 0 1 0 18a14 14 0 0 1 0-18" /></svg>
                  {:else}
                    <svg viewBox="0 0 24 24" width="14" height="14" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><polyline points="5 8 9 12 5 16" /><line x1="12" y1="16" x2="19" y2="16" /></svg>
                  {/if}
                </span>
                <span class="item-text">
                  <span class="item-name" class:untitled={!row.name.trim()}>{row.name.trim() || "Untitled"}</span>
                  <span class="item-summary">{summary(row)}</span>
                </span>
              </button>
            {/each}
            {#if rows.length === 0}
              <p class="empty">No shortcuts yet.</p>
            {/if}
          </div>
          <div class="list-actions">
            <button class="add" onclick={addRow}>+ Add shortcut</button>
            <button
              class="icon-btn"
              title="Move up"
              aria-label="Move up"
              disabled={selectedIndex <= 0}
              onclick={() => move(-1)}>↑</button
            >
            <button
              class="icon-btn"
              title="Move down"
              aria-label="Move down"
              disabled={selectedIndex < 0 || selectedIndex >= rows.length - 1}
              onclick={() => move(1)}>↓</button
            >
          </div>
        </aside>

        <section class="editor">
          {#if selected}
            <label class="field">
              <span class="label">Name</span>
              <input
                bind:this={nameInput}
                type="text"
                placeholder="e.g. API server"
                bind:value={selected.name}
              />
            </label>

            <div class="field">
              <span class="label">Opens</span>
              <div class="kind" role="radiogroup" aria-label="Opens">
                <button
                  type="button"
                  role="radio"
                  aria-checked={selected.kind === "terminal"}
                  class:selected={selected.kind === "terminal"}
                  onclick={() => selected && (selected.kind = "terminal")}
                >
                  Terminal
                </button>
                <button
                  type="button"
                  role="radio"
                  aria-checked={selected.kind === "browser"}
                  class:selected={selected.kind === "browser"}
                  onclick={() => selected && (selected.kind = "browser")}
                >
                  Browser
                </button>
              </div>
            </div>

            {#if selected.kind === "browser"}
              <label class="field">
                <span class="label">URL</span>
                <input type="text" class="mono" placeholder="localhost:5173 or github.com" bind:value={selected.url} />
              </label>
            {:else}
              <label class="field">
                <span class="label">Working directory <em>optional</em></span>
                <input type="text" class="mono" placeholder="~/Projetos/app" bind:value={selected.cwd} />
              </label>
              <label class="field">
                <span class="label">Startup command <em>optional</em></span>
                <input type="text" class="mono" placeholder="claude" bind:value={selected.command} />
              </label>
              <label class="field">
                <span class="label">Shell <em>optional</em></span>
                <input type="text" class="mono" placeholder="Your login shell, or e.g. /bin/bash" bind:value={selected.shell} />
              </label>
            {/if}

            <button class="remove" onclick={removeSelected}>Delete shortcut</button>
          {:else}
            <div class="placeholder">
              <p>Add a shortcut to get started.</p>
              <button class="btn-secondary" onclick={addRow}>+ Add shortcut</button>
            </div>
          {/if}
        </section>
      </div>

      <footer>
        {#if error}
          <p class="error">{error}</p>
        {/if}
        <div class="actions">
          <button class="btn-secondary" onclick={onClose} disabled={saving}>Cancel</button>
          <button class="btn-primary" onclick={handleSave} disabled={saving}>
            {saving ? "Saving…" : "Save"}
          </button>
        </div>
      </footer>
    </div>
  </div>
{/if}

<style>
  .backdrop {
    position: fixed;
    inset: 0;
    background: rgba(0, 0, 0, 0.5);
    display: flex;
    align-items: center;
    justify-content: center;
    z-index: 1000;
    padding: 16px;
  }

  .dialog {
    background: var(--bg-elev-2);
    border: 1px solid var(--border);
    border-radius: 10px;
    box-shadow: var(--shadow);
    width: min(820px, 100%);
    height: min(600px, 100%);
    display: flex;
    flex-direction: column;
    color: var(--fg);
    overflow: hidden;
  }

  header {
    padding: 20px 24px 14px;
    border-bottom: 1px solid var(--border);
    flex: none;
  }

  h2 {
    margin: 0 0 4px 0;
    font-size: 15px;
  }

  .hint {
    margin: 0;
    font-size: 12px;
    color: var(--fg-muted);
  }

  .body {
    flex: 1 1 auto;
    min-height: 0;
    display: flex;
  }

  .list-pane {
    width: 280px;
    flex: none;
    display: flex;
    flex-direction: column;
    border-right: 1px solid var(--border);
    min-height: 0;
  }

  .list {
    flex: 1 1 auto;
    min-height: 0;
    overflow-y: auto;
    padding: 8px;
    display: flex;
    flex-direction: column;
    gap: 2px;
  }

  .item {
    flex: none;
    display: flex;
    align-items: center;
    gap: 10px;
    padding: 8px 10px;
    border-radius: 6px;
    text-align: left;
    color: var(--fg);
    transition: background 0.12s;
  }

  .item:hover {
    background: var(--bg-hover);
  }

  .item.selected {
    background: var(--bg-active);
  }

  .kind-icon {
    flex: none;
    display: inline-flex;
    color: var(--fg-muted);
  }

  .item-text {
    min-width: 0;
    display: flex;
    flex-direction: column;
    gap: 2px;
  }

  .item-name,
  .item-summary {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .item-name {
    font-size: 13px;
    font-weight: 500;
  }

  .item-name.untitled {
    color: var(--fg-faint);
    font-style: italic;
    font-weight: 400;
  }

  .item-summary {
    font-size: 11px;
    color: var(--fg-muted);
    font-family: ui-monospace, SFMono-Regular, Menlo, monospace;
  }

  .list-actions {
    flex: none;
    display: flex;
    gap: 6px;
    padding: 8px;
    border-top: 1px solid var(--border);
  }

  .add {
    flex: 1;
    padding: 7px 10px;
    border: 1px dashed var(--border);
    border-radius: 6px;
    color: var(--fg-muted);
    font-size: 13px;
    transition: background 0.12s, color 0.12s, border-color 0.12s;
  }

  .add:hover {
    background: var(--bg-hover);
    color: var(--fg);
    border-color: var(--accent);
  }

  .icon-btn {
    flex: none;
    width: 32px;
    border: 1px solid var(--border);
    border-radius: 6px;
    color: var(--fg-muted);
    font-size: 13px;
    transition: background 0.12s, color 0.12s;
  }

  .icon-btn:hover:not(:disabled) {
    background: var(--bg-hover);
    color: var(--fg);
  }

  .editor {
    flex: 1 1 auto;
    min-width: 0;
    overflow-y: auto;
    padding: 20px 24px;
    display: flex;
    flex-direction: column;
    gap: 16px;
    background: var(--bg);
  }

  .field {
    display: flex;
    flex-direction: column;
    gap: 6px;
  }

  .label {
    font-size: 12px;
    font-weight: 500;
    color: var(--fg-muted);
  }

  .label em {
    font-style: normal;
    font-weight: 400;
    color: var(--fg-faint);
    margin-left: 4px;
  }

  input[type="text"] {
    width: 100%;
    box-sizing: border-box;
    background: var(--bg-elev-2);
    border: 1px solid var(--border);
    border-radius: 6px;
    padding: 8px 10px;
    color: var(--fg);
    font-family: inherit;
    font-size: 13px;
    outline: none;
    transition: border-color 0.12s;
  }

  input.mono {
    font-family: ui-monospace, SFMono-Regular, Menlo, monospace;
    font-size: 12px;
  }

  input[type="text"]:focus {
    border-color: var(--accent);
  }

  .kind {
    display: inline-flex;
    align-self: flex-start;
    border: 1px solid var(--border);
    border-radius: 6px;
    overflow: hidden;
  }

  .kind button {
    padding: 6px 16px;
    font-size: 12px;
    color: var(--fg-muted);
    background: transparent;
  }

  .kind button + button {
    border-left: 1px solid var(--border);
  }

  .kind button.selected {
    background: var(--bg-active);
    color: var(--fg);
  }

  .remove {
    align-self: flex-start;
    margin-top: auto;
    padding: 4px 0;
    color: var(--fg-muted);
    font-size: 12px;
    transition: color 0.12s;
  }

  .remove:hover {
    color: var(--danger);
  }

  .placeholder {
    margin: auto;
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: 10px;
    color: var(--fg-muted);
    font-size: 13px;
  }

  .placeholder p {
    margin: 0;
  }

  .empty {
    margin: 0;
    padding: 8px 10px;
    font-size: 12px;
    color: var(--fg-faint);
  }

  footer {
    flex: none;
    display: flex;
    align-items: center;
    gap: 12px;
    padding: 12px 24px;
    border-top: 1px solid var(--border);
  }

  .error {
    margin: 0;
    color: var(--danger);
    font-size: 12px;
  }

  .actions {
    margin-left: auto;
    display: flex;
    gap: 8px;
  }

  .btn-secondary,
  .btn-primary {
    padding: 7px 14px;
    border-radius: 6px;
    font-size: 13px;
    font-weight: 500;
    transition: background 0.12s, opacity 0.12s;
  }

  .btn-secondary {
    background: var(--bg-hover);
    color: var(--fg);
  }

  .btn-secondary:hover:not(:disabled) {
    background: var(--bg-active);
  }

  .btn-primary {
    background: var(--accent);
    color: #fff;
  }

  .btn-primary:hover:not(:disabled) {
    filter: brightness(1.08);
  }

  button:disabled {
    opacity: 0.5;
    cursor: not-allowed;
  }

  @media (max-width: 640px) {
    .body {
      flex-direction: column;
    }

    .list-pane {
      width: auto;
      max-height: 40%;
      border-right: none;
      border-bottom: 1px solid var(--border);
    }
  }
</style>

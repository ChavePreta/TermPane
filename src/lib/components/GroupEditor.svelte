<script lang="ts">
  import { untrack } from "svelte";
  import { GROUP_COLORS } from "../tabGroups";

  type Props = {
    x: number;
    y: number;
    title: string;
    name: string;
    color: string;
    onSave: (name: string, color: string) => void;
    onClose: () => void;
  };

  let { x, y, title, name, color, onSave, onClose }: Props = $props();

  let draftName = $state(untrack(() => name));
  let draftColor = $state(untrack(() => color));
  let panelEl: HTMLDivElement | null = $state(null);
  let inputEl: HTMLInputElement | null = $state(null);

  let left = $derived(Math.max(8, Math.min(x, window.innerWidth - 248)));
  let top = $derived(Math.max(8, Math.min(y, window.innerHeight - 170)));

  $effect(() => {
    inputEl?.focus();
    inputEl?.select();
  });

  function save() {
    onSave(draftName.trim(), draftColor);
    onClose();
  }

  function handleKey(e: KeyboardEvent) {
    if (e.key === "Escape") {
      e.preventDefault();
      e.stopPropagation();
      onClose();
    } else if (e.key === "Enter") {
      e.preventDefault();
      save();
    }
  }

  function handlePointerDown(e: PointerEvent) {
    if (panelEl && e.target instanceof Node && !panelEl.contains(e.target)) onClose();
  }

  $effect(() => {
    document.addEventListener("pointerdown", handlePointerDown, true);
    return () => document.removeEventListener("pointerdown", handlePointerDown, true);
  });
</script>

<div
  class="group-editor"
  role="dialog"
  aria-label={title}
  tabindex="-1"
  bind:this={panelEl}
  style="left: {left}px; top: {top}px"
  onkeydown={handleKey}
>
  <div class="title">{title}</div>
  <input
    bind:this={inputEl}
    bind:value={draftName}
    placeholder="Group name"
    maxlength="60"
    spellcheck="false"
  />
  <div class="swatches" role="radiogroup" aria-label="Group color">
    {#each GROUP_COLORS as c (c.key)}
      <button
        class="swatch"
        class:selected={draftColor === c.key}
        style="--swatch: {c.value}"
        title={c.label}
        aria-label={c.label}
        role="radio"
        aria-checked={draftColor === c.key}
        onclick={() => (draftColor = c.key)}
      ></button>
    {/each}
  </div>
  <div class="actions">
    <button class="btn" onclick={onClose}>Cancel</button>
    <button class="btn primary" onclick={save}>Done</button>
  </div>
</div>

<style>
  .group-editor {
    position: fixed;
    z-index: 950;
    width: 240px;
    padding: 10px;
    display: flex;
    flex-direction: column;
    gap: 9px;
    background: var(--bg-elev-2);
    border: 1px solid var(--border);
    border-radius: 8px;
    box-shadow: var(--shadow);
    -webkit-app-region: no-drag;
  }

  .title {
    font-size: 11px;
    font-weight: 600;
    color: var(--fg-muted);
  }

  input {
    width: 100%;
    padding: 5px 7px;
    border-radius: 5px;
    border: 1px solid var(--border);
    background: var(--bg);
    color: var(--fg);
    font: inherit;
    outline: none;
  }

  input:focus {
    border-color: var(--accent);
  }

  .swatches {
    display: grid;
    grid-template-columns: repeat(5, 1fr);
    gap: 6px;
  }

  .swatch {
    height: 22px;
    border-radius: 5px;
    background: var(--swatch);
    border: 2px solid transparent;
    cursor: pointer;
  }

  .swatch.selected {
    border-color: var(--fg);
  }

  .actions {
    display: flex;
    justify-content: flex-end;
    gap: 6px;
  }

  .btn {
    padding: 4px 10px;
    border-radius: 5px;
    font-size: 12px;
    color: var(--fg);
    border: 1px solid var(--border);
  }

  .btn:hover {
    background: var(--bg-hover);
  }

  .btn.primary {
    background: var(--accent);
    border-color: var(--accent);
    color: #fff;
  }
</style>

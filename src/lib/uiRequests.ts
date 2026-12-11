import { writable } from "svelte/store";

/**
 * Requests from deep components (a pane's ⋯ menu) for UI owned by the page:
 * the close and suspend confirmations. `+page.svelte` handles each one and
 * resets the store to null.
 */
export type UiRequest =
  | { kind: "close"; terminalId: string; paneId: string }
  // Asks first when something is still running in those tabs.
  | { kind: "suspend"; terminalIds: string[] };

export const uiRequest = writable<UiRequest | null>(null);

// Browser panes are native webviews drawn above the whole page, so any menu,
// popover or dialog of TermPane would sit under them. A browser pane steps
// aside while one of these overlaps it.
const SELECTOR = '[role="dialog"], [role="menu"]';

/** Whether a TermPane menu or dialog currently overlaps `rect`. */
export function overlayCovers(rect: DOMRect): boolean {
  for (const el of document.querySelectorAll(SELECTOR)) {
    const o = el.getBoundingClientRect();
    if (o.width === 0 || o.height === 0) continue;
    if (o.left < rect.right && rect.left < o.right && o.top < rect.bottom && rect.top < o.bottom) return true;
  }
  return false;
}

const listeners = new Set<() => void>();
let observer: MutationObserver | null = null;

/** Calls `cb` whenever the page's DOM changes (an overlay may have come or
 * gone). Returns the unsubscribe function. */
export function onOverlayChange(cb: () => void): () => void {
  listeners.add(cb);
  if (!observer) {
    observer = new MutationObserver(() => listeners.forEach((l) => l()));
    observer.observe(document.body, { childList: true, subtree: true });
  }
  return () => {
    listeners.delete(cb);
    if (listeners.size === 0) {
      observer?.disconnect();
      observer = null;
    }
  };
}

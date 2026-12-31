// Overlay windows (dock, toast): no native tooltips. WebView2 shows a `title` in its own top-most window, which
// flashed as a dark box at the screen edge each time the dock re-rendered or slid away under it (#32). Every
// `title` is moved to `data-tip` (and an accessible name / description), and shown by this label, drawn inside
// the page: it goes away with the dock and never opens a window.

const DELAY_MS = 600;
const GAP = 8;

/** The name / description each element got here, to take back when its title changes or goes. */
const added = new WeakMap<Element, [attr: string, value: string]>();

/**
 * Name from the title when the element has none, else a description (title's own accessibility mapping).
 * The title stays as "" (which shows no native tooltip): React later taking it away is then a change the observer
 * sees, and the label goes with it. An attribute already gone reported nothing, so old text stayed.
 */
function moveTitle(el: Element): void {
  const title = el.getAttribute("title");
  const [attr, value] = added.get(el) ?? [];
  if (attr && el.getAttribute(attr) === value) el.removeAttribute(attr);
  added.delete(el);
  if (!title) return el.removeAttribute("data-tip");
  el.setAttribute("title", "");
  el.setAttribute("data-tip", title);
  const own = el.getAttribute("aria-label");
  if (own === title) return;
  const to = own === null && !el.textContent?.trim() ? "aria-label" : "aria-description";
  el.setAttribute(to, title);
  added.set(el, [to, title]);
}

export function installTooltips(): () => void {
  // An empty title is one already moved (the node was re-inserted): left alone.
  const scan = (root: Element) => {
    if (root.getAttribute("title")) moveTitle(root);
    root.querySelectorAll('[title]:not([title=""])').forEach(moveTitle);
  };
  scan(document.body);
  const observer = new MutationObserver((records) => {
    // Attributes first, each element once: a title moved here reads "" and must not be taken for a cleared one.
    const changed = new Set<Element>();
    for (const r of records) if (r.type === "attributes") changed.add(r.target as Element);
    changed.forEach(moveTitle);
    for (const r of records) r.addedNodes.forEach((n) => n instanceof Element && scan(n));
    observer.takeRecords(); // our own writes
  });
  observer.observe(document.body, { subtree: true, childList: true, attributes: true, attributeFilter: ["title"] });

  const tip = document.createElement("div");
  tip.className = "lb-tip";
  tip.setAttribute("role", "tooltip");
  tip.hidden = true;
  document.body.append(tip);
  let timer = 0;
  let current: HTMLElement | null = null;

  const hide = () => {
    window.clearTimeout(timer);
    current = null;
    tip.hidden = true;
  };
  const show = (el: HTMLElement) => {
    // Gone, or the dock slid away meanwhile.
    if (!el.isConnected || !el.dataset.tip || document.documentElement.dataset.hidden === "true") return;
    tip.textContent = el.dataset.tip;
    tip.hidden = false;
    const r = el.getBoundingClientRect();
    const t = tip.getBoundingClientRect();
    // Above the element (toward the screen centre for a bottom dock), below when there is no room.
    const top = r.top - t.height - GAP >= 0 ? r.top - t.height - GAP : r.bottom + GAP;
    const left = Math.min(Math.max(4, r.left + r.width / 2 - t.width / 2), window.innerWidth - t.width - 4);
    tip.style.transform = `translate(${Math.round(left)}px, ${Math.round(top)}px)`;
  };
  const over = (e: PointerEvent) => {
    const el = (e.target as Element | null)?.closest?.<HTMLElement>("[data-tip]") ?? null;
    if (el === current) return;
    hide();
    // Dock icons already show their name in the magnifier's label.
    if (!el || el.closest("[data-mag]")) return;
    current = el;
    timer = window.setTimeout(() => show(el), DELAY_MS);
  };
  document.addEventListener("pointerover", over, true);
  document.addEventListener("pointerdown", hide, true);
  document.addEventListener("wheel", hide, { capture: true, passive: true });
  document.documentElement.addEventListener("pointerleave", hide);
  window.addEventListener("blur", hide);
  return () => {
    observer.disconnect();
    hide();
    tip.remove();
    document.removeEventListener("pointerover", over, true);
    document.removeEventListener("pointerdown", hide, true);
    document.removeEventListener("wheel", hide, { capture: true });
    document.documentElement.removeEventListener("pointerleave", hide);
    window.removeEventListener("blur", hide);
  };
}

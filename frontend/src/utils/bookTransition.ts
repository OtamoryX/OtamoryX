import { getScrollBehavior } from "@/utils/motion";

const PAGE_READY_EVENT = "otamoryx:reader-page-ready";
type Opening = {
  layer: HTMLElement;
  backdrop: HTMLElement;
  animations: Animation[];
  timer: number;
  startedAt: number;
  fading: boolean;
};
let active: Opening | null = null;
const clear = (opening: Opening) => {
  window.clearTimeout(opening.timer);
  opening.animations.forEach((animation) => animation.cancel());
  opening.layer.remove();
  opening.backdrop.remove();
  if (active === opening) {
    active = null;
    window.removeEventListener(PAGE_READY_EVENT, finish);
  }
};
const finish = () => {
  const opening = active;
  if (!opening || opening.fading) return;
  const remaining = 320 - (performance.now() - opening.startedAt);
  if (remaining > 0) {
    window.clearTimeout(opening.timer);
    opening.timer = window.setTimeout(finish, remaining);
    return;
  }
  opening.fading = true;
  window.clearTimeout(opening.timer);
  window.removeEventListener(PAGE_READY_EVENT, finish);
  const page = document.querySelector<HTMLImageElement>('.reader-content img[alt^="第 "]');
  const pageRect = page?.getBoundingClientRect();
  if (page?.complete && page.naturalWidth > 0 && pageRect && pageRect.width > 0 && pageRect.height > 0) {
    const originLeft = Number.parseFloat(opening.layer.style.left);
    const originTop = Number.parseFloat(opening.layer.style.top);
    const originWidth = Number.parseFloat(opening.layer.style.width);
    const originHeight = Number.parseFloat(opening.layer.style.height);
    const target = `translate(${pageRect.left + pageRect.width / 2 - originLeft - originWidth / 2}px,${pageRect.top + pageRect.height / 2 - originTop - originHeight / 2}px) scale(${pageRect.width / originWidth},${pageRect.height / originHeight})`;
    const align = opening.layer.animate([
      { transform: getComputedStyle(opening.layer).transform },
      { transform: target },
    ], { duration: 160, easing: 'cubic-bezier(0.22, 1, 0.36, 1)', fill: 'forwards' });
    opening.animations.push(align);
    void align.finished.catch(() => {}).then(() => {
      if (active !== opening) return;
      fadeOpening(opening);
    });
    return;
  }
  fadeOpening(opening);
};
const fadeOpening = (opening: Opening) => {
  const fade = opening.layer.animate([{ opacity: 1 }, { opacity: 0 }], {
    duration: 180, easing: "cubic-bezier(0.22, 1, 0.36, 1)", fill: "forwards",
  });
  const backdropFade = opening.backdrop.animate([{ opacity: 0.86 }, { opacity: 0 }], {
    duration: 220, easing: "ease-out", fill: "forwards",
  });
  opening.animations.push(fade, backdropFade);
  void Promise.allSettled([fade.finished, backdropFade.finished]).then(() => clear(opening));
};

/** Visual only: returns a cancellation handle owned by this navigation, never delays it. */
export const startBookOpen = (cover?: HTMLElement | null): (() => void) => {
  const noop = () => {};
  if (typeof window === "undefined" || getScrollBehavior() === "auto") return noop;
  if (!cover || typeof cover.animate !== "function") return noop;
  const image = cover.querySelector("img");
  const rect = cover.getBoundingClientRect();
  if (!image?.currentSrc || rect.width < 1 || rect.height < 1 || rect.bottom <= 0 || rect.top >= innerHeight || rect.right <= 0 || rect.left >= innerWidth) return noop;
  // A body-level clone must not reveal pixels clipped by a carousel/viewport.
  if (rect.top < 0 || rect.left < 0 || rect.bottom > innerHeight || rect.right > innerWidth) return noop;
  for (let ancestor = cover.parentElement; ancestor; ancestor = ancestor.parentElement) {
    const style = getComputedStyle(ancestor);
    const bounds = ancestor.getBoundingClientRect();
    if (/(auto|scroll|hidden|clip)/.test(style.overflowX) && (rect.left < bounds.left - 1 || rect.right > bounds.right + 1)) return noop;
    if (/(auto|scroll|hidden|clip)/.test(style.overflowY) && (rect.top < bounds.top - 1 || rect.bottom > bounds.bottom + 1)) return noop;
  }
  if (active) clear(active);
  const radius = Number.parseFloat(getComputedStyle(cover).borderTopLeftRadius) || 6;
  const backdrop = document.createElement("div");
  backdrop.setAttribute("aria-hidden", "true");
  backdrop.style.cssText = "position:fixed;inset:0;z-index:59;background:#000;opacity:0;pointer-events:none";
  const layer = document.createElement("div");
  layer.setAttribute("aria-hidden", "true");
  layer.style.cssText = `position:fixed;z-index:60;pointer-events:none;left:${rect.left}px;top:${rect.top}px;width:${rect.width}px;height:${rect.height}px;border-radius:${radius}px;overflow:hidden;box-shadow:0 24px 60px rgba(0,0,0,.45)`;
  const clone = document.createElement("img");
  clone.src = image.currentSrc;
  clone.alt = "";
  clone.style.cssText = "width:100%;height:100%;object-fit:cover;display:block";
  layer.append(clone);
  document.body.append(backdrop, layer);
  const scale = Math.min(Math.min(innerHeight * 0.88, innerHeight - 96) / rect.height, innerWidth * 0.92 / rect.width);
  const dx = innerWidth / 2 - (rect.left + rect.width / 2);
  const dy = innerHeight / 2 - (rect.top + rect.height / 2);
  const animations = [
    backdrop.animate([{ opacity: 0 }, { opacity: 0.86 }], { duration: 240, easing: "ease-out", fill: "forwards" }),
    layer.animate([
      { transform: "translate(0,0) scale(1)", borderRadius: `${radius}px` },
      { transform: `translate(${dx}px,${dy}px) scale(${scale})`, borderRadius: `${radius / scale}px` },
    ], { duration: 320, easing: "cubic-bezier(0.22, 1, 0.36, 1)", fill: "forwards" }),
  ];
  const opening: Opening = { layer, backdrop, animations, timer: window.setTimeout(finish, 1400), startedAt: performance.now(), fading: false };
  active = opening;
  window.addEventListener(PAGE_READY_EVENT, finish, { once: true });
  return () => clear(opening);
};
export const cancelBookOpen = () => { if (active) clear(active); };
export const notifyReaderPageReady = () => {
  if (typeof window !== "undefined") window.dispatchEvent(new Event(PAGE_READY_EVENT));
};

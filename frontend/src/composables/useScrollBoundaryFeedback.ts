import { onActivated, onDeactivated, onMounted, onUnmounted, type Ref } from "vue";
import { getScrollBehavior } from "@/utils/motion";

/** Passive wheel feedback: never cancels native scrolling or implements physics for it. */
export function useScrollBoundaryFeedback(surface: Ref<HTMLElement | null>) {
  let animation: Animation | null = null;
  let lastImpulse = 0;
  let listening = false;
  const onWheel = (event: WheelEvent) => {
    const element = surface.value;
    if (/Apple/.test(navigator.vendor) && /Safari/.test(navigator.userAgent) && !/Chrome|Chromium/.test(navigator.userAgent)) return;
    if (!element || event.ctrlKey || event.deltaY <= 0 || Math.abs(event.deltaX) > Math.abs(event.deltaY)) return;
    if (getScrollBehavior() === "auto" || typeof element.animate !== "function") return;
    if (!(event.target instanceof Node) || !element.contains(event.target)) return;
    // A nested scroller owns its boundary; don't bounce the whole bookcase for it.
    let node = event.target instanceof Element ? event.target : event.target.parentElement;
    while (node && node !== element) {
      const style = getComputedStyle(node);
      if (/(auto|scroll)/.test(style.overflowY) && node.scrollHeight > node.clientHeight + 1) return;
      node = node.parentElement;
    }
    const scrolling = document.scrollingElement ?? document.documentElement;
    if (!scrolling || scrolling.scrollHeight <= window.innerHeight + 2) return;
    if (scrolling.scrollTop + window.innerHeight < scrolling.scrollHeight - 2) return;
    const now = performance.now();
    if (now - lastImpulse < 560) return;
    lastImpulse = now;
    animation?.cancel();
    const distance = Math.min(10, Math.max(4, event.deltaY * 0.06));
    const current = element.animate([
      { translate: "0 0", offset: 0 },
      { translate: `0 -${distance}px`, offset: 0.22, easing: "cubic-bezier(0.22, 1, 0.36, 1)" },
      { translate: "0 1px", offset: 0.66, easing: "ease-out" },
      { translate: "0 0", offset: 1 },
    ], { duration: 480, easing: "cubic-bezier(0.22, 1, 0.36, 1)" });
    animation = current;
    void current.finished.catch(() => {}).then(() => { if (animation === current) animation = null; });
  };
  const attach = () => {
    if (listening) return;
    window.addEventListener("wheel", onWheel, { passive: true });
    listening = true;
  };
  const detach = () => {
    window.removeEventListener("wheel", onWheel);
    listening = false;
    animation?.cancel();
    animation = null;
  };
  onMounted(attach);
  onActivated(attach);
  onDeactivated(detach);
  onUnmounted(detach);
}

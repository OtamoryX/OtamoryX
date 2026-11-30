/** Resolve at interaction time so a changed OS preference applies immediately. */
export const getScrollBehavior = (): ScrollBehavior =>
  typeof window !== "undefined" &&
  typeof window.matchMedia === "function" &&
  window.matchMedia("(prefers-reduced-motion: reduce)").matches
    ? "auto"
    : "smooth";

// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { getScrollBehavior } from "./motion";

afterEach(() => vi.unstubAllGlobals());

describe("user-triggered scroll motion", () => {
  it("uses native smooth scrolling when motion is allowed", () => {
    vi.stubGlobal("matchMedia", vi.fn().mockReturnValue({ matches: false }));
    expect(getScrollBehavior()).toBe("smooth");
  });
  it("uses immediate scrolling when reduced motion is enabled", () => {
    vi.stubGlobal("matchMedia", vi.fn().mockReturnValue({ matches: true }));
    expect(getScrollBehavior()).toBe("auto");
  });
  it("reads a changed preference at each interaction", () => {
    const preference = { matches: false };
    vi.stubGlobal("matchMedia", vi.fn().mockReturnValue(preference));
    expect(getScrollBehavior()).toBe("smooth");
    preference.matches = true;
    expect(getScrollBehavior()).toBe("auto");
  });
});

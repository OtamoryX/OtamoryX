// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cancelBookOpen, notifyReaderPageReady, startBookOpen } from "./bookTransition";

const animation = () => ({ finished: Promise.resolve(), cancel: vi.fn() });
let animate: ReturnType<typeof vi.fn>;

const makeCover = (id = "sample-book") => {
  const cover = document.createElement("div");
  cover.dataset.bookId = id;
  const image = document.createElement("img");
  Object.defineProperty(image, "currentSrc", { value: "blob:sample-cover" });
  cover.append(image);
  cover.getBoundingClientRect = () =>
    ({ left: 100, top: 120, right: 300, bottom: 420, width: 200, height: 300 }) as DOMRect;
  document.body.append(cover);
  return cover;
};

beforeEach(() => {
  animate = vi.fn(animation);
  Object.defineProperty(HTMLElement.prototype, "animate", { configurable: true, value: animate });
  vi.stubGlobal("CSS", { escape: (value: string) => value });
  vi.stubGlobal("matchMedia", vi.fn().mockReturnValue({ matches: false }));
});
afterEach(() => {
  cancelBookOpen();
  document.body.innerHTML = "";
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
  Reflect.deleteProperty(HTMLElement.prototype, "animate");
});

describe("cover-to-page transition", () => {
  it("clones the cover, animates it to the reading area and removes it on readiness", async () => {
    const cover = makeCover();
    startBookOpen(cover);
    const overlays = [...document.body.querySelectorAll<HTMLElement>("div")].filter(
      (node) => node.style.zIndex === "60",
    );
    expect(overlays).toHaveLength(1);
    expect(overlays[0]!.querySelector("img")!.getAttribute("src")).toBe("blob:sample-cover");
    expect(animate).toHaveBeenCalled();
    const now = performance.now();
    vi.spyOn(performance, "now").mockReturnValue(now + 400);
    notifyReaderPageReady();
    await new Promise((resolve) => setTimeout(resolve, 0));
    expect(
      [...document.body.querySelectorAll<HTMLElement>("div")].filter(
        (node) => node.style.zIndex === "60",
      ),
    ).toHaveLength(0);
  });

  it("never blocks opening when motion is reduced or the cover is unavailable", () => {
    const cover = makeCover();
    vi.stubGlobal("matchMedia", vi.fn().mockReturnValue({ matches: true }));
    startBookOpen(cover);
    vi.stubGlobal("matchMedia", vi.fn().mockReturnValue({ matches: false }));
    startBookOpen(null);
    expect(animate).not.toHaveBeenCalled();
  });

  it("an obsolete navigation cancellation cannot remove a newer opening", () => {
    const first = makeCover("first");
    const second = makeCover("second");
    const cancelFirst = startBookOpen(first);
    const cancelSecond = startBookOpen(second);
    cancelFirst();
    expect([...document.body.querySelectorAll<HTMLElement>("div")].filter((node) => node.style.zIndex === "60")).toHaveLength(1);
    cancelSecond();
    expect([...document.body.querySelectorAll<HTMLElement>("div")].filter((node) => node.style.zIndex === "60")).toHaveLength(0);
  });

  it("uses the exact supplied cover even when two cards have the same archive identity", () => {
    makeCover();
    const clicked = makeCover();
    clicked.getBoundingClientRect = () => ({ left: 420, top: 360, right: 620, bottom: 660, width: 200, height: 300 }) as DOMRect;
    startBookOpen(clicked);
    const layer = [...document.body.querySelectorAll<HTMLElement>("div")].find((node) => node.style.zIndex === "60");
    expect(layer?.style.left).toBe("420px");
    expect(layer?.style.top).toBe("360px");
  });

  it("keeps fading layers cancellable when returning before the fade finishes", () => {
    const cover = makeCover();
    startBookOpen(cover);
    const now = performance.now();
    vi.spyOn(performance, "now").mockReturnValue(now + 400);
    notifyReaderPageReady();
    cancelBookOpen();
    expect([...document.body.querySelectorAll<HTMLElement>("div")].filter((node) => node.style.zIndex === "60")).toHaveLength(0);
  });

  it("can be cancelled without leaving overlays behind", () => {
    const cover = makeCover();
    startBookOpen(cover);
    cancelBookOpen();
    expect(
      [...document.body.querySelectorAll<HTMLElement>("div")].filter(
        (node) => node.style.zIndex === "60",
      ),
    ).toHaveLength(0);
    cancelBookOpen();
  });
});

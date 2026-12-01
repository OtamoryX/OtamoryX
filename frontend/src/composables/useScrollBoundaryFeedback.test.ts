// @vitest-environment jsdom
import { mount } from "@vue/test-utils";
import { defineComponent, h, KeepAlive, nextTick, ref } from "vue";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { useScrollBoundaryFeedback } from "./useScrollBoundaryFeedback";

const animate = vi.fn<(frames: Keyframe[], options?: KeyframeAnimationOptions) => { finished: Promise<void>; cancel: ReturnType<typeof vi.fn> }>(() => ({ finished: Promise.resolve(), cancel: vi.fn() }));

const Harness = defineComponent({
  setup() {
    const surface = ref<HTMLElement | null>(null);
    useScrollBoundaryFeedback(surface);
    return () => h("main", { ref: surface, class: "surface" }, [h("span", { class: "inner" }, "内容")]);
  },
});

const setPageGeometry = (atBottom: boolean) => {
  for (const node of [document.documentElement, document.body]) {
    Object.defineProperties(node, {
      scrollHeight: { configurable: true, value: 2000 },
      scrollTop: { configurable: true, value: atBottom ? 1200 : 200 },
    });
  }
  Object.defineProperty(window, "innerHeight", { configurable: true, value: 800 });
};

beforeEach(() => {
  animate.mockClear();
  Object.defineProperty(HTMLElement.prototype, "animate", { configurable: true, value: animate });
  vi.stubGlobal("matchMedia", vi.fn().mockReturnValue({ matches: false }));
  vi.stubGlobal("performance", { now: () => 10_000 });
});
afterEach(() => {
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
  Reflect.deleteProperty(HTMLElement.prototype, "animate");
});

describe("bookcase boundary feedback", () => {
  it("plays one small damped return only when the page is already at the bottom", async () => {
    setPageGeometry(true);
    const wrapper = mount(Harness, { attachTo: document.body });
    wrapper.get(".inner").element.dispatchEvent(new WheelEvent("wheel", { deltaY: 120, bubbles: true }));
    expect(animate).toHaveBeenCalledTimes(1);
    const frames = animate.mock.calls[0]![0] as Keyframe[];
    expect(frames.at(-1)).toMatchObject({ translate: "0 0" });
    expect(String(frames[1]!.translate)).toMatch(/^0 -\d/);
    wrapper.unmount();
  });

  it("stays inert above the bottom and under reduced motion", () => {
    setPageGeometry(false);
    const above = mount(Harness);
    above.get(".inner").element.dispatchEvent(new WheelEvent("wheel", { deltaY: 120, bubbles: true }));
    expect(animate).not.toHaveBeenCalled();
    above.unmount();

    setPageGeometry(true);
    vi.stubGlobal("matchMedia", vi.fn().mockReturnValue({ matches: true }));
    const reduced = mount(Harness);
    reduced.get(".inner").element.dispatchEvent(new WheelEvent("wheel", { deltaY: 120, bubbles: true }));
    expect(animate).not.toHaveBeenCalled();
    reduced.unmount();
  });

  it("ignores upward, horizontal and ctrl-wheel input", () => {
    setPageGeometry(true);
    const wrapper = mount(Harness, { attachTo: document.body });
    const inner = wrapper.get(".inner").element;
    inner.dispatchEvent(new WheelEvent("wheel", { deltaY: -120, bubbles: true }));
    inner.dispatchEvent(new WheelEvent("wheel", { deltaY: 80, deltaX: 200, bubbles: true }));
    inner.dispatchEvent(new WheelEvent("wheel", { deltaY: 120, ctrlKey: true, bubbles: true }));
    expect(animate).not.toHaveBeenCalled();
    wrapper.unmount();
  });

  it("unsubscribes on actual KeepAlive deactivation and resubscribes on return", async () => {
    setPageGeometry(true);
    const visible = ref(true);
    const host = mount(defineComponent({ setup: () => () => h(KeepAlive, null, { default: () => visible.value ? h(Harness) : h("div", "other view") }) }), { attachTo: document.body });
    const surface = host.get(".surface").element;
    const wheelAdds = vi.spyOn(window, "addEventListener");
    const wheelRemoves = vi.spyOn(window, "removeEventListener");
    visible.value = false;
    await nextTick();
    expect(wheelRemoves.mock.calls.some(([event]) => event === "wheel")).toBe(true);
    surface.dispatchEvent(new WheelEvent("wheel", { deltaY: 120, bubbles: true }));
    expect(animate).not.toHaveBeenCalled();
    visible.value = true;
    await nextTick();
    expect(wheelAdds.mock.calls.some(([event]) => event === "wheel")).toBe(true);
    host.get(".inner").element.dispatchEvent(new WheelEvent("wheel", { deltaY: 120, bubbles: true }));
    expect(animate).toHaveBeenCalledTimes(1);
    host.unmount();
  });

  it("stops listening after unmount", () => {
    setPageGeometry(true);
    const wrapper = mount(Harness, { attachTo: document.body });
    wrapper.unmount();
    document.body.dispatchEvent(new WheelEvent("wheel", { deltaY: 120, bubbles: true }));
    expect(animate).not.toHaveBeenCalled();
  });
});

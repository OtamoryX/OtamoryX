// @vitest-environment jsdom
import { mount, flushPromises } from "@vue/test-utils";
import { defineComponent, h, ref, nextTick, reactive } from "vue";
import { createRouter, createMemoryHistory } from "vue-router";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import App from "./App.vue";

const authData = vi.hoisted(() => ({ isAuthenticated: true, sessionRevision: 0, initAuth: vi.fn() }));
const auth = reactive(authData);
vi.mock("@/stores/auth", () => ({ useAuthStore: () => auth }));
vi.mock("@/stores/titleDisplay", () => ({ useTitleDisplayStore: () => ({ load: vi.fn() }) }));
vi.mock("@/composables/useTheme", () => ({ useTheme: vi.fn() }));
vi.mock("@/components/layout/AppHeader.vue", () => ({ default: { template: "<header />" } }));

const animate = vi.fn(() => ({ finished: Promise.resolve(), cancel: vi.fn() }));
const originalAnimate = Object.getOwnPropertyDescriptor(HTMLElement.prototype, "animate");
beforeEach(() => {
  animate.mockClear();
  Object.defineProperty(HTMLElement.prototype, "animate", { configurable: true, value: animate });
  vi.stubGlobal("matchMedia", vi.fn().mockReturnValue({ matches: false }));
});
afterEach(() => {
  vi.unstubAllGlobals();
  if (originalAnimate) Object.defineProperty(HTMLElement.prototype, "animate", originalAnimate);
  else Reflect.deleteProperty(HTMLElement.prototype, "animate");
});

describe("route entrance without fragment transition wrappers", () => {
  it.each([false, true])("keeps the cached library intact across a multi-root reader, reduced motion %s", async (reduced) => {
    vi.stubGlobal("matchMedia", vi.fn().mockReturnValue({ matches: reduced }));
    const Library = defineComponent({ name: "LibraryView", setup() {
      const count = ref(0);
      return () => h("div", { class: "test-library" }, [h("button", { onClick: () => count.value++ }, String(count.value))]);
    } });
    const Reader = defineComponent({ props: { class: String }, setup() {
      return () => [h("div", { class: "test-reader" }, "Reader"), h("aside", "Reader controls")];
    } });
    const router = createRouter({ history: createMemoryHistory(), routes: [
      { path: "/library", name: "library", component: Library },
      { path: "/reader/sample", name: "reader", component: Reader },
    ] });
    await router.push("/library");
    await router.isReady();
    const wrapper = mount(App, { global: { plugins: [router] } });
    await flushPromises();
    await wrapper.get(".test-library button").trigger("click");
    expect(wrapper.get(".test-library button").text()).toBe("1");
    expect(animate).toHaveBeenCalledWith(expect.any(Array), expect.objectContaining({ duration: reduced ? 80 : 140 }));
    const countBeforeReader = animate.mock.calls.length;
    await router.push("/reader/sample");
    await flushPromises();
    expect(wrapper.get(".test-reader").text()).toBe("Reader");
    expect(wrapper.text()).toContain("Reader controls");
    expect(animate.mock.calls.length).toBe(countBeforeReader);
    await router.push("/library");
    await flushPromises();
    expect(wrapper.get(".test-library button").text()).toBe("1");
    expect(animate.mock.calls.length).toBeGreaterThan(countBeforeReader);
    // Account revision destroys cached local selection/filter data as well as query data.
    auth.sessionRevision++;
    wrapper.vm.$forceUpdate();
    await nextTick();
    expect(wrapper.get(".test-library button").text()).toBe("0");
    wrapper.unmount();
  });
});

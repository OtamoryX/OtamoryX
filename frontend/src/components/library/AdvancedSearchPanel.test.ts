// @vitest-environment jsdom

import { flushPromises, mount } from "@vue/test-utils";
import { QueryClient, VueQueryPlugin } from "@tanstack/vue-query";
import { nextTick } from "vue";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import AdvancedSearchPanel from "./AdvancedSearchPanel.vue";

vi.mock("@/utils/api", () => ({ getTags: vi.fn().mockResolvedValue([]) }));

class FakeResizeObserver {
  static instances: FakeResizeObserver[] = [];
  disconnect = vi.fn();
  observe = vi.fn();
  unobserve = vi.fn();
  constructor(private callback: ResizeObserverCallback) {
    FakeResizeObserver.instances.push(this);
  }
  trigger() {
    this.callback([], this as unknown as ResizeObserver);
  }
}

const mountPanel = (show = true) => mount(AdvancedSearchPanel, {
  props: { show },
  global: {
    plugins: [[VueQueryPlugin, { queryClient: new QueryClient() }]],
  },
});

beforeEach(() => {
  FakeResizeObserver.instances = [];
  vi.stubGlobal("ResizeObserver", FakeResizeObserver);
});
afterEach(() => {
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

describe("AdvancedSearchPanel fixed-panel placeholder", () => {
  it("tracks actual height when the panel resizes or its tags wrap", async () => {
    const bounds = vi.spyOn(HTMLElement.prototype, "getBoundingClientRect")
      .mockReturnValue({ height: 202 } as DOMRect);
    const wrapper = mountPanel();
    await flushPromises();
    expect(wrapper.attributes("style")).toContain("height: 202px");

    bounds.mockReturnValue({ height: 268 } as DOMRect);
    FakeResizeObserver.instances[0]!.trigger();
    await nextTick();
    expect(wrapper.attributes("style")).toContain("height: 268px");
    wrapper.unmount();
    expect(FakeResizeObserver.instances[0]!.disconnect).toHaveBeenCalled();
  });

  it('keeps personal new filter identity while localizing the selected label', async () => {
    const wrapper = mountPanel();
    await wrapper.setProps({ currentFilters: { tags: ['personal:new', 'personal:liked'] } });
    await flushPromises();
    expect(wrapper.text()).toContain('个人:新入库');
    expect(wrapper.text()).toContain('个人:喜欢');
    await wrapper.get('button[aria-label="移除标签 personal:liked"]').trigger('click');
    await wrapper.findAll('button').find((button) => button.text().includes('应用筛选'))!.trigger('click');
    expect(wrapper.emitted('apply-filters')?.at(-1)).toEqual([expect.objectContaining({ tags: ['personal:new'] })]);
    wrapper.unmount();
  });

  it("does not reserve height while closed and releases it after closing", async () => {
    vi.spyOn(HTMLElement.prototype, "getBoundingClientRect")
      .mockReturnValue({ height: 202 } as DOMRect);
    const wrapper = mountPanel(false);
    await flushPromises();
    expect(wrapper.attributes("style")).toContain("height: 0px");

    await wrapper.setProps({ show: true });
    await flushPromises();
    expect(wrapper.attributes("style")).toContain("height: 202px");
    await wrapper.setProps({ show: false });
    await flushPromises();
    expect(wrapper.attributes("style")).toContain("height: 0px");
    expect(FakeResizeObserver.instances[0]!.disconnect).toHaveBeenCalled();
    wrapper.unmount();
  });
});

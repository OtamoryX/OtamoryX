// @vitest-environment jsdom
import { mount, flushPromises } from "@vue/test-utils";
import { QueryClient, VueQueryPlugin } from "@tanstack/vue-query";
import { describe, expect, it, vi } from "vitest";
import CategoryDropdown from "./CategoryDropdown.vue";

vi.mock("@/utils/api", () => ({ getCategories: vi.fn().mockResolvedValue([]) }));

describe("category menu continuous reopen", () => {
  it("removes the outside-click shield immediately and reuses the panel", async () => {
    const wrapper = mount(CategoryDropdown, { global: {
      plugins: [[VueQueryPlugin, { queryClient: new QueryClient() }]],
    } });
    await flushPromises();
    const trigger = wrapper.get('button[aria-label^="选择分类"]');
    const panel = wrapper.get(".category-menu").element;
    await trigger.trigger("click");
    expect(wrapper.find(".fixed.inset-0").exists()).toBe(true);
    expect(wrapper.get(".category-menu").attributes("inert")).toBeUndefined();
    await trigger.trigger("click");
    expect(wrapper.find(".fixed.inset-0").exists()).toBe(false);
    expect(wrapper.get(".category-menu").attributes("inert")).toBeDefined();
    await trigger.trigger("click");
    expect(trigger.attributes("aria-expanded")).toBe("true");
    expect(wrapper.get(".category-menu").element).toBe(panel);
    wrapper.unmount();
  });
});

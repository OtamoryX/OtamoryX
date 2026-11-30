// @vitest-environment jsdom
import { mount } from "@vue/test-utils";
import { afterEach, describe, expect, it, vi } from "vitest";
import AppHeader from "./AppHeader.vue";

vi.mock("vue-router", () => ({
  RouterLink: { props: ["to"], template: '<a><slot /></a>' },
  useRoute: () => ({ name: "library", fullPath: "/library" }),
  useRouter: () => ({ push: vi.fn() }),
}));
vi.mock("@/stores/auth", () => ({
  useAuthStore: () => ({ user: { username: "示例读者" }, isAdmin: false, logout: vi.fn() }),
}));
afterEach(() => vi.clearAllMocks());

describe("AppHeader interruptible menu", () => {
  it("keeps one menu node while rapidly reversing and makes closed content inert", async () => {
    const wrapper = mount(AppHeader);
    const menu = wrapper.get('[role="menu"]');
    const original = menu.element;
    const toggle = wrapper.get('[aria-label="用户菜单"]');
    expect(menu.attributes("aria-hidden")).toBe("true");
    expect(menu.attributes("inert")).toBeDefined();
    await toggle.trigger("click");
    expect(menu.classes()).toContain("is-open");
    expect(menu.attributes("inert")).toBeUndefined();
    expect(toggle.attributes("aria-expanded")).toBe("true");
    await toggle.trigger("click");
    expect(menu.classes()).not.toContain("is-open");
    expect(menu.attributes("aria-hidden")).toBe("true");
    expect(menu.attributes("inert")).toBeDefined();
    await toggle.trigger("click");
    expect(wrapper.get('[role="menu"]').element).toBe(original);
    expect(menu.classes()).toContain("is-open");
    await menu.trigger("keydown", { key: "Escape" });
    expect(toggle.attributes("aria-expanded")).toBe("false");
    expect(menu.attributes("inert")).toBeDefined();
    wrapper.unmount();
  });
});

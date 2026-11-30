// @vitest-environment jsdom
import { mount } from "@vue/test-utils";
import { describe, expect, it } from "vitest";
import GlassButton from "./GlassButton.vue";

describe("GlassButton feedback states", () => {
  it("disables native activation while loading and exposes busy state", async () => {
    const wrapper = mount(GlassButton, { props: { loading: true }, slots: { default: "保存" } });
    expect(wrapper.attributes("disabled")).toBeDefined();
    expect(wrapper.attributes("aria-busy")).toBe("true");
    await wrapper.trigger("click");
    expect(wrapper.emitted("click")).toBeUndefined();
    await wrapper.setProps({ loading: false });
    expect(wrapper.attributes("disabled")).toBeUndefined();
    expect(wrapper.attributes("aria-busy")).toBeUndefined();
    await wrapper.trigger("click");
    expect(wrapper.emitted("click")).toHaveLength(1);
    wrapper.unmount();
  });
  it("retains explicitly disabled state after loading finishes", async () => {
    const wrapper = mount(GlassButton, { props: { disabled: true, loading: true } });
    await wrapper.setProps({ loading: false });
    expect(wrapper.attributes("disabled")).toBeDefined();
    await wrapper.trigger("click");
    expect(wrapper.emitted("click")).toBeUndefined();
    wrapper.unmount();
  });
});

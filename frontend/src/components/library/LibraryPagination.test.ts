// @vitest-environment jsdom
import { mount } from "@vue/test-utils";
import { describe, expect, it } from "vitest";
import LibraryPagination from "./LibraryPagination.vue";

const mountPagination = (currentPage = 1, totalPages = 96) =>
  mount(LibraryPagination, {
    props: { currentPage, totalPages, label: "书库分页" },
  });

const numberedPages = (wrapper: ReturnType<typeof mountPagination>) =>
  wrapper
    .findAll(".library-pagination__number")
    .map((button) => Number(button.text()));

// jsdom checks semantics and event wiring; browser QA covers computed sizes,
// focus visibility, responsive display, and reduced-motion feedback.
describe("LibraryPagination", () => {
  it.each([0, 1])("omits navigation for %i total pages", (totalPages) => {
    const wrapper = mountPagination(1, totalPages);
    expect(wrapper.find("nav").exists()).toBe(false);
    wrapper.unmount();
  });

  it.each([
    [1, [1, 2, 3, 4, 5, 96], 1],
    [48, [1, 46, 47, 48, 49, 50, 96], 2],
    [96, [1, 92, 93, 94, 95, 96], 1],
  ])(
    "preserves the five-page window at page %i of 96",
    (currentPage, expected, ellipses) => {
      const wrapper = mountPagination(currentPage as number);
      expect(numberedPages(wrapper)).toEqual(expected);
      expect(wrapper.findAll(".library-pagination__ellipsis")).toHaveLength(
        ellipses as number,
      );
      expect(
        wrapper.findAll('.library-pagination__pages [aria-current="page"]'),
      ).toHaveLength(1);
      expect(
        wrapper.get('.library-pagination__pages [aria-current="page"]').text(),
      ).toBe(String(currentPage));
      expect(wrapper.attributes("aria-label")).toBe("书库分页");
      wrapper.unmount();
    },
  );

  it.each([2, 3, 4, 5, 6])(
    "does not duplicate endpoints for %i pages",
    (totalPages) => {
      const wrapper = mountPagination(1, totalPages);
      expect(numberedPages(wrapper)).toEqual(
        Array.from({ length: totalPages }, (_, i) => i + 1),
      );
      expect(wrapper.findAll(".library-pagination__ellipsis")).toHaveLength(0);
      wrapper.unmount();
    },
  );

  it("emits prev, next, and direct-page navigation without changing state itself", async () => {
    const wrapper = mountPagination(48);
    await wrapper.get("button").trigger("click");
    await wrapper.get('button[aria-label="第 50 页"]').trigger("click");
    await wrapper.findAll("button").at(-1)!.trigger("click");
    expect(wrapper.emitted("change")).toEqual([[47], [50], [49]]);
    expect(wrapper.props("currentPage")).toBe(48);
    wrapper.unmount();
  });

  it("disables the previous and next controls at their boundaries", async () => {
    const wrapper = mountPagination();
    expect(wrapper.get("button").attributes("disabled")).toBeDefined();
    await wrapper.get("button").trigger("click");
    expect(wrapper.emitted("change")).toBeUndefined();
    await wrapper.setProps({ currentPage: 96 });
    const next = wrapper.findAll("button").at(-1)!;
    expect(next.attributes("disabled")).toBeDefined();
    await next.trigger("click");
    expect(wrapper.emitted("change")).toBeUndefined();
    wrapper.unmount();
  });

  it("exposes the compact mobile jump for large page counts and updates its label", async () => {
    const wrapper = mountPagination(94, 128);
    const jump = wrapper.get(".library-pagination__jump");
    expect(jump.text()).toBe("94 / 128");
    expect(jump.attributes("aria-label")).toBe("第 94 页，共 128 页，跳转页码");
    expect(jump.attributes("aria-haspopup")).toBe("dialog");
    await jump.trigger("click");
    expect(wrapper.emitted("jump")).toEqual([[]]);
    await wrapper.setProps({ currentPage: 128 });
    expect(jump.text()).toBe("128 / 128");
    wrapper.unmount();
  });

  it("keeps native keyboard-focusable buttons, labels, and non-submit behavior", () => {
    const wrapper = mountPagination(48);
    for (const button of wrapper.findAll("button")) {
      expect(button.attributes("type")).toBe("button");
      expect(button.attributes("tabindex")).toBeUndefined();
    }
    for (const gap of wrapper.findAll(".library-pagination__ellipsis")) {
      expect(gap.attributes("aria-hidden")).toBe("true");
    }
    expect(
      wrapper.get('button[aria-label="第 48 页"]').attributes("aria-current"),
    ).toBe("page");
    expect(
      wrapper.get('button[aria-label="第 47 页"]').attributes("aria-current"),
    ).toBeUndefined();
    wrapper.unmount();
  });
});

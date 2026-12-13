// @vitest-environment jsdom

import { flushPromises, shallowMount } from "@vue/test-utils";
import { QueryClient, VueQueryPlugin } from "@tanstack/vue-query";
import { createPinia } from "pinia";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import LibraryView from "@/views/LibraryView.vue";
import LibraryTopBar from "@/components/library/LibraryTopBar.vue";
import LibraryPagination from "@/components/library/LibraryPagination.vue";
import BaseModal from "@/components/base/BaseModal.vue";
import { useLibraryStore } from "@/stores/library";
import { useAuthStore } from "@/stores/auth";
import type { User } from "@/types/api";

const apiMocks = vi.hoisted(() => ({
  searchArchives: vi.fn(),
  getCategoryArchives: vi.fn(),
  getBatchProgress: vi.fn(),
  getCollections: vi.fn(),
  getCollectionReviews: vi.fn(),
  getVersionGroups: vi.fn(),
}));

vi.mock("@/utils/api", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/utils/api")>()),
  ...apiMocks,
}));
vi.mock("vue-router", () => ({
  useRoute: () => ({ name: "library", query: {} }),
  useRouter: () => ({ replace: vi.fn(), push: vi.fn(), resolve: vi.fn() }),
}));
vi.mock("@/composables/useScrollBoundaryFeedback", () => ({
  useScrollBoundaryFeedback: vi.fn(),
}));

const mounts: ReturnType<typeof shallowMount>[] = [];
const clients: QueryClient[] = [];
const mountLibrary = (
  beforeMount?: (pinia: ReturnType<typeof createPinia>) => void,
  realPageJumpModal = false,
) => {
  const pinia = createPinia();
  beforeMount?.(pinia);
  const queryClient = new QueryClient({
    defaultOptions: {
      queries: { retry: false, staleTime: 5 * 60 * 1000, refetchOnWindowFocus: false },
    },
  });
  clients.push(queryClient);
  const wrapper = shallowMount(LibraryView, {
    attachTo: realPageJumpModal ? document.body : undefined,
    global: {
      plugins: [pinia, [VueQueryPlugin, { queryClient }]],
      stubs: realPageJumpModal ? { BaseModal: false, teleport: false, transition: false } : {},
    },
  });
  mounts.push(wrapper);
  const selectView = async (mode: "single" | "collections" | "versions") => {
    wrapper.getComponent(LibraryTopBar).vm.$emit("set-view-mode", mode);
    await flushPromises();
  };
  return { wrapper, queryClient, pinia, selectView };
};

beforeEach(() => {
  for (const storage of ["localStorage", "sessionStorage"]) {
    const values = new Map<string, string>();
    vi.stubGlobal(storage, {
      getItem: (key: string) => values.get(key) ?? null,
      setItem: (key: string, value: string) => values.set(key, value),
      removeItem: (key: string) => values.delete(key),
    });
  }
  apiMocks.searchArchives.mockImplementation(async ({ pageSize }) => ({
    data: pageSize === 1 ? [] : [{ id: "sample-book", title: "Sample book" }],
    total: 1,
  }));
  apiMocks.getCategoryArchives.mockResolvedValue({ data: [], total: 0 });
  apiMocks.getBatchProgress.mockResolvedValue([]);
  apiMocks.getCollections.mockResolvedValue([]);
  apiMocks.getCollectionReviews.mockResolvedValue([]);
  apiMocks.getVersionGroups.mockResolvedValue([]);
  vi.stubGlobal("requestAnimationFrame", (callback: FrameRequestCallback) => {
    callback(0);
    return 0;
  });
  vi.stubGlobal("scrollTo", vi.fn());
});

afterEach(() => {
  for (const wrapper of mounts.splice(0)) wrapper.unmount();
  for (const client of clients.splice(0)) client.clear();
  vi.clearAllMocks();
  vi.unstubAllGlobals();
});

describe("LibraryView request ownership", () => {
  it.each([false, true])("scrolls a collection jump after modal focus restoration (reduced motion: %s)", async (reduced) => {
    vi.stubGlobal("matchMedia", vi.fn().mockReturnValue({ matches: reduced }));
    apiMocks.getCollections.mockResolvedValue(
      Array.from({ length: 500 }, (_, index) => ({ id: `sample-collection-${index}` })),
    );
    const { wrapper, selectView } = mountLibrary(undefined, true);
    await flushPromises();
    await selectView("collections");
    const pagination = wrapper.getComponent(LibraryPagination);
    expect(pagination.props("totalPages")).toBeGreaterThan(2);

    const order: string[] = [];
    const trigger = document.createElement("button");
    document.body.append(trigger);
    trigger.focus();
    const nativeFocus = trigger.focus.bind(trigger);
    vi.spyOn(trigger, "focus").mockImplementation(() => {
      order.push("restore-focus");
      nativeFocus();
    });
    vi.mocked(window.scrollTo).mockImplementation(() => { order.push("scroll-top"); });
    pagination.vm.$emit("jump");
    await flushPromises();

    const dialog = document.querySelector('[role="dialog"][aria-label="跳转页码"]')!;
    const input = dialog.querySelector("input")!;
    input.value = "2";
    input.dispatchEvent(new Event("input", { bubbles: true }));
    dialog.querySelector("form")!.dispatchEvent(new Event("submit", { bubbles: true, cancelable: true }));
    await flushPromises();

    expect(order).toEqual(["restore-focus", "scroll-top"]);
    expect(window.scrollTo).toHaveBeenLastCalledWith({ top: 0, behavior: reduced ? "auto" : "smooth" });
    expect(pagination.props("currentPage")).toBe(2);
    expect(document.activeElement).toBe(trigger);
    expect(wrapper.findAllComponents(BaseModal).find((modal) => modal.props("title") === "跳转页码")!.props("show")).toBe(false);
    trigger.remove();
  });

  it("does not restore a library snapshot saved under another account", async () => {
    const snapshot = JSON.stringify({
      userId: "previous-user",
      searchQuery: "private-filter",
      currentPage: 1,
      advancedFilters: { tags: ["personal:liked"] },
      showAdvancedSearch: false,
      selectedCategoryId: "sample-category",
      scrollTop: 0,
    });
    sessionStorage.setItem("library-view-snapshot-v1", snapshot);
    const { pinia } = mountLibrary((pinia) => {
      void useAuthStore(pinia).login("sample-key", {
        id: "current-user", username: "当前读者", role: "user",
        createdAt: "2026-01-01T00:00:00Z", updatedAt: "2026-01-01T00:00:00Z",
      } as User);
    });
    await flushPromises();
    expect(useLibraryStore(pinia).selectedCategoryId).toBeNull();
    expect(apiMocks.searchArchives).toHaveBeenCalled();
    expect(apiMocks.searchArchives.mock.calls.every(([params]) =>
      params.query !== "private-filter" && params.category_id == null && params.categoryId == null,
    )).toBe(true);
    // The previous account's snapshot is ignored, not deleted.
    expect(sessionStorage.getItem("library-view-snapshot-v1")).toBe(snapshot);
  });

  it("loads collection reviews only when entering the collection view", async () => {
    const { selectView } = mountLibrary();
    await flushPromises();
    expect(apiMocks.getCollectionReviews).not.toHaveBeenCalled();
    expect(apiMocks.getCollections).not.toHaveBeenCalled();
    expect(apiMocks.getVersionGroups).not.toHaveBeenCalled();

    await selectView("collections");
    expect(apiMocks.getCollectionReviews).toHaveBeenCalledTimes(1);
    expect(apiMocks.getCollections).toHaveBeenCalledTimes(1);
  });

  it("does not fetch the hidden archive grid or progress after filters change in versions", async () => {
    const { wrapper, pinia, selectView } = mountLibrary();
    await flushPromises();
    await selectView("versions");
    apiMocks.searchArchives.mockClear();
    apiMocks.getBatchProgress.mockClear();

    wrapper.getComponent(LibraryTopBar).vm.$emit("search", "sample-filter");
    useLibraryStore(pinia).selectCategory("sample-category");
    await flushPromises();

    expect(apiMocks.searchArchives).not.toHaveBeenCalled();
    expect(apiMocks.getCategoryArchives).not.toHaveBeenCalled();
    expect(apiMocks.getBatchProgress).not.toHaveBeenCalled();
    expect(apiMocks.getVersionGroups).toHaveBeenLastCalledWith(
      expect.objectContaining({ query: "sample-filter", categoryId: "sample-category" }),
    );

    await selectView("single");
    expect(apiMocks.getCategoryArchives).toHaveBeenCalledTimes(1);
    expect(apiMocks.getCategoryArchives).toHaveBeenCalledWith(
      "sample-category",
      expect.objectContaining({ query: "sample-filter" }),
    );
  });

  it.each(["collections", "versions"] as const)(
    "keeps category selection in the visible %s query only",
    async (mode) => {
      const { wrapper, selectView } = mountLibrary();
      await flushPromises();
      await selectView(mode);
      apiMocks.searchArchives.mockClear();

      wrapper.getComponent(LibraryTopBar).vm.$emit("select-category", "sample-category");
      await flushPromises();

      expect(apiMocks.getCategoryArchives).not.toHaveBeenCalled();
      expect(apiMocks.searchArchives).not.toHaveBeenCalled();
      const request = mode === "collections" ? apiMocks.getCollections : apiMocks.getVersionGroups;
      expect(request).toHaveBeenLastCalledWith(
        expect.objectContaining({ categoryId: "sample-category" }),
      );
    },
  );

  it("still fetches the selected category once in the single-book view", async () => {
    const { wrapper } = mountLibrary();
    await flushPromises();
    wrapper.getComponent(LibraryTopBar).vm.$emit("select-category", "sample-category");
    await flushPromises();
    expect(apiMocks.getCategoryArchives).toHaveBeenCalledTimes(1);
    expect(apiMocks.getCategoryArchives).toHaveBeenCalledWith(
      "sample-category",
      expect.objectContaining({ pageNumb: 1 }),
    );
  });

  it("does not start hidden progress requests when an outgoing archive request completes late", async () => {
    let resolveArchives!: (value: { data: { id: string; title: string }[]; total: number }) => void;
    apiMocks.searchArchives.mockImplementation(({ pageSize }) => pageSize === 1
      ? Promise.resolve({ data: [], total: 1 })
      : new Promise((resolve) => { resolveArchives = resolve; }));
    const { selectView } = mountLibrary();
    await flushPromises();
    await selectView("versions");
    expect(apiMocks.getVersionGroups).toHaveBeenCalledTimes(1);

    resolveArchives({ data: [{ id: "late-sample", title: "Late sample" }], total: 1 });
    await flushPromises();
    expect(apiMocks.getBatchProgress).not.toHaveBeenCalled();

    await selectView("single");
    expect(apiMocks.getBatchProgress).toHaveBeenCalledTimes(1);
    expect(apiMocks.getBatchProgress).toHaveBeenCalledWith(["late-sample"]);
  });

  it.each(["collections", "versions"] as const)(
    "fetches %s once on a cold visit and once when revisiting stale data",
    async (mode) => {
      const { queryClient, selectView } = mountLibrary();
      await flushPromises();
      const request = mode === "collections" ? apiMocks.getCollections : apiMocks.getVersionGroups;
      const key = mode === "collections" ? "collections" : "versionGroups";

      await selectView(mode);
      expect(request).toHaveBeenCalledTimes(1);
      await selectView("single");
      for (const query of queryClient.getQueryCache().findAll({ queryKey: [key] })) {
        if (query.state.data !== undefined) {
          queryClient.setQueryData(query.queryKey, query.state.data, { updatedAt: Date.now() - 6 * 60 * 1000 });
        }
      }
      request.mockImplementationOnce(() => new Promise(() => {}));

      await selectView(mode);
      expect(request).toHaveBeenCalledTimes(2);
    },
  );

  it.each(["collections", "versions"] as const)(
    "does not force a second request when reselecting the current %s view",
    async (mode) => {
      const { selectView } = mountLibrary();
      await flushPromises();
      const request = mode === "collections" ? apiMocks.getCollections : apiMocks.getVersionGroups;
      await selectView(mode);
      await selectView(mode);
      expect(request).toHaveBeenCalledTimes(1);
    },
  );
});

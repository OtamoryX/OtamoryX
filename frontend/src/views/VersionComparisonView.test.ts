// @vitest-environment jsdom

import { flushPromises, mount } from "@vue/test-utils";
import { QueryClient, VueQueryPlugin } from "@tanstack/vue-query";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import VersionComparisonView from "./VersionComparisonView.vue";
import { PERSONAL_STATE_STORAGE_KEY } from "@/composables/useArchiveLike";
import type { Archive } from "@/types/api";

const apiMocks = vi.hoisted(() => ({
  getArchive: vi.fn(),
  getArchivePage: vi.fn(),
  getVersionGroups: vi.fn(),
  cleanupVersions: vi.fn(),
  keepAllVersions: vi.fn(),
}));
vi.mock("@/utils/api", () => apiMocks);
vi.mock("vue-router", () => ({
  useRoute: () => ({ query: { ids: "sample-a,sample-b" } }),
  useRouter: () => ({ replace: vi.fn(), back: vi.fn() }),
}));
vi.mock("@/stores/auth", () => ({
  useAuthStore: () => ({ isAdmin: false, user: { id: "sample-user" }, sessionRevision: 0 }),
}));

const sampleArchive = (id: string, tags: Archive["tags"] = []): Archive => ({
  id, title: `Sample ${id}`, path: `/samples/${id}.cbz`, pageCount: 20, fileSize: 1024,
  hash: `sample-${id}`, createdAt: "2026-01-01T00:00:00Z", updatedAt: "2026-01-01T00:00:00Z", tags,
});
let wrapper: ReturnType<typeof mount> | undefined;

beforeEach(() => {
  vi.stubGlobal("URL", class extends URL { static revokeObjectURL = vi.fn(); });
  apiMocks.getArchivePage.mockResolvedValue("blob:sample-page");
  apiMocks.getArchive.mockImplementation(async (id: string) => sampleArchive(id));
});
afterEach(() => {
  wrapper?.unmount();
  wrapper = undefined;
  vi.clearAllMocks();
  vi.unstubAllGlobals();
});

describe("version comparison personal state snapshot", () => {
  it("refreshes local archives when another tab changes the current account's like", async () => {
    wrapper = mount(VersionComparisonView, {
      global: { plugins: [[VueQueryPlugin, { queryClient: new QueryClient() }]], stubs: { ConfirmModal: true } },
    });
    await flushPromises();
    const firstMember = () => wrapper!.get("article");
    expect(firstMember().get("button[aria-label='喜欢']").attributes("aria-pressed")).toBe("false");
    expect(apiMocks.getArchive).toHaveBeenCalledTimes(2);

    apiMocks.getArchive.mockImplementation(async (id: string, tags?: Archive["tags"]) =>
      sampleArchive(id, id === "sample-a" ? [{ id: "personal-liked", namespace: "personal", name: "liked" }] : []),
    );
    window.dispatchEvent(new StorageEvent("storage", {
      key: PERSONAL_STATE_STORAGE_KEY,
      newValue: JSON.stringify({ userId: "sample-user" }),
    }));
    await flushPromises();
    expect(apiMocks.getArchive).toHaveBeenCalledTimes(4);
    expect(firstMember().get("button[aria-label='取消喜欢']").attributes("aria-pressed")).toBe("true");
  });
});

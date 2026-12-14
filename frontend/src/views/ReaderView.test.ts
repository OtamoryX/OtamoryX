// @vitest-environment jsdom

import { flushPromises, mount, type VueWrapper } from "@vue/test-utils";
import { QueryClient, VueQueryPlugin } from "@tanstack/vue-query";
import { defineComponent, h } from "vue";
import { createMemoryHistory, createRouter, RouterView } from "vue-router";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import ReaderView from "./ReaderView.vue";
import ReaderInfoPanel from '@/components/reader/ReaderInfoPanel.vue';
import { getArchive, getArchivePage, getCollection, getPlugins, getProgress, recordBehaviorEvent, updateProgress, setArchiveLike, removeTagFromArchive } from "@/utils/api";
import type { Archive, BehaviorEventRequest, ReadingProgress } from "@/types/api";

vi.mock("@/utils/api", () => ({
  getArchive: vi.fn(),
  getArchivePage: vi.fn(),
  getCollection: vi.fn(),
  getPlugins: vi.fn(),
  getProgress: vi.fn(),
  recordBehaviorEvent: vi.fn(),
  updateProgress: vi.fn(),
  removeTagFromArchive: vi.fn(),
  createTag: vi.fn(),
  addTagToArchive: vi.fn(),
  deleteArchive: vi.fn(),
  executePluginForArchive: vi.fn(),
  retryArchiveTitleTranslation: vi.fn(),
  searchEhentaiCandidates: vi.fn(),
  searchNhentaiCandidates: vi.fn(),
  setArchiveLike: vi.fn(),
}));
vi.mock("@/stores/titleDisplay", () => ({
  useTitleDisplayStore: () => ({ displayTranslatedTitle: false }),
}));

const archive = (id: string): Archive => ({
  id, title: `Sample ${id}`, path: `/sample/${id}.zip`, pageCount: 80,
  fileSize: 100, hash: `sample-${id}`, createdAt: "2026-01-01T00:00:00Z",
  updatedAt: "2026-01-01T00:00:00Z", tags: [],
});
const progress = (archiveId: string, currentPage: number, version = 0): ReadingProgress => ({
  id: `progress-${archiveId}`, archiveId, userId: "sample-user", currentPage,
  totalPages: 80, progressPercentage: currentPage / 80 * 100,
  lastReadAt: "2026-01-01T00:00:00Z", version,
});
const deferred = <T,>() => {
  let resolve!: (value: T) => void;
  const promise = new Promise<T>((res) => { resolve = res; });
  return { promise, resolve };
};
const events = (type: string): BehaviorEventRequest[] => vi.mocked(recordBehaviorEvent).mock.calls
  .map(([event]) => event).filter((event) => event.eventType === type);

let wrapper: VueWrapper | undefined;
let queryClient: QueryClient;
let storedProgress: Map<string, ReadingProgress>;

const openReader = async (query = "") => {
  const router = createRouter({
    history: createMemoryHistory(),
    routes: [
      { path: "/reader/:id", name: "reader", component: ReaderView },
      { path: "/library", name: "library", component: { template: "<div>Library</div>" } },
    ],
  });
  await router.push(`/reader/a${query}`);
  await router.isReady();
  wrapper = mount(defineComponent({ setup: () => () => h(RouterView) }), {
    global: {
      plugins: [router, [VueQueryPlugin, { queryClient }]],
      stubs: { ReaderInfoPanel: true, ReaderSettingsPanel: true, LoadingPlaceholder: true },
    },
  });
  await flushPromises();
  return router;
};
const pageInput = () => wrapper!.get<HTMLInputElement>("input.slider-glass");
const displayedPage = () => Number(wrapper!.get(".reader-content img").attributes("alt")?.match(/\d+/)?.[0]);
const turnTo = async (page: number) => {
  await pageInput().setValue(page);
  await flushPromises();
  expect(displayedPage()).toBe(page);
};

beforeEach(() => {
  vi.resetAllMocks();
  const storage = new Map<string, string>([['apiKey', 'sample-user-key']]);
  vi.stubGlobal('localStorage', {
    getItem: (key: string) => storage.get(key) ?? null,
    setItem: (key: string, value: string) => storage.set(key, value),
    removeItem: (key: string) => storage.delete(key),
  });
  vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout", "Date"] });
  vi.setSystemTime(new Date("2026-01-01T00:00:00Z"));
  vi.spyOn(console, "log").mockImplementation(() => {});
  vi.spyOn(console, "error").mockImplementation(() => {});
  vi.stubGlobal("URL", class extends URL { static revokeObjectURL = vi.fn(); });
  queryClient = new QueryClient({ defaultOptions: { queries: { retry: false, staleTime: Infinity, gcTime: Infinity } } });
  storedProgress = new Map([["a", progress("a", 2)], ["b", progress("b", 20)]]);
  vi.mocked(getArchive).mockImplementation(async (id) => archive(id));
  vi.mocked(getProgress).mockImplementation(async (id) => storedProgress.get(id) ?? progress(id, 1));
  vi.mocked(getArchivePage).mockImplementation(async (id, page) => `blob:sample-${id}-${page}`);
  vi.mocked(getPlugins).mockResolvedValue([]);
  vi.mocked(getCollection).mockResolvedValue({
    collection: { id: "sample-collection", displayTitle: "Sample collection", status: "manual", isManualLocked: true, memberCount: 2, contentCount: 2, variantGroupCount: 0, variantCount: 0, reviewCount: 0, matchedMemberCount: 2 },
    members: ["a", "b"].map((id, index) => ({ archive: archive(id), matchesFilter: true, unitType: "volume", sortKey: index, confidence: 1, membershipSource: "manual", isManualLocked: true })),
  });
  vi.mocked(updateProgress).mockImplementation(async (id, request) => {
    const saved = progress(id, request.currentPage, request.expectedVersion + 1);
    storedProgress.set(id, saved);
    return saved;
  });
  vi.mocked(recordBehaviorEvent).mockResolvedValue({ duplicate: false, event: { id: "sample-event", userId: "sample-user", eventType: "open", metadataJson: "{}", occurredAt: "2026-01-01T00:00:00Z", createdAt: "2026-01-01T00:00:00Z" } });
});

afterEach(() => {
  wrapper?.unmount();
  wrapper = undefined;
  queryClient.clear();
  vi.clearAllTimers();
  vi.useRealTimers();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

describe('reader personal tags', () => {
  it('removes liked via the shared like mutation, never a generic tag write', async () => {
    vi.mocked(getArchive).mockResolvedValue({ ...archive('a'), tags: [{ id: 'personal-liked', namespace: 'personal', name: 'liked' }] });
    vi.mocked(setArchiveLike).mockResolvedValue({ liked: false, version: 2 });
    await openReader();
    wrapper!.getComponent(ReaderInfoPanel).vm.$emit('remove-tag', 'personal-liked');
    await flushPromises();
    expect(setArchiveLike).toHaveBeenCalledExactlyOnceWith('a', false);
    expect(removeTagFromArchive).not.toHaveBeenCalled();
  });

  it('clears personal new via its reserved id and invalidates all affected lists', async () => {
    vi.mocked(getArchive).mockResolvedValue({ ...archive('a'), tags: [{ id: 'personal-new', namespace: 'personal', name: 'new' }] });
    const invalidate = vi.spyOn(queryClient, 'invalidateQueries');
    await openReader();
    wrapper!.getComponent(ReaderInfoPanel).vm.$emit('remove-tag', 'personal-new');
    await flushPromises();
    expect(removeTagFromArchive).toHaveBeenCalledExactlyOnceWith('a', 'personal-new');
    expect(setArchiveLike).not.toHaveBeenCalled();
    expect(invalidate).toHaveBeenCalledWith(expect.objectContaining({ predicate: expect.any(Function) }));
  });

  it('refreshes cleared personal new from progress without trusting stale tags', async () => {
    const invalidate = vi.spyOn(queryClient, 'invalidateQueries');
    const router = await openReader();
    await turnTo(9);
    await router.push('/library');
    await flushPromises();
    expect(updateProgress).toHaveBeenCalled();
    const personalRefreshes = invalidate.mock.calls.filter(([options]) =>
      typeof options === 'object' && options !== null && 'predicate' in options,
    );
    expect(personalRefreshes).toHaveLength(1);
  });

  it('does not save the old reader progress under a switched account', async () => {
    await openReader();
    await turnTo(9);
    localStorage.setItem('apiKey', 'sample-other-user-key');
    wrapper!.unmount();
    wrapper = undefined;
    await flushPromises();
    expect(updateProgress).not.toHaveBeenCalled();
  });

  it('does not clear a reserved personal state for a previous account', async () => {
    await openReader();
    localStorage.setItem('apiKey', 'sample-other-user-key');
    wrapper!.getComponent(ReaderInfoPanel).vm.$emit('remove-tag', 'personal-new');
    await flushPromises();
    expect(removeTagFromArchive).not.toHaveBeenCalled();
  });
});

describe("reader session start and exit collection", () => {
  it.each([[2, 18], [20, 25]])("records the restored opening page %i independently from final page %i", async (start, end) => {
    storedProgress.set("a", progress("a", start));
    const router = await openReader();
    expect(displayedPage()).toBe(start);
    await turnTo(end);
    vi.setSystemTime(Date.now() + 1200);
    await router.push("/library");
    await flushPromises();

    expect(events("exit")).toHaveLength(1);
    expect(events("exit")[0]).toMatchObject({ archiveId: "a", page: end,
      metadata: { startPage: start, endPage: end, totalPages: 80, durationMs: 1200 } });
    expect(updateProgress).toHaveBeenCalledExactlyOnceWith("a", expect.objectContaining({ currentPage: end, readerSessionId: events("open")[0]!.eventKey }));
  });

  it("does not let an autosave or a later cache refresh overwrite the session opening page", async () => {
    const router = await openReader();
    await turnTo(18);
    await vi.advanceTimersByTimeAsync(500);
    await flushPromises();
    expect(queryClient.getQueryData<ReadingProgress>(["progress", "a"])?.currentPage).toBe(18);
    queryClient.setQueryData(["progress", "a"], progress("a", 22, 2));
    await flushPromises();
    expect(displayedPage()).toBe(18);
    await router.push("/library");
    await flushPromises();
    expect(events("exit")[0]?.metadata).toMatchObject({ startPage: 2, endPage: 18 });
  });

  it("keeps the latest page when a stale progress conflict arrives during fast paging", async () => {
    const router = await openReader();
    const latestProgress = deferred<ReadingProgress>();
    vi.mocked(getProgress).mockImplementation(() => latestProgress.promise);
    vi.mocked(updateProgress).mockRejectedValueOnce(
      Object.assign(new Error("Progress version conflict"), { response: { status: 409 } }),
    );

    await turnTo(18);
    await vi.advanceTimersByTimeAsync(500);
    expect(updateProgress).toHaveBeenCalledTimes(1);

    await turnTo(25);
    await vi.advanceTimersByTimeAsync(500);
    expect(updateProgress).toHaveBeenCalledTimes(1);

    latestProgress.resolve(progress("a", 12, 3));
    await flushPromises();

    expect(displayedPage()).toBe(25);
    expect(wrapper!.text()).not.toContain("已同步其他设备的最新进度");
    expect(updateProgress).toHaveBeenCalledTimes(2);
    expect(updateProgress).toHaveBeenLastCalledWith("a", expect.objectContaining({ currentPage: 25, expectedVersion: 3 }));

    await router.push("/library");
    await flushPromises();
  });

  it("keeps arrow shortcuts available to focused reader controls", async () => {
    await openReader();
    await turnTo(18);
    const slider = pageInput().element;
    slider.focus();
    slider.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowRight", bubbles: true }));
    await flushPromises();

    expect(displayedPage()).toBe(18);
  });

  it("starts a new session from the saved position when reopening the same book", async () => {
    const router = await openReader();
    await turnTo(18);
    await router.push("/library");
    await flushPromises();
    await router.push("/reader/a");
    await flushPromises();
    expect(displayedPage()).toBe(18);
    await turnTo(25);
    await router.push("/library");
    await flushPromises();

    expect(events("exit").map((event) => event.metadata?.startPage)).toEqual([2, 18]);
    expect(events("exit").map((event) => event.metadata?.endPage)).toEqual([18, 25]);
    expect(events("open")[0]?.eventKey).not.toBe(events("open")[1]?.eventKey);
  });

  it("closes the old session and restores cached progress when a reused route switches collection members", async () => {
    queryClient.setQueryData(["archive", "b"], archive("b"));
    queryClient.setQueryData(["progress", "b"], progress("b", 20));
    const router = await openReader("?collection=sample-collection&panel=info");
    const readerInstance = wrapper!.findComponent(ReaderView).vm.$;
    await turnTo(18);
    await wrapper!.get('button[aria-label="下一册：Sample b"]').trigger("click");
    await flushPromises();

    expect(router.currentRoute.value.params.id).toBe("b");
    expect(wrapper!.findComponent(ReaderView).vm.$).toBe(readerInstance);
    expect(displayedPage()).toBe(20);
    expect(pageInput().attributes("max")).toBe("80");
    expect(events("exit")).toHaveLength(1);
    expect(events("exit")[0]).toMatchObject({ archiveId: "a", metadata: { startPage: 2, endPage: 18 } });
    expect(updateProgress).toHaveBeenCalledTimes(1);
    await turnTo(25);
    await router.push("/library");
    await flushPromises();
    expect(events("exit")[1]).toMatchObject({ archiveId: "b", metadata: { startPage: 20, endPage: 25 } });
    expect(updateProgress).toHaveBeenCalledTimes(2);
  });

  it("waits for asynchronous initial progress before fixing the opening page", async () => {
    const pending = deferred<ReadingProgress>();
    vi.mocked(getProgress).mockImplementation((id) => id === "a" ? pending.promise : Promise.resolve(progress(id, 1)));
    const router = await openReader();
    expect(displayedPage()).toBe(1);
    pending.resolve(progress("a", 20));
    await flushPromises();
    expect(displayedPage()).toBe(20);
    await turnTo(25);
    await router.push("/library");
    await flushPromises();
    expect(events("exit")[0]?.metadata).toMatchObject({ startPage: 20, endPage: 25 });
  });

  it("ignores a previous book's late progress and does not save or emit a false exit before restoration", async () => {
    const pending = deferred<ReadingProgress>();
    vi.mocked(getProgress).mockImplementation((id) => id === "a" ? pending.promise : Promise.resolve(progress(id, 20)));
    const router = await openReader();
    await router.replace("/reader/b");
    await flushPromises();
    expect(events("exit")).toHaveLength(0);
    expect(updateProgress).not.toHaveBeenCalled();
    pending.resolve(progress("a", 37));
    await flushPromises();
    expect(displayedPage()).toBe(20);
    await turnTo(25);
    await router.push("/library");
    await flushPromises();
    expect(events("exit")).toHaveLength(1);
    expect(events("exit")[0]).toMatchObject({ archiveId: "b", metadata: { startPage: 20, endPage: 25 } });
    expect(updateProgress).toHaveBeenCalledExactlyOnceWith("b", expect.objectContaining({ currentPage: 25 }));
  });

  it("uses the restored progress page count if archive details are still loading on exit", async () => {
    const pendingArchive = deferred<Archive>();
    vi.mocked(getArchive).mockReturnValue(pendingArchive.promise);
    const router = await openReader();
    expect(displayedPage()).toBe(2);
    await turnTo(18);
    await router.push("/library");
    await flushPromises();
    expect(events("exit")[0]?.metadata).toMatchObject({ startPage: 2, endPage: 18, totalPages: 80 });
    pendingArchive.resolve(archive("a"));
    await flushPromises();
  });

  it("does not overwrite unknown progress or create quick-exit feedback after an initial fetch failure", async () => {
    vi.mocked(getProgress).mockRejectedValue(new Error("Sample network failure"));
    const router = await openReader();
    await router.push("/library");
    await flushPromises();
    expect(events("exit")).toHaveLength(0);
    expect(updateProgress).not.toHaveBeenCalled();
  });

  it("records page one for a new book's default progress", async () => {
    storedProgress.set("a", progress("a", 1));
    const router = await openReader();
    await turnTo(18);
    await router.push("/library");
    await flushPromises();
    expect(events("exit")[0]?.metadata).toMatchObject({ startPage: 1, endPage: 18 });
  });

  it("deduplicates concurrent exits and excludes final-save latency from duration", async () => {
    const router = await openReader();
    await turnTo(18);
    const saved = deferred<ReadingProgress>();
    vi.mocked(updateProgress).mockReturnValue(saved.promise);
    vi.setSystemTime(Date.now() + 1200);
    const switchBook = router.push("/reader/b");
    await flushPromises();
    const leaveReader = router.push("/library");
    await flushPromises();
    expect(events("exit")).toHaveLength(0);
    expect(updateProgress).toHaveBeenCalledTimes(1);
    vi.setSystemTime(Date.now() + 5000);
    saved.resolve(progress("a", 18, 1));
    await Promise.all([switchBook, leaveReader]);
    await flushPromises();
    expect(events("exit")).toHaveLength(1);
    expect(events("exit")[0]?.metadata).toMatchObject({ startPage: 2, endPage: 18, durationMs: 1200 });
    expect(updateProgress).toHaveBeenCalledTimes(1);
    expect(router.currentRoute.value.name).toBe("library");
  });
});

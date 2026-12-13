// @vitest-environment jsdom

import { mount, flushPromises } from "@vue/test-utils";
import { createPinia } from "pinia";
import { QueryClient, VueQueryPlugin } from "@tanstack/vue-query";
import { nextTick } from "vue";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import RandomCarousel from "@/components/library/RandomCarousel.vue";
import ArchiveThumbnailCard from "@/components/ArchiveThumbnailCard.vue";
import type { Tag } from "@/types/api";

const apiMocks = vi.hoisted(() => ({
  getRandomArchiveSession: vi.fn(),
  getArchiveThumbnail: vi.fn(),
  reportRandomRecommendationImpressions: vi.fn(),
}));

vi.mock("@/utils/api", () => ({
  getRandomArchiveSession: apiMocks.getRandomArchiveSession,
  getArchiveThumbnail: apiMocks.getArchiveThumbnail,
  reportRandomRecommendationImpressions:
    apiMocks.reportRandomRecommendationImpressions,
}));

class FakeIntersectionObserver {
  static instances: FakeIntersectionObserver[] = [];

  private readonly callback: IntersectionObserverCallback;
  private readonly elements: Element[] = [];
  private records: IntersectionObserverEntry[] = [];

  constructor(callback: IntersectionObserverCallback) {
    this.callback = callback;
    FakeIntersectionObserver.instances.push(this);
  }

  observe(element: Element) {
    this.elements.push(element);
  }

  unobserve() {}

  disconnect() {}

  takeRecords(): IntersectionObserverEntry[] {
    return this.records.splice(0);
  }

  observedPositions(): number[] {
    return this.elements.map((element) =>
      Number((element as HTMLElement).dataset.position),
    );
  }

  trigger(positions: number[], queued = false) {
    const entries = this.elements
      .filter((element) =>
        positions.includes(Number((element as HTMLElement).dataset.position)),
      )
      .map(
        (target) =>
          ({
            isIntersecting: true,
            intersectionRatio: 1,
            target,
          }) as IntersectionObserverEntry,
      );
    if (queued) this.records.push(...entries);
    else this.callback(entries, this as unknown as IntersectionObserver);
  }
}

const session = {
  sessionId: "session-1",
  algorithmVariant: "weighted-v1",
  archives: Array.from({ length: 6 }, (_, index) => ({
    id: `archive-${index}`,
    title: `Archive ${index}`,
  })),
};

const mountCarousel = (props: { searchQuery?: string } = {}, realCards = false) =>
  mount(RandomCarousel, {
    props,
    global: {
      plugins: [
        createPinia(),
        [
          VueQueryPlugin,
          {
            queryClient: new QueryClient({
              defaultOptions: { queries: { retry: false } },
            }),
          },
        ],
      ],
      stubs: { ArchiveThumbnailCard: !realCards },
    },
  });

describe("RandomCarousel impressions", () => {
  beforeEach(() => {
    let sessionRequests = 0;
    apiMocks.getRandomArchiveSession.mockImplementation(() =>
      Promise.resolve(
        sessionRequests++ === 0
          ? session
          : { ...session, sessionId: `session-${sessionRequests}` },
      ),
    );
    apiMocks.reportRandomRecommendationImpressions.mockResolvedValue(undefined);
    FakeIntersectionObserver.instances = [];
    vi.stubGlobal("IntersectionObserver", FakeIntersectionObserver);
    vi.stubGlobal("localStorage", { getItem: vi.fn().mockReturnValue(null), setItem: vi.fn() });
  });

  afterEach(() => {
    vi.useRealTimers();
    vi.unstubAllGlobals();
    vi.clearAllMocks();
  });

  it("forwards card tag selection without opening a book or reporting an impression", async () => {
    const wrapper = mountCarousel();
    await flushPromises();
    const tag: Tag = {
      id: "sample-tag",
      namespace: "genre",
      name: "sample",
    };

    wrapper.getComponent(ArchiveThumbnailCard).vm.$emit("tag-click", tag);
    await nextTick();

    expect(wrapper.emitted("tag-click")).toEqual([[tag]]);
    expect(wrapper.emitted("open-archive")).toBeUndefined();
    expect(wrapper.emitted("archive-contextmenu")).toBeUndefined();
    expect(apiMocks.reportRandomRecommendationImpressions).not.toHaveBeenCalled();
    expect(apiMocks.getRandomArchiveSession).toHaveBeenCalledTimes(1);
    wrapper.unmount();
  });

  it("resets a filtered session before binding its observer without resetting the same session", async () => {
    const wrapper = mountCarousel();
    await flushPromises();
    const root = wrapper.get(".carousel-scroll").element as HTMLElement;
    root.scrollLeft = 600;
    const order: string[] = [];
    let left = root.scrollLeft;
    Object.defineProperty(root, "scrollLeft", {
      configurable: true,
      get: () => left,
      set: (value: number) => { left = value; order.push("reset"); },
    });
    const observerSpy = vi.spyOn(FakeIntersectionObserver.prototype, "observe")
      .mockImplementation(function (this: FakeIntersectionObserver) {
        order.push("observe");
        expect(root.scrollLeft).toBe(0);
      });
    await wrapper.setProps({ searchQuery: "sample-filter" });
    await flushPromises();
    expect(order).toEqual(["reset", ...Array(6).fill("observe")]);
    expect(apiMocks.reportRandomRecommendationImpressions).not.toHaveBeenCalled();
    observerSpy.mockRestore();

    // A refresh returning the identical session must not unexpectedly move its shelf.
    root.scrollLeft = 450;
    apiMocks.getRandomArchiveSession.mockResolvedValue({ ...session, sessionId: "session-2" });
    await wrapper.get('[aria-label="换一批随机精选"]').trigger("click");
    await flushPromises();
    expect(root.scrollLeft).toBe(450);
    wrapper.unmount();
  });

  it("reports each card that entered the viewport exactly once", async () => {
    const wrapper = mountCarousel();
    await flushPromises();
    await nextTick();
    await nextTick();

    const observer = FakeIntersectionObserver.instances.at(-1);
    expect(observer).toBeDefined();
    expect(observer?.observedPositions()).toEqual([0, 1, 2, 3, 4, 5]);

    observer?.trigger([0, 2, 4]);
    await new Promise((resolve) => setTimeout(resolve, 450));

    expect(
      apiMocks.reportRandomRecommendationImpressions,
    ).toHaveBeenCalledTimes(1);
    expect(
      apiMocks.reportRandomRecommendationImpressions,
    ).toHaveBeenCalledWith("session-1", [0, 2, 4]);

    observer?.trigger([0, 2]);
    await new Promise((resolve) => setTimeout(resolve, 450));
    expect(
      apiMocks.reportRandomRecommendationImpressions,
    ).toHaveBeenCalledTimes(1);

    wrapper.unmount();
  });

  it("reports every visible card on a wide layout", async () => {
    const wrapper = mountCarousel();
    await flushPromises();
    await nextTick();
    await nextTick();

    const observer = FakeIntersectionObserver.instances.at(-1);
    observer?.trigger([0, 1, 2, 3, 4, 5]);
    await new Promise((resolve) => setTimeout(resolve, 450));

    expect(
      apiMocks.reportRandomRecommendationImpressions,
    ).toHaveBeenCalledWith("session-1", [0, 1, 2, 3, 4, 5]);

    wrapper.unmount();
  });

  it("submits queued impressions before a fast refresh and retries a failed batch afterward", async () => {
    vi.useFakeTimers();
    let rejectReport!: (error: Error) => void;
    apiMocks.reportRandomRecommendationImpressions.mockImplementationOnce(() =>
      new Promise<void>((_resolve, reject) => { rejectReport = reject; }),
    );
    const wrapper = mountCarousel({ searchQuery: "retry-sample" });
    await flushPromises();
    const shelf = wrapper.get(".carousel-scroll").element;
    Object.defineProperty(shelf, "scrollTo", { value: vi.fn() });

    const [observer] = FakeIntersectionObserver.instances.slice(-1);
    observer.trigger([4]);
    observer.trigger([5], true);
    const refresh = wrapper.get('[aria-label="换一批随机精选"]');
    await Promise.all([refresh.trigger("click"), refresh.trigger("click")]);
    expect(apiMocks.reportRandomRecommendationImpressions.mock.calls).toEqual([["session-1", [4, 5]]]);
    expect(apiMocks.getRandomArchiveSession).toHaveBeenCalledTimes(1);
    expect(refresh.attributes("disabled")).toBeDefined();

    rejectReport(new Error("Temporary report failure"));
    await flushPromises();
    expect(apiMocks.getRandomArchiveSession).toHaveBeenCalledTimes(2);
    await vi.advanceTimersByTimeAsync(500);
    expect(apiMocks.reportRandomRecommendationImpressions.mock.calls).toEqual([
      ["session-1", [4, 5]],
      ["session-1", [4, 5]],
    ]);
    wrapper.unmount();
  });

  it("renders a genuinely new response without waiting for pending thumbnail requests", async () => {
    const nextArchives = session.archives.map((archive) => ({
      ...archive,
      id: `next-${archive.id}`,
    }));
    apiMocks.getRandomArchiveSession
      .mockResolvedValueOnce(session)
      .mockResolvedValueOnce({ ...session, sessionId: "next-session", archives: nextArchives });
    apiMocks.getArchiveThumbnail.mockImplementation(() => new Promise(() => {}));
    const wrapper = mountCarousel({}, true);
    await flushPromises();
    expect(apiMocks.getArchiveThumbnail).toHaveBeenCalledTimes(6);
    const shelf = wrapper.get(".carousel-scroll").element;
    Object.defineProperty(shelf, "scrollTo", { value: vi.fn() });

    await wrapper.get('[aria-label="换一批随机精选"]').trigger("click");
    await flushPromises();
    expect(apiMocks.getRandomArchiveSession).toHaveBeenCalledTimes(2);
    expect(apiMocks.getArchiveThumbnail).toHaveBeenCalledTimes(12);
    expect(wrapper.findAll("[data-book-id]").map((card) => card.attributes("data-book-id")))
      .toEqual(nextArchives.map((archive) => archive.id));
    expect(wrapper.get('[aria-label="换一批随机精选"]').attributes("disabled")).toBeUndefined();
    expect(apiMocks.reportRandomRecommendationImpressions).not.toHaveBeenCalled();
    wrapper.unmount();
  });

  it("waits for in-flight and newly discovered exposure persistence before drawing again", async () => {
    vi.useFakeTimers();
    let acknowledgeReport!: () => void;
    apiMocks.reportRandomRecommendationImpressions.mockImplementationOnce(() =>
      new Promise<void>((resolve) => { acknowledgeReport = resolve; }),
    );
    const wrapper = mountCarousel();
    await flushPromises();
    Object.defineProperty(wrapper.get(".carousel-scroll").element, "scrollTo", { value: vi.fn() });
    const observer = FakeIntersectionObserver.instances.at(-1)!;
    observer.trigger([4]);
    await vi.advanceTimersByTimeAsync(400);
    observer.trigger([5], true);

    await wrapper.get('[aria-label="换一批随机精选"]').trigger("click");
    expect(apiMocks.getRandomArchiveSession).toHaveBeenCalledTimes(1);
    acknowledgeReport();
    await flushPromises();

    expect(apiMocks.reportRandomRecommendationImpressions.mock.calls).toEqual([
      ["session-1", [4]],
      ["session-1", [5]],
    ]);
    expect(apiMocks.getRandomArchiveSession).toHaveBeenCalledTimes(2);
    expect(apiMocks.getRandomArchiveSession.mock.invocationCallOrder[1]).toBeGreaterThan(
      apiMocks.reportRandomRecommendationImpressions.mock.invocationCallOrder[1],
    );
    wrapper.unmount();
  });

  it("keeps a late outgoing-session failure and stale observer callback separate from the new session", async () => {
    vi.useFakeTimers();
    let rejectOutgoing!: (error: Error) => void;
    apiMocks.reportRandomRecommendationImpressions.mockImplementationOnce(() =>
      new Promise<void>((_resolve, reject) => { rejectOutgoing = reject; }),
    );
    const wrapper = mountCarousel({ searchQuery: "late-sample" });
    await flushPromises();
    const [outgoingObserver] = FakeIntersectionObserver.instances.slice(-1);
    outgoingObserver.trigger([5]);
    await vi.advanceTimersByTimeAsync(400);
    expect(apiMocks.reportRandomRecommendationImpressions.mock.calls).toEqual([["session-1", [5]]]);

    await wrapper.setProps({ searchQuery: "new-sample" });
    await flushPromises();
    expect(apiMocks.getRandomArchiveSession).toHaveBeenCalledTimes(2);
    const [newObserver] = FakeIntersectionObserver.instances.slice(-1);
    expect(newObserver).not.toBe(outgoingObserver);
    outgoingObserver.trigger([3]);
    newObserver.trigger([5]);
    rejectOutgoing(new Error("Late outgoing failure"));
    await flushPromises();
    await vi.advanceTimersByTimeAsync(500);
    expect(apiMocks.reportRandomRecommendationImpressions.mock.calls).toEqual([
      ["session-1", [5]],
      ["session-2", [5]],
      ["session-1", [5]],
    ]);
    wrapper.unmount();
  });

  it("stops after two background retries", async () => {
    vi.useFakeTimers();
    apiMocks.reportRandomRecommendationImpressions.mockRejectedValue(new Error("Unavailable"));
    const wrapper = mountCarousel();
    await flushPromises();
    FakeIntersectionObserver.instances.at(-1)?.trigger([4]);
    await vi.advanceTimersByTimeAsync(10_000);
    expect(apiMocks.reportRandomRecommendationImpressions.mock.calls).toEqual([
      ["session-1", [4]],
      ["session-1", [4]],
      ["session-1", [4]],
    ]);
    wrapper.unmount();
  });

  it("bounds retries after unmount and leaves no impression timer running", async () => {
    vi.useFakeTimers();
    apiMocks.reportRandomRecommendationImpressions.mockRejectedValue(new Error("Unavailable"));
    const wrapper = mountCarousel({ searchQuery: "unmount-sample" });
    await flushPromises();
    await nextTick();
    await nextTick();
    FakeIntersectionObserver.instances.at(-1)?.trigger([4]);
    wrapper.unmount();
    await flushPromises();
    expect(apiMocks.reportRandomRecommendationImpressions).toHaveBeenCalledTimes(1);
    await vi.advanceTimersByTimeAsync(3000);
    expect(apiMocks.reportRandomRecommendationImpressions).toHaveBeenCalledTimes(1);
  });

  it("exposes the shelf collapse state and restores the controls", async () => {
    const wrapper = mountCarousel();
    await flushPromises();

    const toggle = wrapper.get('[aria-controls="random-shelf-content"]');
    expect(toggle.attributes("aria-expanded")).toBe("true");
    expect(wrapper.find('#random-shelf-content').exists()).toBe(true);
    expect(wrapper.get('[aria-label="换一批随机精选"]').text()).toContain("换一批");

    await toggle.trigger("click");
    expect(toggle.attributes("aria-expanded")).toBe("false");
    expect(wrapper.find('#random-shelf-content').exists()).toBe(false);
    expect(wrapper.find('[aria-label="换一批随机精选"]').exists()).toBe(false);

    await toggle.trigger("click");
    expect(toggle.attributes("aria-expanded")).toBe("true");
    expect(wrapper.find('#random-shelf-content').exists()).toBe(true);
    wrapper.unmount();
  });

  it("offers recovery instead of an empty shelf after a request failure", async () => {
    apiMocks.getRandomArchiveSession.mockRejectedValue(new Error("Sample unavailable"));
    const wrapper = mountCarousel();
    await vi.waitFor(() => expect(wrapper.text()).toContain("精选加载失败"), { timeout: 3000 });
    expect(wrapper.text()).not.toContain("暂无随机漫画");

    apiMocks.getRandomArchiveSession.mockResolvedValue(session);
    Object.defineProperty(wrapper.get(".carousel-scroll").element, "scrollTo", { value: vi.fn() });
    await wrapper.get('#random-shelf-content button').trigger("click");
    await vi.waitFor(() => expect(wrapper.findAll(".carousel-item")).toHaveLength(6));
    expect(wrapper.text()).not.toContain("精选加载失败");
    wrapper.unmount();
  });

  it("keeps refresh-failure recovery outside the horizontal shelf while retaining cached books", async () => {
    const wrapper = mountCarousel();
    await flushPromises();
    expect(wrapper.findAll(".carousel-item")).toHaveLength(6);
    Object.defineProperty(wrapper.get(".carousel-scroll").element, "scrollTo", { value: vi.fn() });

    apiMocks.getRandomArchiveSession.mockRejectedValue(new Error("Sample refresh unavailable"));
    await wrapper.get('[aria-label="换一批随机精选"]').trigger("click");
    await vi.waitFor(() => expect(wrapper.find('[role="status"]').exists()).toBe(true), { timeout: 3000 });
    expect(wrapper.findAll(".carousel-item")).toHaveLength(6);
    expect(wrapper.find('.carousel-scroll [role="status"]').exists()).toBe(false);

    apiMocks.getRandomArchiveSession.mockResolvedValue(session);
    await wrapper.get('[role="status"] button').trigger("click");
    await vi.waitFor(() => expect(wrapper.find('[role="status"]').exists()).toBe(false));
    wrapper.unmount();
  });

  it.each([false, true])("scrolls the existing shelf with reduced-motion preference %s and correct end states", async (reduced) => {
    vi.stubGlobal("matchMedia", vi.fn().mockReturnValue({ matches: reduced }));
    const wrapper = mountCarousel();
    await flushPromises();
    const shelf = wrapper.get('[aria-label="随机精选书架"]');
    const root = shelf.element as HTMLElement;
    const scrollBy = vi.fn();
    Object.defineProperties(root, {
      clientWidth: { configurable: true, value: 600 },
      scrollWidth: { configurable: true, value: 1200 },
      scrollLeft: { configurable: true, writable: true, value: 0 },
      scrollBy: { value: scrollBy },
    });
    await shelf.trigger("scroll");
    expect(wrapper.get('[aria-label="上一组精选"]').attributes("disabled")).toBeDefined();
    expect(wrapper.get('[aria-label="下一组精选"]').attributes("disabled")).toBeUndefined();
    await wrapper.get('[aria-label="下一组精选"]').trigger("click");
    expect(scrollBy).toHaveBeenCalledWith({ left: 600, behavior: reduced ? "auto" : "smooth" });
    root.scrollLeft = 600;
    await shelf.trigger("scroll");
    expect(wrapper.get('[aria-label="下一组精选"]').attributes("disabled")).toBeDefined();
    await shelf.trigger("keydown", { key: "ArrowLeft" });
    expect(scrollBy).toHaveBeenLastCalledWith({ left: -600, behavior: reduced ? "auto" : "smooth" });
    wrapper.unmount();
  });

  it("does not report when the carousel stays on the first screen", async () => {
    const wrapper = mountCarousel();
    await flushPromises();
    await nextTick();
    await nextTick();

    await new Promise((resolve) => setTimeout(resolve, 450));
    expect(
      apiMocks.reportRandomRecommendationImpressions,
    ).not.toHaveBeenCalled();

    wrapper.unmount();
  });
});

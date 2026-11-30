// @vitest-environment jsdom

import { mount, flushPromises } from "@vue/test-utils";
import { createPinia } from "pinia";
import { QueryClient, VueQueryPlugin } from "@tanstack/vue-query";
import { nextTick } from "vue";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import RandomCarousel from "@/components/library/RandomCarousel.vue";

const apiMocks = vi.hoisted(() => ({
  getRandomArchiveSession: vi.fn(),
  reportRandomRecommendationImpressions: vi.fn(),
}));

vi.mock("@/utils/api", () => ({
  getRandomArchiveSession: apiMocks.getRandomArchiveSession,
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

const mountCarousel = (props: { searchQuery?: string } = {}) =>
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
      stubs: { ArchiveThumbnailCard: true },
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
    const refresh = wrapper.get('button[title="刷新"]');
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

// @vitest-environment jsdom

import { flushPromises, mount } from "@vue/test-utils";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { defineComponent, h } from "vue";
import CollectionDetailPanel from "./CollectionDetailPanel.vue";
import type { CollectionDetail, ReadingProgress } from "@/types/api";

const mocks = vi.hoisted(() => ({
  getArchiveThumbnail: vi.fn(),
  getBatchProgress: vi.fn(),
  applyCollectionReview: vi.fn(),
}));
vi.mock("@/utils/api", () => mocks);

const BaseSidePanelStub = defineComponent({
  setup(_, { slots }) {
    return () => h("div", slots.default?.());
  },
});

const detail: CollectionDetail = {
  collection: {
    id: "sample-collection",
    displayTitle: "山间手记",
    status: "manual",
    isManualLocked: true,
    memberCount: 1,
    contentCount: 1,
    variantGroupCount: 0,
    variantCount: 0,
    reviewCount: 0,
    matchedMemberCount: 0,
  },
  members: [
    {
      archive: {
        id: "sample-archive",
        title: "山间手记 第一卷",
        path: "/samples/mountain-journal.cbz",
        pageCount: 100,
        fileSize: 1024,
        hash: "sample-hash",
        createdAt: "2026-12-01T08:00:00Z",
        updatedAt: "2026-12-01T08:00:00Z",
        tags: [],
      },
      matchesFilter: false,
      unitType: "volume",
      volumeNumber: "1",
      sortKey: 1,
      confidence: 1,
      membershipSource: "manual",
      isManualLocked: true,
    },
  ],
};

const savedProgress: ReadingProgress = {
  id: "sample-progress",
  archiveId: "sample-archive",
  userId: "sample-user",
  currentPage: 50,
  totalPages: 100,
  progressPercentage: 0.5,
  lastReadAt: "2026-12-01T08:00:00Z",
  version: 1,
};

const wrappers: ReturnType<typeof mount>[] = [];

beforeEach(() => {
  mocks.getArchiveThumbnail.mockResolvedValue("");
  mocks.getBatchProgress.mockResolvedValue([]);
});
afterEach(() => {
  wrappers.forEach((wrapper) => wrapper.unmount());
  wrappers.length = 0;
  vi.clearAllMocks();
});

const mountPanel = async (
  progress?: ReadingProgress,
  props: { detail?: CollectionDetail; hasMemberFilter?: boolean } = {},
) => {
  mocks.getBatchProgress.mockResolvedValue(progress ? [progress] : []);
  const wrapper = mount(CollectionDetailPanel, {
    props: { show: true, detail: props.detail ?? detail, hasMemberFilter: props.hasMemberFilter },
    global: {
      stubs: {
        BaseSidePanel: BaseSidePanelStub,
        ArchiveLikeButton: true,
      },
    },
  });
  wrappers.push(wrapper);
  await flushPromises();
  return wrapper;
};

const expectProgress = (
  wrapper: ReturnType<typeof mount>,
  label: string,
  width: string,
) => {
  const member = wrapper.get('[role="button"]');
  expect(member.get("span.shrink-0").text()).toBe(label);
  expect((member.get(".h-full").element as HTMLElement).style.width).toBe(width);
};

describe("CollectionDetailPanel reading progress", () => {
  it("shows unread with an empty bar when progress is absent", async () => {
    const wrapper = await mountPanel();
    expect(mocks.getBatchProgress).toHaveBeenCalledWith(["sample-archive"]);
    expectProgress(wrapper, "未读", "0%");
  });

  it("recognizes synthetic unread records despite page 1 and a timestamp", async () => {
    const wrapper = await mountPanel({
      ...savedProgress,
      id: "",
      currentPage: 1,
      progressPercentage: 0,
      version: 0,
    });
    expectProgress(wrapper, "未读", "0%");
  });

  it.each([
    [0, "0%"],
    [0.01, "1%"],
  ])("does not label a saved first page with ratio %s unread", async (ratio, label) => {
    const wrapper = await mountPanel({
      ...savedProgress,
      currentPage: 1,
      progressPercentage: ratio,
    });
    expectProgress(wrapper, label, label);
  });

  it.each([
    [0.5, "50%"],
    [1, "100%"],
    [0.456, "46%"],
    [-0.5, "0%"],
    [1.5, "100%"],
    [Number.MAX_VALUE, "100%"],
    [NaN, "0%"],
    [Infinity, "0%"],
    [-Infinity, "0%"],
    [undefined, "0%"],
    [null, "0%"],
    ["0.5", "0%"],
  ])("renders ratio %s safely with matching text and bar", async (ratio, label) => {
    const wrapper = await mountPanel({
      ...savedProgress,
      // Exercise malformed responses without weakening the API contract.
      progressPercentage: ratio as number,
    });
    expectProgress(wrapper, label, label);
  });

  it("keeps member filter and loaded covers across a personal tag patch", async () => {
    const matchedDetail: CollectionDetail = {
      ...detail,
      members: detail.members.map((member) => ({ ...member, matchesFilter: true })),
    };
    const wrapper = await mountPanel(undefined, { detail: matchedDetail, hasMemberFilter: true });
    const toggle = wrapper.get('input[type="checkbox"]');
    await toggle.setValue(true);
    expect((toggle.element as HTMLInputElement).checked).toBe(true);
    vi.clearAllMocks();
    const patched: CollectionDetail = {
      ...matchedDetail,
      members: matchedDetail.members.map((member) => ({
        ...member,
        archive: { ...member.archive, tags: [{ id: "personal-liked", namespace: "personal", name: "liked" }] },
      })),
    };
    await wrapper.setProps({ detail: patched });
    await flushPromises();
    expect((wrapper.get('input[type="checkbox"]').element as HTMLInputElement).checked).toBe(true);
    expect(mocks.getArchiveThumbnail).not.toHaveBeenCalled();
    expect(mocks.getBatchProgress).not.toHaveBeenCalled();
    // The open/read target is its own button; actions are no longer nested inside it.
    expect(wrapper.get('[role="button"]').find("button").exists()).toBe(false);
    expect(wrapper.get('[role="button"]').attributes("aria-label")).toBe("阅读 山间手记 第一卷");
  });
});

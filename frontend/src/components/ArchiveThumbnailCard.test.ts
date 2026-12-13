// @vitest-environment jsdom

import { flushPromises, mount } from "@vue/test-utils";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { QueryClient, VueQueryPlugin } from '@tanstack/vue-query';
import ArchiveThumbnailCard from "./ArchiveThumbnailCard.vue";
import type { Archive } from "@/types/api";

const mocks = vi.hoisted(() => ({ getArchiveThumbnail: vi.fn() }));
vi.mock("@/utils/api", () => mocks);
vi.mock("@/stores/titleDisplay", () => ({
  useTitleDisplayStore: () => ({ displayTranslatedTitle: false }),
}));

const archive: Archive = {
  id: "sample-mountain-journal",
  title: "山间手记 第一卷",
  path: "/samples/mountain-journal.cbz",
  pageCount: 48,
  fileSize: 8704000,
  hash: "sample-hash",
  createdAt: "2026-11-20T08:00:00Z",
  updatedAt: "2026-11-20T08:00:00Z",
  tags: [
    { id: "tag-nature", namespace: "genre", name: "nature", localizedName: "自然" },
    { id: "personal-new", namespace: "personal", name: "new" },
  ],
};

const revokeObjectURL = vi.fn();

beforeEach(() => {
  mocks.getArchiveThumbnail.mockResolvedValue("blob:sample-cover");
  vi.stubGlobal("URL", { revokeObjectURL });
});
afterEach(() => {
  vi.unstubAllGlobals();
  vi.clearAllMocks();
});

describe("ArchiveThumbnailCard accessible interactions", () => {
  it("provides a named native button for opening the book", async () => {
    const wrapper = mount(ArchiveThumbnailCard, { props: { archive }, global: { plugins: [[VueQueryPlugin, { queryClient: new QueryClient() }]] } });
    const open = wrapper.get('button[aria-label="阅读 山间手记 第一卷"]');
    await open.trigger("click");
    expect(wrapper.emitted("click")).toHaveLength(1);
    wrapper.unmount();
  });

  it("keeps tag filtering separate from opening the book", async () => {
    const wrapper = mount(ArchiveThumbnailCard, { props: { archive }, global: { plugins: [[VueQueryPlugin, { queryClient: new QueryClient() }]] } });
    await wrapper.get('button[aria-label="按标签筛选：题材:自然"]').trigger("click");
    expect(wrapper.emitted("tag-click")?.[0]).toEqual([archive.tags[0]]);
    expect(wrapper.emitted("click")).toBeUndefined();
    wrapper.unmount();
  });

  it("uses a readable new-item label without listing the personal tag", () => {
    const wrapper = mount(ArchiveThumbnailCard, { props: { archive }, global: { plugins: [[VueQueryPlugin, { queryClient: new QueryClient() }]] } });
    expect(wrapper.text()).toContain("新入库");
    expect(wrapper.text()).not.toContain("NEW");
    expect(wrapper.findAll(".tag-chip")).toHaveLength(1);
    wrapper.unmount();
  });

  it("does not show a like control on list cards", () => {
    const wrapper = mount(ArchiveThumbnailCard, { props: { archive }, global: { plugins: [[VueQueryPlugin, { queryClient: new QueryClient() }]] } });
    expect(wrapper.find('.archive-like').exists()).toBe(false);
    expect(wrapper.findAll('button').some(button => /喜欢/.test(button.attributes('aria-label') ?? button.text()))).toBe(false);
    wrapper.unmount();
  });

  it("previews content first and reveals only the remaining tags without opening the card", async () => {
    const tags = [
      { id: 'sample-date', namespace: 'date_added', name: '1793567336' },
      { id: 'sample-iso', namespace: 'date_added_iso8601', name: '2026-11-01T21:08:56Z' },
      ...['自然', '日常', '旅行', '山间'].map((name, index) => ({ id: `sample-content-${index}`, namespace: 'genre', name })),
    ];
    const wrapper = mount(ArchiveThumbnailCard, { props: { archive: { ...archive, tags } }, attachTo: document.body });
    expect(wrapper.findAll('.tag-chip').map(chip => chip.text())).toEqual(['自然', '日常', '旅行']);
    await wrapper.get('.archive-tag-overflow-trigger').trigger('click');
    await flushPromises();
    const panel = document.querySelector('.archive-tag-popover')!;
    expect(Array.from(panel.querySelectorAll('button')).map(button => button.textContent)).toEqual(['题材:山间', 'date_added:1793567336', 'date_added_iso8601:2026-11-01T21:08:56Z']);
    (panel.querySelector('button') as HTMLButtonElement).click();
    await flushPromises();
    expect(wrapper.emitted('tag-click')?.[0]).toEqual([tags[5]]);
    expect(wrapper.emitted('click')).toBeUndefined();
    wrapper.unmount();
  });

  it("keeps mobile previews compact and counts all remaining tags", () => {
    vi.stubGlobal('matchMedia', () => ({ matches: true, addEventListener: vi.fn(), removeEventListener: vi.fn() }));
    const tags = ['自然', '日常', '旅行', '山间'].map((name, index) => ({ id: `sample-mobile-${index}`, namespace: 'genre', name }));
    const wrapper = mount(ArchiveThumbnailCard, { props: { archive: { ...archive, tags } } });
    expect(wrapper.findAll('.tag-chip').map(chip => chip.text())).toEqual(['自然']);
    expect(wrapper.get('.archive-tag-overflow-trigger').text()).toBe('+3');
    wrapper.unmount();
  });

  it("does not start the card long-press gesture from the mobile tag preview", async () => {
    vi.useFakeTimers();
    const wrapper = mount(ArchiveThumbnailCard, { props: { archive } });
    await wrapper.get('.tag-chip').trigger('touchstart', { touches: [{ clientX: 10, clientY: 10 }] });
    vi.advanceTimersByTime(600);
    expect(wrapper.emitted('contextmenu')).toBeUndefined();
    wrapper.unmount();
    vi.useRealTimers();
  });

  it("shows a fallback after a broken image and releases its blob", async () => {
    const wrapper = mount(ArchiveThumbnailCard, { props: { archive }, global: { plugins: [[VueQueryPlugin, { queryClient: new QueryClient() }]] } });
    await flushPromises();
    await wrapper.get("img").trigger("error");
    expect(wrapper.find("img").exists()).toBe(false);
    expect(wrapper.find('[aria-label="暂无封面"]').exists()).toBe(true);
    expect(revokeObjectURL).toHaveBeenCalledWith("blob:sample-cover");
    wrapper.unmount();
  });

  it("releases the thumbnail on unmount", async () => {
    const wrapper = mount(ArchiveThumbnailCard, { props: { archive }, global: { plugins: [[VueQueryPlugin, { queryClient: new QueryClient() }]] } });
    await flushPromises();
    wrapper.unmount();
    expect(revokeObjectURL).toHaveBeenCalledWith("blob:sample-cover");
  });

  it("releases a thumbnail that resolves after unmount", async () => {
    let resolve!: (value: string) => void;
    mocks.getArchiveThumbnail.mockReturnValue(new Promise<string>((done) => { resolve = done; }));
    const wrapper = mount(ArchiveThumbnailCard, { props: { archive }, global: { plugins: [[VueQueryPlugin, { queryClient: new QueryClient() }]] } });
    wrapper.unmount();
    resolve("blob:late-cover");
    await flushPromises();
    expect(revokeObjectURL).toHaveBeenCalledWith("blob:late-cover");
  });
});

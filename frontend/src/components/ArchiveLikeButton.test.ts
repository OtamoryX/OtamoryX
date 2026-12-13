// @vitest-environment jsdom
import { flushPromises, mount } from '@vue/test-utils';
import { QueryClient, VueQueryPlugin } from '@tanstack/vue-query';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import ArchiveLikeButton from './ArchiveLikeButton.vue';
import { resetPersonalState } from '@/composables/useArchiveLike';
import type { Archive } from '@/types/api';

const http = vi.hoisted(() => ({
  put: vi.fn(), interceptors: { request: { use: vi.fn() }, response: { use: vi.fn() } },
}));
vi.mock('axios', () => ({ default: { create: () => http } }));
const book: Archive = { id: 'sample-journal', title: '山间手记', path: '/sample/journal.cbz', pageCount: 12, fileSize: 100, hash: 'sample', createdAt: '2026-01-01', updatedAt: '2026-01-01', tags: [{ id: 'personal-new', namespace: 'personal', name: 'new' }] };
let client: QueryClient;
const wrappers: ReturnType<typeof mount>[] = [];
const show = (archive = book, variant: 'card' | 'menu' | 'reader' = 'card') => {
  const wrapper = mount(ArchiveLikeButton, { props: { archive, variant }, global: { plugins: [[VueQueryPlugin, { queryClient: client }]] } });
  wrappers.push(wrapper);
  return wrapper;
};
const isLiked = (archive: Archive) => archive.tags.some((tag) => tag.namespace === 'personal' && tag.name === 'liked');

beforeEach(() => {
  client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  const storage = new Map([['user', JSON.stringify({ id: 'sample-user' })]]);
  vi.stubGlobal('localStorage', { getItem: (key: string) => storage.get(key), setItem: vi.fn((key: string, value: string) => storage.set(key, value)) });
  http.put.mockResolvedValue({ data: { liked: true, version: 1 } });
});
afterEach(() => {
  wrappers.splice(0).forEach((wrapper) => wrapper.unmount());
  client.clear();
  vi.clearAllMocks();
  vi.unstubAllGlobals();
});

describe('shared personal like action', () => {
  it('optimistically updates every occurrence and calls only PUT /like; then cancels', async () => {
    let finish!: (value: unknown) => void;
    http.put.mockReturnValueOnce(new Promise((resolve) => { finish = resolve; }));
    const keys = [['archive', book.id], ['archives'], ['randomArchives'], ['collection', 'sample'], ['versionGroups']];
    client.setQueryData(keys[0]!, book);
    client.setQueryData(keys[1]!, { data: [book], total: 1 });
    client.setQueryData(keys[2]!, { sessionId: 'sample-session', archives: [book] });
    client.setQueryData(keys[3]!, { members: [{ archive: book }] });
    client.setQueryData(keys[4]!, [{ members: [{ archive: book }] }]);
    const card = show();
    const menu = show(book, 'menu');
    const reader = show(book, 'reader');
    const invalidate = vi.spyOn(client, 'invalidateQueries');
    await card.get('button').trigger('click');
    await flushPromises();
    expect(card.get('button').attributes('aria-pressed')).toBe('true');
    expect(menu.get('button').attributes('aria-checked')).toBe('true');
    expect(reader.get('button').attributes('disabled')).toBeDefined();
    expect(http.put).toHaveBeenCalledExactlyOnceWith('/archives/sample-journal/like', { liked: true });
    expect(isLiked(client.getQueryData<Archive>(keys[0]!)!)).toBe(true);
    expect(JSON.stringify(keys.map((key) => client.getQueryData(key))).match(/personal-liked/g)).toHaveLength(5);
    finish({ data: { liked: true, version: 1 } });
    await flushPromises();
    expect(invalidate).toHaveBeenCalled();
    // Lists and counts are invalidated; the carousel keeps its exposure set and only gets patched.
    expect(client.getQueryState(keys[2]!)?.isInvalidated).toBe(false);
    // Lists and counts refetch; collection/version occurrences are patched without reload.
    expect(keys.slice(0, 2).every((key) => client.getQueryState(key)?.isInvalidated)).toBe(true);
    expect(keys.slice(3).every((key) => client.getQueryState(key)?.isInvalidated)).toBe(false);
    // After reconciliation the patched query data, not a lingering overlay, drives the heart.
    const patched = client.getQueryData<Archive>(keys[0]!)!;
    await card.setProps({ archive: patched });
    await menu.setProps({ archive: patched });
    await reader.setProps({ archive: patched });
    expect(card.get('button').attributes('aria-pressed')).toBe('true');
    expect(menu.get('button').attributes('aria-checked')).toBe('true');
    http.put.mockResolvedValueOnce({ data: { liked: false, version: 2 } });
    await menu.get('button').trigger('click');
    await flushPromises();
    expect(http.put).toHaveBeenLastCalledWith('/archives/sample-journal/like', { liked: false });
    await card.setProps({ archive: client.getQueryData<Archive>(keys[0]!)! });
    expect(card.get('button').attributes('aria-pressed')).toBe('false');
  });

  it('converges to later query data instead of pinning a settled overlay', async () => {
    client.setQueryData(['archive', book.id], book);
    http.put.mockResolvedValue({ data: { liked: true, version: 1 } });
    const wrapper = show();
    await wrapper.get('button').trigger('click');
    await flushPromises();
    await wrapper.setProps({ archive: client.getQueryData<Archive>(['archive', book.id])! });
    expect(wrapper.get('button').attributes('aria-pressed')).toBe('true');
    // A later refetch without the liked tag must win over the completed operation.
    const refetched = { ...book, tags: [...book.tags] };
    client.setQueryData(['archive', book.id], refetched);
    await wrapper.setProps({ archive: refetched });
    expect(wrapper.get('button').attributes('aria-pressed')).toBe('false');
  });

  it('rolls back and announces a retryable error', async () => {
    client.setQueryData(['archive', book.id], book);
    http.put.mockRejectedValue(new Error('sample network failure'));
    const wrapper = show();
    await wrapper.get('button').trigger('click');
    await flushPromises();
    expect(wrapper.get('button').attributes('aria-pressed')).toBe('false');
    expect(isLiked(client.getQueryData<Archive>(['archive', book.id])!)).toBe(false);
    expect(wrapper.get('[role="alert"]').text()).toContain('请重试');
    expect(wrapper.get('button').attributes('disabled')).toBeUndefined();
  });

  it('does not let a previous account completion repopulate new account caches', async () => {
    let finish!: (value: unknown) => void;
    http.put.mockReturnValueOnce(new Promise((resolve) => { finish = resolve; }));
    const wrapper = show();
    await wrapper.get('button').trigger('click');
    await flushPromises();
    resetPersonalState(client);
    client.clear();
    client.setQueryData(['archive', book.id], book);
    finish({ data: { liked: true, version: 1 } });
    await flushPromises();
    expect(isLiked(client.getQueryData<Archive>(['archive', book.id])!)).toBe(false);
    expect(wrapper.get('button').attributes('aria-pressed')).toBe('false');
  });

  it('does not bubble pointer or keyboard actions to the book open target', async () => {
    const outer = vi.fn();
    const wrapper = mount({ components: { ArchiveLikeButton }, data: () => ({ book }), template: '<div @click="open" @keydown.enter="open"><ArchiveLikeButton :archive="book" /></div>', methods: { open: outer } }, { global: { plugins: [[VueQueryPlugin, { queryClient: client }]] } });
    wrappers.push(wrapper);
    await wrapper.get('button').trigger('keydown', { key: 'Enter' });
    await wrapper.get('button').trigger('click');
    await flushPromises();
    expect(outer).not.toHaveBeenCalled();
  });
});

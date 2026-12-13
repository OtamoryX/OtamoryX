// @vitest-environment jsdom
import { createPinia, setActivePinia } from 'pinia';
import { QueryClient } from '@tanstack/vue-query';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { useAuthStore } from '@/stores/auth';
import { bindAccountCache } from './accountCache';
import { PERSONAL_STATE_STORAGE_KEY } from '@/composables/useArchiveLike';
import type { User } from '@/types/api';

let cleanup: (() => void) | undefined;
beforeEach(() => {
  setActivePinia(createPinia());
  const values = new Map<string, string>();
  vi.stubGlobal('localStorage', { getItem: (key: string) => values.get(key) ?? null, setItem: (key: string, value: string) => values.set(key, value), removeItem: (key: string) => values.delete(key) });
});
afterEach(() => { cleanup?.(); vi.unstubAllGlobals(); });
const user = (id: string) => ({ id, username: id, role: 'user' }) as User;

describe('account cache boundary', () => {
  it('clears query and local state on logout and direct account switch', async () => {
    const auth = useAuthStore();
    await auth.login('sample-key-a', user('sample-a'));
    const client = new QueryClient();
    const reset = vi.fn();
    cleanup = bindAccountCache(client, auth, reset);
    client.setQueryData(['tags'], ['sample-a-tag']);
    const revision = auth.sessionRevision;
    await auth.login('sample-key-b', user('sample-b'));
    expect(auth.sessionRevision).toBeGreaterThan(revision);
    expect(client.getQueryData(['tags'])).toBeUndefined();
    client.setQueryData(['archives'], ['sample-b-book']);
    auth.logout();
    expect(client.getQueryData(['archives'])).toBeUndefined();
    expect(reset).toHaveBeenCalledTimes(2);
    client.clear();
  });

  it('invalidates counts/filter caches only for current-account cross-tab mutations', async () => {
    const auth = useAuthStore();
    await auth.login('sample-key', user('sample-a'));
    const client = new QueryClient();
    cleanup = bindAccountCache(client, auth, vi.fn());
    const invalidate = vi.spyOn(client, 'invalidateQueries');
    const notify = (id: string) => window.dispatchEvent(new StorageEvent('storage', { key: PERSONAL_STATE_STORAGE_KEY, newValue: JSON.stringify({ userId: id }) }));
    notify('sample-b');
    expect(invalidate).not.toHaveBeenCalled();
    notify('sample-a');
    expect(invalidate).toHaveBeenCalledTimes(1);
    client.clear();
  });
});

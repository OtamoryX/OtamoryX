import { watch } from 'vue';
import type { QueryClient } from '@tanstack/vue-query';
import type { useAuthStore } from '@/stores/auth';
import { clearSettledLikes, invalidatePersonalState, PERSONAL_STATE_STORAGE_KEY, resetPersonalState } from '@/composables/useArchiveLike';

/** Clear requests and data synchronously, before a new account can render. */
export const bindAccountCache = (
  client: QueryClient,
  auth: ReturnType<typeof useAuthStore>,
  resetLocalState: () => void,
) => {
  const stop = watch(() => auth.sessionRevision, () => {
    resetPersonalState(client);
    client.clear();
    resetLocalState();
  }, { flush: 'sync' });
  const onStorage = (event: StorageEvent) => {
    if (event.key === 'user' || event.key === 'apiKey' || event.key === null) auth.initAuth();
    if (event.key !== PERSONAL_STATE_STORAGE_KEY || !event.newValue) return;
    try {
      if (JSON.parse(event.newValue).userId === auth.user?.id) {
        // Do not discard an in-flight local optimistic write. Its completion invalidates again.
        clearSettledLikes(client);
        void invalidatePersonalState(client);
      }
    } catch { /* Ignore malformed/unrelated storage notifications. */ }
  };
  window.addEventListener('storage', onStorage);
  return () => {
    stop();
    window.removeEventListener('storage', onStorage);
  };
};

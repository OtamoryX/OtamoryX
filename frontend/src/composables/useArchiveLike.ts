import { computed, reactive, toValue, type MaybeRefOrGetter } from "vue";
import { useQueryClient, type QueryClient } from "@tanstack/vue-query";
import type { Archive } from "@/types/api";
import { setArchiveLike } from "@/utils/api";
import { archiveIsLiked, isPersonalNewTag, withArchiveLiked } from "@/utils/personalTags";

export const PERSONAL_STATE_STORAGE_KEY = "otamoryx-personal-state-changed";

// Archive occurrences are patched in place so the recommendation carousel keeps its
// current exposure set. Only list/count/filter queries are invalidated.
const patchRoots = new Set([
  "archive", "archives", "allArchivesCount", "randomArchives", "collection", "collections", "versionGroups",
]);
const invalidateRoots = new Set([
  "archive", "archives", "allArchivesCount", "categories", "tags", "tag-directory",
]);
const patchQueries = { predicate: (query: { queryKey: readonly unknown[] }) => patchRoots.has(String(query.queryKey[0])) };
const invalidateQueries = { predicate: (query: { queryKey: readonly unknown[] }) => invalidateRoots.has(String(query.queryKey[0])) };

// A like state is authoritative only while its operation runs, or while the settled
// result waits for the refetch it triggered. Afterwards archive tags are the source of truth.
type LikeState = { liked: boolean; pending: boolean; settled: boolean; error: string | null };
const sessions = new WeakMap<QueryClient, { epoch: number; states: Map<string, LikeState> }>();
const sessionFor = (client: QueryClient) => {
  let session = sessions.get(client);
  if (!session) {
    session = { epoch: 0, states: reactive(new Map<string, LikeState>()) };
    sessions.set(client, session);
  }
  return session;
};

export const resetPersonalState = (client: QueryClient) => {
  const session = sessionFor(client);
  session.epoch++;
  session.states.clear();
};

export const clearSettledLikes = (client: QueryClient) => {
  const session = sessionFor(client);
  for (const [id, state] of session.states) if (!state.pending) session.states.delete(id);
};

export const invalidatePersonalState = (client: QueryClient) =>
  client.invalidateQueries(invalidateQueries);

// One error toast per archive even when the carousel and grid render the same book.
const toastOwners = new Map<string, symbol>();
export const claimPersonalErrorToast = (archiveId: string, owner: symbol) => {
  if (toastOwners.has(archiveId)) return false;
  toastOwners.set(archiveId, owner);
  return true;
};
export const releasePersonalErrorToast = (archiveId: string, owner: symbol) => {
  if (toastOwners.get(archiveId) === owner) toastOwners.delete(archiveId);
};

// Archive payloads occur in pages, recommendation sessions and nested collection/version members.
// Only replace archive tags, never reinterpret other objects with an id (e.g. Tag itself).
const updateArchiveTree = (value: unknown, id: string, update: (archive: Archive) => Archive): unknown => {
  if (Array.isArray(value)) return value.map((item) => updateArchiveTree(item, id, update));
  if (!value || typeof value !== "object") return value;
  const object = value as Record<string, unknown>;
  if (object.id === id && Array.isArray(object.tags) && "pageCount" in object) {
    return update(object as unknown as Archive);
  }
  return Object.fromEntries(Object.entries(object).map(([key, item]) => [key, updateArchiveTree(item, id, update)]));
};
const patchCachedArchive = (client: QueryClient, id: string, update: (archive: Archive) => Archive) =>
  client.setQueriesData(patchQueries, (value) => updateArchiveTree(value, id, update));
const updateCachedLike = (client: QueryClient, id: string, liked: boolean) =>
  patchCachedArchive(client, id, (archive) => withArchiveLiked(archive, liked));

/** Remove the server-cleared personal new badge without redrawing the carousel. */
export const markPersonalNewClearedInCaches = (client: QueryClient, id: string) =>
  patchCachedArchive(client, id, (archive) => ({
    ...archive,
    tags: (archive.tags ?? []).filter((tag) => !isPersonalNewTag(tag)),
  }));

export const useArchiveLike = (archive: MaybeRefOrGetter<Archive | null | undefined>) => {
  const client = useQueryClient();
  const session = sessionFor(client);
  const state = computed(() => session.states.get(toValue(archive)?.id ?? ""));
  const liked = computed(() =>
    state.value && (state.value.pending || state.value.settled)
      ? state.value.liked
      : archiveIsLiked(toValue(archive)),
  );
  const pending = computed(() => state.value?.pending ?? false);
  const error = computed(() => state.value?.error ?? null);

  const setLiked = async (nextLiked: boolean): Promise<boolean> => {
    const target = toValue(archive);
    if (!target || pending.value) return false;
    const previousLiked = liked.value;
    const epoch = session.epoch;
    session.states.set(target.id, { liked: nextLiked, pending: true, settled: false, error: null });
    await client.cancelQueries(patchQueries);
    if (epoch !== session.epoch) return false;
    updateCachedLike(client, target.id, nextLiked);
    try {
      const result = await setArchiveLike(target.id, nextLiked);
      if (epoch !== session.epoch) return false;
      updateCachedLike(client, target.id, result.liked);
      session.states.set(target.id, { liked: result.liked, pending: false, settled: true, error: null });
      // No credential or book metadata is broadcast. Storage events reach other same-origin tabs.
      try {
        const userId = JSON.parse(localStorage.getItem("user") || "null")?.id;
        localStorage.setItem(PERSONAL_STATE_STORAGE_KEY, JSON.stringify({ userId, nonce: Date.now() + Math.random() }));
      } catch { /* Storage may be unavailable; local state still works. */ }
      await invalidatePersonalState(client);
      if (epoch === session.epoch) session.states.delete(target.id);
      return true;
    } catch {
      if (epoch !== session.epoch) return false;
      updateCachedLike(client, target.id, previousLiked);
      session.states.set(target.id, { liked: previousLiked, pending: false, settled: false, error: "未能保存喜欢状态，请重试" });
      return false;
    }
  };

  return { liked, pending, error, setLiked, toggle: () => setLiked(!liked.value) };
};

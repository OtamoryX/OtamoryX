import type { Archive, Tag } from "@/types/api";

export const isPersonalTag = (tag: Pick<Tag, "namespace">) =>
  tag.namespace?.toLowerCase() === "personal";
export const isPersonalNewTag = (tag: Pick<Tag, "namespace" | "name">) =>
  isPersonalTag(tag) && tag.name?.toLowerCase() === "new";
export const isPersonalLikedTag = (tag: Pick<Tag, "namespace" | "name">) =>
  isPersonalTag(tag) && tag.name?.toLowerCase() === "liked";
export const archiveIsLiked = (archive?: Archive | null) =>
  archive?.tags?.some(isPersonalLikedTag) ?? false;

export const withArchiveLiked = (archive: Archive, liked: boolean): Archive => ({
  ...archive,
  tags: [
    ...(archive.tags ?? []).filter((tag) => !isPersonalLikedTag(tag)),
    ...(liked ? [{ id: "personal-liked", namespace: "personal", name: "liked" }] : []),
  ],
});

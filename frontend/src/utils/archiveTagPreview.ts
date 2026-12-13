import type { Archive, Tag } from '@/types/api';

const DAY_MS = 86_400_000;

/** Parse an explicit calendar date, never a bare year or numeric identifier. */
const calendarTime = (value: string): number | undefined => {
  const match = /^(\d{4})-(\d{2})-(\d{2})(?:T\d{2}:\d{2}:\d{2}(?:\.\d+)?(?:Z|[+-]\d{2}:\d{2})?)?$/.exec(value.trim());
  if (!match) return undefined;
  const [, year, month, day] = match;
  const calendar = new Date(`${year}-${month}-${day}T00:00:00Z`);
  if (calendar.getUTCFullYear() !== Number(year) || calendar.getUTCMonth() + 1 !== Number(month) || calendar.getUTCDate() !== Number(day)) return undefined;
  const time = Date.parse(value);
  return Number.isFinite(time) ? time : undefined;
};

/** Stable presentation-only ordering; retain every tag and its original identity. */
export const sortArchivePreviewTags = (archive: Pick<Archive, 'tags' | 'createdAt'>): Tag[] => {
  const tags = archive.tags || [];
  const dateEvidence = [Date.parse(archive.createdAt), ...tags.map(tag => calendarTime(tag.name))]
    .filter((value): value is number => value !== undefined && Number.isFinite(value));
  const isDateMetadata = (tag: Tag): boolean => {
    // These are the namespaces emitted by the existing date-added plugin.
    const namespace = tag.namespace.trim().toLowerCase();
    if (namespace === 'date_added' || namespace === 'date_added_iso8601') return true;
    if (calendarTime(tag.name) !== undefined) return true;
    // Unqualified numeric tags are ambiguous. Require corroborating archive/date data
    // before treating a 10-digit seconds or 13-digit milliseconds value as a date.
    if (!/^(?:\d{10}|\d{13})$/.test(tag.name.trim())) return false;
    const epoch = Number(tag.name) * (tag.name.trim().length === 10 ? 1000 : 1);
    return dateEvidence.some(time => Math.abs(time - epoch) <= DAY_MS);
  };
  return tags.map((tag, index) => ({ tag, index, metadata: isDateMetadata(tag) }))
    .sort((a, b) => Number(a.metadata) - Number(b.metadata) || a.index - b.index)
    .map(({ tag }) => tag);
};

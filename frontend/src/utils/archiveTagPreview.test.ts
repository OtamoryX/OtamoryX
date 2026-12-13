import { describe, expect, it } from 'vitest';
import type { Tag } from '@/types/api';
import { sortArchivePreviewTags } from './archiveTagPreview';

const tag = (name: string, namespace = 'general'): Tag => ({ id: `${namespace}:${name}`, namespace, name });
const sort = (tags: Tag[], createdAt = '2026-11-02T00:00:00Z') => sortArchivePreviewTags({ tags, createdAt });

describe('archive tag previews', () => {
  it('keeps the existing empty preview fallback when archive tags are absent', () => {
    expect(sortArchivePreviewTags({ createdAt: '2026-11-02T00:00:00Z' } as Parameters<typeof sortArchivePreviewTags>[0])).toEqual([]);
  });

  it('moves the date-added plugin tags behind informative tags without deleting or mutating data', () => {
    const tags = [tag('1793567336', 'date_added'), tag('2026-11-01T21:08:56+00:00', 'date_added_iso8601'), tag('自然', 'genre'), tag('作者', 'artist'), tag('日常', 'genre')];
    const original = [...tags];
    expect(sort(tags)).toEqual([...tags.slice(2), ...tags.slice(0, 2)]);
    expect(tags).toEqual(original);
  });

  it('recognizes full calendar dates and ISO timestamps, preserving stable order in each group', () => {
    const tags = [tag('2026-11-01'), tag('自然'), tag('2026-11-01T21:08:56.000Z'), tag('日常')];
    expect(sort(tags).map(item => item.name)).toEqual(['自然', '日常', '2026-11-01', '2026-11-01T21:08:56.000Z']);
  });

  it('corroborates bare Unix seconds and milliseconds against archive creation data', () => {
    const tags = [tag('1793567336'), tag('1793567336000'), tag('自然')];
    expect(sort(tags)).toEqual([tags[2], tags[0], tags[1]]);
  });

  it('can corroborate Unix values from a paired ISO date even when archive dates differ', () => {
    const tags = [tag('1793567336'), tag('2026-11-01T21:08:56Z'), tag('自然')];
    expect(sort(tags, '2026-12-01T00:00:00Z')).toEqual([tags[2], tags[0], tags[1]]);
  });

  it('does not interpret ordinary numeric titles, years, identifiers or invalid dates as timestamps', () => {
    const names = ['1984', '1234567890', '1234567890123', '20261101', '2026-02-30', '2026-13-01', '2026-11-01T99:00:00Z', '自然'];
    expect(sort(names.map(name => tag(name))).map(item => item.name)).toEqual(names);
  });

  it('keeps plugin metadata late independently of migrated archive creation times', () => {
    const tags = [tag('1793567336', 'date_added'), tag('自然')];
    expect(sort(tags, '2026-12-01T00:00:00Z')).toEqual([tags[1], tags[0]]);
  });
});

<template>
  <div class="carousel-section border-b border-[var(--border)]">
    <!-- 标题行 + 收起按钮 -->
    <div class="flex items-center justify-between px-3 py-1.5 bg-[var(--bg-primary)]">
      <div class="flex items-center gap-2">
        <button
          class="flex items-center text-xs text-[var(--text-secondary)] hover:text-[var(--text-primary)] transition-colors"
          @click="toggleCollapse"
        >
          <svg
            class="w-3.5 h-3.5 mr-1 transition-transform duration-200"
            :class="{ '-rotate-90': isCollapsed }"
            fill="none"
            stroke="currentColor"
            viewBox="0 0 24 24"
          >
            <path stroke-linecap="round" stroke-linejoin="round" stroke-width="2" d="M19 9l-7 7-7-7" />
          </svg>
          随机精选
        </button>
      </div>

      <div class="flex items-center gap-1">
        <button
          v-if="!isCollapsed"
          class="p-1 rounded text-[var(--text-tertiary)] hover:text-[var(--accent)] transition-colors"
          title="刷新"
          :disabled="isRefreshing"
          @click="handleRefresh"
        >
          <svg
            class="w-3.5 h-3.5 transition-transform duration-700"
            :class="{ 'animate-spin': isRefreshing }"
            fill="none"
            stroke="currentColor"
            viewBox="0 0 24 24"
          >
            <path
              stroke-linecap="round"
              stroke-linejoin="round"
              stroke-width="2"
              d="M4 4v5h.582m15.356 2A8.001 8.001 0 004.582 9m0 0H9m11 11v-5h-.581m0 0a8.003 8.003 0 01-15.357-2m15.357 2H15"
            />
          </svg>
        </button>
      </div>
    </div>

    <!-- 展开内容 -->
    <div v-if="!isCollapsed" class="px-3 pb-2">
      <div ref="carouselScroll" class="carousel-scroll pb-0.5">
        <!-- 加载骨架 -->
        <template v-if="isLoading">
          <div
            v-for="i in 8"
            :key="'skeleton-' + i"
            class="carousel-item h-[245px] rounded bg-[var(--bg-tertiary)] animate-pulse"
          />
        </template>

        <!-- 卡片列表 -->
        <template v-else>
          <div
            v-for="(archive, position) in archives"
            :key="archive.id"
            class="carousel-item"
            :data-position="position"
          >
            <ArchiveThumbnailCard
              :archive="archive"
              @click="$emit('open-archive', archive.id, data?.sessionId, position)"
              @contextmenu="$emit('archive-contextmenu', $event, archive, data?.sessionId, position)"
            />
          </div>
        </template>

        <div
          v-if="!isLoading && archives.length === 0"
          class="text-xs text-[var(--text-tertiary)] py-8"
        >
          暂无随机漫画
        </div>
      </div>
    </div>
  </div>
</template>

<script setup lang="ts">
import { ref, computed, nextTick, onBeforeUnmount, watch } from 'vue'
import { useQuery, useQueryClient } from '@tanstack/vue-query'
import {
  getRandomArchiveSession,
  reportRandomRecommendationImpressions,
} from '@/utils/api'
import { useLibraryStore } from '@/stores/library'
import ArchiveThumbnailCard from '@/components/ArchiveThumbnailCard.vue'
import type { Archive } from '@/types/api'

interface Props {
  categoryId?: string
  searchQuery?: string
  tags?: string[]
  themeIds?: string[]
  minPages?: number
  maxPages?: number
  minFileSize?: number
  maxFileSize?: number
  createdAfter?: string
  createdBefore?: string
}

const props = withDefaults(defineProps<Props>(), {
  categoryId: '',
  searchQuery: ''
})

defineEmits<{
  'open-archive': [archiveId: string, recommendationSessionId?: string, recommendationPosition?: number]
  'archive-contextmenu': [event: MouseEvent, archive: Archive, recommendationSessionId?: string, recommendationPosition?: number]
}>()

const queryClient = useQueryClient()
const libraryStore = useLibraryStore()

const isRefreshing = ref(false)
const isCollapsed = ref(!libraryStore.showCarousel)
const carouselScroll = ref<HTMLElement | null>(null)

const { data, isLoading } = useQuery({
  queryKey: computed(() => [
    'randomArchives',
    props.categoryId,
    props.searchQuery,
    props.tags,
    props.themeIds,
    props.minPages,
    props.maxPages,
    props.minFileSize,
    props.maxFileSize,
    props.createdAfter,
    props.createdBefore,
  ]),
  queryFn: () => getRandomArchiveSession({
    count: 12,
    categoryId: props.categoryId || undefined,
    query: props.searchQuery || undefined,
    tags: props.tags && props.tags.length > 0 ? props.tags : undefined,
    themeIds: props.themeIds && props.themeIds.length > 0 ? props.themeIds : undefined,
    minPages: props.minPages,
    maxPages: props.maxPages,
    minFileSize: props.minFileSize,
    maxFileSize: props.maxFileSize,
    createdAfter: props.createdAfter,
    createdBefore: props.createdBefore,
  }),
  retry: 1,
  staleTime: 5 * 60 * 1000,
})

const archives = computed(() => data.value?.archives || [])

// The backend assumes the first three slots are seen; any other slots require observation.
const IMPRESSION_DEBOUNCE_MS = 400
const IMPRESSION_RETRY_DELAYS_MS = [500, 1500]

interface SessionImpressions {
  sessionId: string
  seen: Set<number>
  pending: Set<number>
  timer?: ReturnType<typeof setTimeout>
  inFlight?: Promise<number[]>
  failures: number
}

const impressions = new Map<string, SessionImpressions>()
let observation: { observer: IntersectionObserver; record: (entries: IntersectionObserverEntry[]) => void } | undefined
let disposed = false

const pruneImpressions = (batch: SessionImpressions) => {
  if ((disposed || batch.sessionId !== data.value?.sessionId) && !batch.pending.size && !batch.inFlight) {
    impressions.delete(batch.sessionId)
  }
}

const cancelImpressionTimer = (batch: SessionImpressions) => {
  if (batch.timer !== undefined) clearTimeout(batch.timer)
  batch.timer = undefined
}

const scheduleImpressionFlush = (batch: SessionImpressions, delay: number) => {
  if (disposed || batch.timer !== undefined || batch.inFlight || !batch.pending.size) return
  batch.timer = setTimeout(() => {
    batch.timer = undefined
    void flushImpressions(batch)
  }, delay)
}

const flushImpressions = (batch: SessionImpressions): Promise<number[]> => {
  cancelImpressionTimer(batch)
  if (batch.inFlight) return batch.inFlight
  const positions = [...batch.pending].sort((left, right) => left - right)
  if (!positions.length) return Promise.resolve(positions)

  batch.inFlight = Promise.resolve().then(async () => {
    let delay = IMPRESSION_DEBOUNCE_MS
    try {
      await reportRandomRecommendationImpressions(batch.sessionId, positions)
      batch.failures = 0
      for (const position of positions) batch.pending.delete(position)
    } catch {
      const retryDelay = IMPRESSION_RETRY_DELAYS_MS[batch.failures++]
      if (retryDelay !== undefined && !disposed) {
        delay = retryDelay
      } else {
        // Leave later discoveries eligible for their own attempt, but stop retrying this batch.
        for (const position of positions) batch.pending.delete(position)
        batch.failures = 0
      }
    } finally {
      batch.inFlight = undefined
      scheduleImpressionFlush(batch, delay)
      pruneImpressions(batch)
    }
    return positions
  })
  return batch.inFlight
}

const drainObserver = () => {
  if (observation) observation.record(observation.observer.takeRecords())
}

const disconnectObserver = () => {
  drainObserver()
  observation?.observer.disconnect()
  observation = undefined
}

// A request already in flight may not include everything discovered before the refresh click.
const submitDiscoveredImpressions = async (batch: SessionImpressions) => {
  const discovered = [...batch.pending]
  const attempted = await flushImpressions(batch)
  if (discovered.some((position) => !attempted.includes(position))) {
    await flushImpressions(batch)
  }
}

watch([() => data.value?.sessionId, carouselScroll, isCollapsed], ([sessionId, root, collapsed], [previousId]) => {
  disconnectObserver()
  if (previousId && previousId !== sessionId) {
    const previous = impressions.get(previousId)
    if (previous) pruneImpressions(previous)
  }
  if (!sessionId || !root || collapsed || typeof IntersectionObserver === 'undefined') return

  let batch = impressions.get(sessionId)
  if (!batch) {
    batch = { sessionId, seen: new Set(), pending: new Set(), failures: 0 }
    impressions.set(sessionId, batch)
  }
  const sessionBatch = batch
  const cards = new Map<Element, number>()
  root.querySelectorAll<HTMLElement>('.carousel-item[data-position]').forEach((card) => {
    cards.set(card, Number(card.dataset.position))
  })
  const record = (entries: IntersectionObserverEntry[]) => {
    for (const entry of entries) {
      if (!entry.isIntersecting || entry.intersectionRatio < 0.5) continue
      const position = cards.get(entry.target)
      if (position === undefined || sessionBatch.seen.has(position)) continue
      sessionBatch.seen.add(position)
      sessionBatch.pending.add(position)
    }
    scheduleImpressionFlush(sessionBatch, IMPRESSION_DEBOUNCE_MS)
  }
  const observer = new IntersectionObserver((entries) => {
    if (observation?.observer === observer) record(entries)
  }, { root, threshold: 0.5 })
  observation = { observer, record }
  for (const card of cards.keys()) observer.observe(card)
}, { immediate: true, flush: 'post' })

onBeforeUnmount(() => {
  disposed = true
  disconnectObserver()
  for (const batch of impressions.values()) {
    cancelImpressionTimer(batch)
    if (batch.pending.size) void submitDiscoveredImpressions(batch)
  }
  impressions.clear()
})

const toggleCollapse = () => {
  isCollapsed.value = !isCollapsed.value
  libraryStore.setShowCarousel(!isCollapsed.value)
}

const resetCarouselPosition = () => {
  carouselScroll.value?.scrollTo({ left: 0, behavior: 'auto' })
}

const handleRefresh = async () => {
  if (isRefreshing.value) return
  isRefreshing.value = true

  try {
    // Submit what was seen before drawing the next batch. Failed requests retry in the background.
    drainObserver()
    const sessionId = data.value?.sessionId
    const batch = sessionId ? impressions.get(sessionId) : undefined
    if (batch?.pending.size) await submitDiscoveredImpressions(batch)
    if (disposed) return
    await queryClient.invalidateQueries({ queryKey: ['randomArchives'] })
    await nextTick()
    resetCarouselPosition()
  } finally {
    isRefreshing.value = false
  }
}
</script>

<style scoped>
.carousel-scroll {
  --cols: 3;
  --gap: 0.5rem;
  display: grid;
  grid-auto-flow: column;
  gap: var(--gap);
  grid-auto-columns: calc((100% - (var(--cols) - 1) * var(--gap)) / var(--cols));
  overflow-x: auto;
  scroll-snap-type: x mandatory;
  -webkit-overflow-scrolling: touch;
  scrollbar-width: none;
  -ms-overflow-style: none;
}
.carousel-scroll::-webkit-scrollbar {
  display: none;
}

.carousel-item {
  scroll-snap-align: start;
}

@media (min-width: 640px) {
  .carousel-scroll {
    --cols: 4;
  }
}

@media (min-width: 768px) {
  .carousel-scroll {
    --cols: 5;
  }
}

@media (min-width: 1024px) {
  .carousel-scroll {
    --cols: 6;
  }
}

@media (min-width: 1280px) {
  .carousel-scroll {
    --cols: 7;
  }
}

@media (min-width: 1536px) {
  .carousel-scroll {
    --cols: 8;
  }
}
</style>

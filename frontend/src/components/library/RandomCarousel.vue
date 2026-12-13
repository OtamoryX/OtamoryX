<template>
  <div class="carousel-section border-b border-[var(--border)] bg-[var(--bg-primary)]">
    <!-- 标题行 + 收起按钮 -->
    <div class="flex items-center justify-between px-4 py-2 sm:px-6">
      <div class="flex items-center gap-2">
        <button
          class="flex min-h-9 items-center text-sm font-medium text-[var(--text-primary)] hover:text-[var(--text-primary)] transition-colors"
          :aria-expanded="!isCollapsed"
          aria-controls="random-shelf-content"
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
        <template v-if="!isCollapsed && (canScrollLeft || canScrollRight)">
          <button type="button" aria-label="上一组精选" :disabled="!canScrollLeft" class="flex h-8 w-8 items-center justify-center rounded-lg text-[var(--text-secondary)] hover:bg-[var(--bg-tertiary)] disabled:opacity-30" @click="scrollShelf(-1)">
            <svg class="h-4 w-4" fill="none" stroke="currentColor" viewBox="0 0 24 24" aria-hidden="true"><path stroke-linecap="round" stroke-linejoin="round" stroke-width="1.5" d="M15 19l-7-7 7-7" /></svg>
          </button>
          <button type="button" aria-label="下一组精选" :disabled="!canScrollRight" class="flex h-8 w-8 items-center justify-center rounded-lg text-[var(--text-secondary)] hover:bg-[var(--bg-tertiary)] disabled:opacity-30" @click="scrollShelf(1)">
            <svg class="h-4 w-4" fill="none" stroke="currentColor" viewBox="0 0 24 24" aria-hidden="true"><path stroke-linecap="round" stroke-linejoin="round" stroke-width="1.5" d="M9 5l7 7-7 7" /></svg>
          </button>
        </template>
        <button
          v-if="!isCollapsed"
          class="flex min-h-9 items-center gap-2 rounded-lg px-3 text-xs text-[var(--text-secondary)] transition-colors hover:bg-[var(--bg-tertiary)] hover:text-[var(--text-primary)] disabled:opacity-50"
          title="换一批"
          aria-label="换一批随机精选"
          :disabled="isRefreshing"
          @click="handleRefresh"
        >
          <svg
            class="w-3.5 h-3.5"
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
          <span>换一批</span>
        </button>
      </div>
    </div>

    <!-- 展开内容 -->
    <Transition name="shelf-reveal">
    <div v-if="!isCollapsed" id="random-shelf-content" class="px-4 pb-4 sm:px-6 sm:pb-6">
      <div v-if="!isLoading && error" role="status" class="flex items-center gap-3 pb-3 text-sm text-[var(--text-secondary)]">
        <span>精选加载失败</span>
        <button type="button" class="min-h-9 rounded px-2 text-[var(--accent-ink)] hover:underline disabled:opacity-50" :disabled="isRefreshing" @click="handleRefresh">重试</button>
      </div>
      <div ref="carouselScroll" class="carousel-scroll pb-0.5" role="region" aria-label="随机精选书架" :tabindex="canScrollLeft || canScrollRight ? 0 : -1" @scroll.passive="updateScrollBounds" @keydown.left.self.prevent="scrollShelf(-1)" @keydown.right.self.prevent="scrollShelf(1)">
        <!-- 加载骨架 -->
        <template v-if="isLoading">
          <div
            v-for="i in 8"
            :key="'skeleton-' + i"
            class="carousel-item h-[300px] rounded-[14px] border border-[var(--border)] bg-[var(--bg-tertiary)]/55"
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
              @click="(cover) => $emit('open-archive', archive.id, data?.sessionId, position, cover)"
              @contextmenu="$emit('archive-contextmenu', $event, archive, data?.sessionId, position)"
              @tag-click="$emit('tag-click', $event)"
            />
          </div>
        </template>

        <div v-if="!isLoading && !error && archives.length === 0" class="py-8 text-sm text-[var(--text-secondary)]">
          暂无随机漫画
        </div>
      </div>
    </div>
    </Transition>
  </div>
</template>

<script setup lang="ts">
import { ref, computed, onBeforeUnmount, watch } from 'vue'
import { useQuery, useQueryClient } from '@tanstack/vue-query'
import {
  getRandomArchiveSession,
  reportRandomRecommendationImpressions,
} from '@/utils/api'
import { useLibraryStore } from '@/stores/library'
import ArchiveThumbnailCard from '@/components/ArchiveThumbnailCard.vue'
import type { Archive, Tag } from '@/types/api'
import { getScrollBehavior } from '@/utils/motion'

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
  'tag-click': [tag: Tag]
  'open-archive': [archiveId: string, recommendationSessionId?: string, recommendationPosition?: number, cover?: HTMLElement | null]
  'archive-contextmenu': [event: MouseEvent, archive: Archive, recommendationSessionId?: string, recommendationPosition?: number]
}>()

const queryClient = useQueryClient()
const libraryStore = useLibraryStore()

const isRefreshing = ref(false)
const isCollapsed = ref(!libraryStore.showCarousel)
const carouselScroll = ref<HTMLElement | null>(null)

const { data, isLoading, error } = useQuery({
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

const canScrollLeft = ref(false)
const canScrollRight = ref(false)
let shelfResizeObserver: ResizeObserver | null = null
const updateScrollBounds = () => {
  const root = carouselScroll.value
  canScrollLeft.value = Boolean(root && root.scrollLeft > 2)
  canScrollRight.value = Boolean(root && root.scrollLeft + root.clientWidth < root.scrollWidth - 2)
}
const scrollShelf = (direction: number) => {
  const root = carouselScroll.value
  if (!root) return
  const gap = Number.parseFloat(getComputedStyle(root).columnGap) || 0
  root.scrollBy({ left: direction * (root.clientWidth + gap), behavior: getScrollBehavior() })
}
watch([carouselScroll, archives], () => {
  shelfResizeObserver?.disconnect()
  shelfResizeObserver = null
  updateScrollBounds()
  if (carouselScroll.value && typeof ResizeObserver !== 'undefined') {
    shelfResizeObserver = new ResizeObserver(updateScrollBounds)
    shelfResizeObserver.observe(carouselScroll.value)
  }
}, { flush: 'post' })
onBeforeUnmount(() => shelfResizeObserver?.disconnect())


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
  // Every new session starts at the first slots, before observing its cards.
  // Direct assignment is immediate even when the shelf's CSS enables smooth scrolling.
  if (root && sessionId && previousId !== sessionId) {
    root.scrollLeft = 0
    updateScrollBounds()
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
  } finally {
    isRefreshing.value = false
  }
}
</script>

<style scoped>
.shelf-reveal-enter-active { transition: opacity var(--motion-enter) var(--motion-ease); }
.shelf-reveal-leave-active { transition: opacity var(--motion-exit) ease; }
.shelf-reveal-enter-from, .shelf-reveal-leave-to { opacity: 0; }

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
    --gap: 0.75rem;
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

<template>
  <div
    class="archive-card relative bg-[var(--bg-card)] border border-[var(--border)] rounded-[14px] shadow-[var(--shadow-card)] cursor-pointer hover:border-[var(--accent)] hover:shadow-[var(--shadow-card-hover)] transition-[border-color,box-shadow] duration-200 overflow-hidden"
    @click="handleClick"
    @contextmenu.prevent="emit('contextmenu', $event, collection)"
    @touchstart="handleTouchStart"
    @touchend="handleTouchEnd"
    @touchcancel="clearLongPress"
    @touchmove="clearLongPress"
  >
    <div class="h-14 sm:h-[76px] px-2 pt-2 pb-1 sm:px-3 sm:pt-3 flex flex-col gap-1">
      <h3 class="text-xs sm:text-sm font-medium text-[var(--text-primary)] leading-4 sm:leading-5" :title="collection.displayTitle">
        <button
          type="button"
          class="archive-open w-full text-left line-clamp-2 [overflow-wrap:anywhere] focus-visible:outline-none"
          :aria-label="`查看合集 ${collection.displayTitle}`"
          @click.stop="handleClick"
        >
          {{ collection.displayTitle }}
        </button>
      </h3>
      <p v-if="collection.subtitle" class="hidden sm:block h-4 text-xs leading-4 text-[var(--text-tertiary)] truncate" :title="collection.subtitle">
        {{ collection.subtitle }}
      </p>
      <div v-else class="hidden sm:block h-4" aria-hidden="true" />
    </div>

    <div class="relative mx-2 sm:mx-3 aspect-[2/3] bg-[var(--bg-tertiary)] overflow-hidden rounded-md">
      <img v-if="coverUrl" :src="coverUrl" :alt="collection.displayTitle" class="w-full h-full object-cover" />
      <div v-else class="w-full h-full flex items-center justify-center p-3 text-center text-xs text-[var(--text-tertiary)]">
        {{ collection.displayTitle }}
      </div>
      <div v-if="collection.progressPercentage && collection.progressPercentage > 0" class="absolute bottom-0 left-0 right-0 h-0.5 bg-black/20">
        <div class="h-full origin-left bg-[var(--accent)] transition-transform duration-300" :style="{ transform: `scaleX(${Math.min(1, Math.max(0, collection.progressPercentage))})` }" />
      </div>
    </div>

    <div class="px-2 pt-2 pb-2 sm:px-3 sm:pb-3">
      <div class="text-xs tabular-nums text-[var(--text-tertiary)] mb-1">
        {{ collection.contentCount }} 个内容 · {{ collection.memberCount }} 个文件
      </div>
      <div class="hidden sm:flex h-5 items-center justify-between gap-1 text-xs leading-5 tabular-nums" :class="statusClass">
        <span>{{ statusLabel }}</span>
        <span v-if="collection.matchedMemberCount < collection.memberCount" class="text-[var(--accent-ink)]">命中 {{ collection.matchedMemberCount }}/{{ collection.memberCount }}</span>
      </div>
    </div>
  </div>
</template>

<script setup lang="ts">
import { computed, onMounted, onUnmounted, ref } from 'vue'
import type { CollectionSummary } from '@/types/api'
import { getArchiveThumbnail } from '@/utils/api'

const props = defineProps<{ collection: CollectionSummary }>()
const emit = defineEmits<{
  open: [collection: CollectionSummary]
  contextmenu: [event: MouseEvent, collection: CollectionSummary]
}>()

const coverUrl = ref<string | null>(null)
const longPressTimer = ref<ReturnType<typeof setTimeout> | null>(null)
const touchStart = ref<{ x: number; y: number } | null>(null)
const suppressClick = ref(false)

const statusLabel = computed(() => {
  if (props.collection.status === 'needs_review') return '待确认'
  if (props.collection.isManualLocked) return '人工整理'
  return '自动识别'
})
const statusClass = computed(() => props.collection.status === 'needs_review' ? 'text-[var(--warning-ink)]' : 'text-[var(--text-tertiary)]')

const clearLongPress = () => {
  if (longPressTimer.value) clearTimeout(longPressTimer.value)
  longPressTimer.value = null
  touchStart.value = null
}
const handleTouchStart = (event: TouchEvent) => {
  if (event.touches.length !== 1) return
  const touch = event.touches[0]
  touchStart.value = { x: touch.clientX, y: touch.clientY }
  longPressTimer.value = setTimeout(() => {
    if (!touchStart.value) return
    suppressClick.value = true
    emit('contextmenu', new MouseEvent('contextmenu', { clientX: touchStart.value.x, clientY: touchStart.value.y }), props.collection)
    clearLongPress()
  }, 500)
}
const handleTouchEnd = () => clearLongPress()
const handleClick = () => {
  if (suppressClick.value) {
    suppressClick.value = false
    return
  }
  emit('open', props.collection)
}

onMounted(async () => {
  if (!props.collection.coverArchiveId) return
  coverUrl.value = await getArchiveThumbnail(props.collection.coverArchiveId).catch(() => null)
})
onUnmounted(clearLongPress)
</script>

<style scoped>
.line-clamp-2 { display: -webkit-box; -webkit-line-clamp: 2; -webkit-box-orient: vertical; overflow: hidden; }

.archive-open::after {
  content: "";
  position: absolute;
  inset: 0;
  z-index: 10;
}

.archive-card:has(.archive-open:focus-visible) {
  outline: 2px solid var(--accent-ink);
  outline-offset: 3px;
}
</style>

<template>
  <div
    class="archive-card relative bg-[var(--bg-card)] border border-[var(--border)] rounded-[14px] shadow-[var(--shadow-card)] cursor-pointer hover:border-[var(--accent)] hover:shadow-[var(--shadow-card-hover)] transition-[border-color,box-shadow] duration-200 overflow-hidden"
    @click="handleClick"
    @contextmenu.prevent="handleContextMenu"
    @touchstart="handleTouchStart"
    @touchend="handleTouchEnd"
    @touchcancel="handleTouchCancel"
    @touchmove="handleTouchMove"
  >
    <!-- 标题（顶部）-->
    <div class="h-14 sm:h-[76px] px-2 pt-2 pb-1 sm:px-3 sm:pt-3 flex flex-col gap-1">
      <h3
        class="text-xs sm:text-sm font-medium text-[var(--text-primary)] leading-4 sm:leading-5"
        :title="displayTitle"
      >
        <button
          type="button"
          class="archive-open w-full text-left line-clamp-2 [overflow-wrap:anywhere] focus-visible:outline-none"
          :aria-label="`阅读 ${displayTitle}`"
          @click.stop="handleClick"
        >
          {{ displayTitle }}
        </button>
      </h3>
      <p
        v-if="displaySubtitle"
        class="hidden sm:block h-4 text-xs leading-4 text-[var(--text-tertiary)] truncate"
        :title="displaySubtitle"
      >
        {{ displaySubtitle }}
      </p>
      <div v-else class="hidden sm:block h-4" aria-hidden="true" />
    </div>

    <!-- 封面图片（中间）-->
    <div class="relative mx-2 sm:mx-3 aspect-[2/3] bg-[var(--bg-tertiary)] overflow-hidden rounded-md" :data-book-id="archive.id">
      <div
        v-if="hasNewTag"
        class="absolute bottom-2 right-2 z-[1] rounded bg-[var(--bg-card)] px-2 py-1 text-[11px] leading-4 font-medium text-[var(--text-primary)]"
        title="新入库"
      >
        <span>新入库</span>
      </div>

      <!-- 加载状态 -->
      <div
        v-if="imageLoading"
        class="w-full h-full flex items-center justify-center text-[var(--text-tertiary)]"
      >
        <div class="animate-spin rounded-full h-5 w-5 border-2 border-[var(--border)] border-t-[var(--accent)]" />
      </div>
      <!-- 缩略图 -->
      <img
        v-else-if="coverImageUrl"
        :src="coverImageUrl"
        :alt="displayTitle"
        class="w-full h-full object-cover"
        @error="handleImageError"
      />
      <!-- 无图标 -->
      <div
        v-else
        role="img"
        aria-label="暂无封面"
        class="w-full h-full flex items-center justify-center text-[var(--text-tertiary)]"
      >
        <svg class="w-8 h-8" fill="none" stroke="currentColor" viewBox="0 0 24 24">
          <path stroke-linecap="round" stroke-linejoin="round" stroke-width="1.5"
            d="M4 16l4.586-4.586a2 2 0 012.828 0L16 16m-2-2l1.586-1.586a2 2 0 012.828 0L20 14m-6-6h.01M6 20h12a2 2 0 002-2V6a2 2 0 00-2-2H6a2 2 0 00-2 2v12a2 2 0 002 2z" />
        </svg>
      </div>

      <!-- 阅读进度条（在图片最底部）-->
      <div
        v-if="progressPercentage !== undefined && progressPercentage > 0"
        class="absolute bottom-0 left-0 right-0 h-0.5 bg-black/20"
      >
        <div
          class="h-full origin-left bg-[var(--accent)] transition-transform duration-300"
          :style="{ transform: `scaleX(${Math.min(1, Math.max(0, progressPercentage))})` }"
        />
      </div>
    </div>

    <!-- 底部：日期 + 标签 -->
    <div class="px-2 pt-2 pb-2 sm:px-3 sm:pb-3">
      <!-- 日期行 -->
      <div class="text-xs tabular-nums text-[var(--text-tertiary)] mb-1">
        <span class="hidden sm:inline">{{ formatDate(archive.createdAt) }}</span>
        <span v-if="archive.pageCount" :class="{ 'sm:ml-1.5': true }"><span class="hidden sm:inline">· </span>{{ archive.pageCount }} 页</span>
      </div>

      <!-- 标签预览：手机1个，桌面最多3个，其余可展开 -->
      <div v-if="nonSystemTags.length > 0" class="flex flex-nowrap sm:flex-wrap items-center gap-0.5">
        <button
          v-for="tag in displayTags"
          type="button"
          :key="tag.id"
          class="tag-chip relative z-20 min-w-0 max-w-[96px] truncate rounded-md px-2 py-0 text-xs leading-6 bg-[var(--bg-tertiary)] text-[var(--text-secondary)] transition-colors hover:text-[var(--text-primary)]"
          :title="tagDisplayText(tag)"
          :aria-label="`按标签筛选：${tagDisplayText(tag)}`"
          @click.stop="emit('tag-click', tag)"
          @touchstart.stop
          @touchend.stop
          @touchmove.stop
          @touchcancel.stop
          @contextmenu.stop.prevent
        >
          {{ tagDisplayName(tag) }}
        </button>
        <ArchiveTagOverflow
          v-if="hiddenTags.length > 0"
          :tags="hiddenTags"
          @tag-click="emit('tag-click', $event)"
        />
      </div>
    </div>
  </div>
</template>

<script setup lang="ts">
import { ref, computed, onMounted, onUnmounted } from "vue";
import type { Archive, Tag } from "@/types/api";
import { tagDisplayName, tagDisplayText } from "@/utils/tagDisplay";
import { getArchiveThumbnail } from "@/utils/api";
import { useTitleDisplayStore } from "@/stores/titleDisplay";
import { archiveDisplaySubtitle, archiveDisplayTitle } from "@/utils/archiveTitle";
import { isPersonalNewTag, isPersonalTag } from '@/utils/personalTags';
import { sortArchivePreviewTags } from '@/utils/archiveTagPreview';
import ArchiveTagOverflow from './ArchiveTagOverflow.vue';

interface Props {
  archive: Archive;
  progressPercentage?: number;
}

const props = defineProps<Props>();
const titleDisplayStore = useTitleDisplayStore();
const emit = defineEmits<{
  click: [cover: HTMLElement | null];
  "tag-click": [tag: Tag];
  contextmenu: [event: MouseEvent, archive: Archive];
}>();

const coverImageUrl = ref<string | null>(null);
const imageLoading = ref(true);
let disposed = false;
const displayTitle = computed(() =>
  archiveDisplayTitle(props.archive, titleDisplayStore.displayTranslatedTitle),
);
const displaySubtitle = computed(() =>
  archiveDisplaySubtitle(props.archive, titleDisplayStore.displayTranslatedTitle),
);

// 长按相关状态
const longPressTimer = ref<ReturnType<typeof setTimeout> | null>(null);
const touchStartTime = ref(0);
const touchMoved = ref(false);
const LONG_PRESS_DURATION = 500;

const hasNewTag = computed(() => (props.archive.tags || []).some(isPersonalNewTag));
const nonSystemTags = computed(() => sortArchivePreviewTags(props.archive).filter(tag => !isPersonalTag(tag)));
const compactTagsQuery = typeof window.matchMedia === 'function' ? window.matchMedia('(max-width: 639px)') : null;
const compactTags = ref(compactTagsQuery?.matches ?? false);
const updateCompactTags = (event: MediaQueryListEvent) => { compactTags.value = event.matches; };

// 个人状态不进入内容标签；手机保留一个预览，桌面最多三个。
const previewCount = computed(() => compactTags.value ? 1 : 3);
const displayTags = computed(() => nonSystemTags.value.slice(0, previewCount.value));
const hiddenTags = computed(() => nonSystemTags.value.slice(previewCount.value));

// 加载缩略图
const loadThumbnail = async () => {
  try {
    imageLoading.value = true;
    const thumbnailUrl = await getArchiveThumbnail(props.archive.id);
    if (disposed) {
      URL.revokeObjectURL(thumbnailUrl);
      return;
    }
    coverImageUrl.value = thumbnailUrl;
  } catch {
    coverImageUrl.value = null;
  } finally {
    imageLoading.value = false;
  }
};

onMounted(() => {
  loadThumbnail();
  compactTagsQuery?.addEventListener('change', updateCompactTags);
});
onUnmounted(() => {
  compactTagsQuery?.removeEventListener('change', updateCompactTags);
  disposed = true;
  clearLongPressTimer();
  releaseThumbnail();
});

const releaseThumbnail = () => {
  if (coverImageUrl.value) URL.revokeObjectURL(coverImageUrl.value);
  coverImageUrl.value = null;
};

const handleImageError = () => {
  releaseThumbnail();
};

const formatDate = (dateString: string) => {
  const date = new Date(dateString);
  return date.toLocaleDateString("zh-CN", { year: "numeric", month: "2-digit", day: "2-digit" });
};

const handleContextMenu = (event: MouseEvent) => {
  emit('contextmenu', event, props.archive);
};

const handleClick = (event?: Event) => {
  if (touchStartTime.value > 0 && Date.now() - touchStartTime.value >= LONG_PRESS_DURATION) {
    return;
  }
  const card = event?.currentTarget instanceof HTMLElement ? event.currentTarget.closest('.archive-card') : null;
  emit('click', card?.querySelector<HTMLElement>('[data-book-id]') ?? null);
};

const handleTouchStart = (event: TouchEvent) => {
  if (event.touches.length === 1) {
    touchStartTime.value = Date.now();
    touchMoved.value = false;
    longPressTimer.value = setTimeout(() => {
      if (!touchMoved.value) {
        const touch = event.touches[0]!;
        const syntheticEvent = new MouseEvent('contextmenu', {
          bubbles: true, cancelable: true,
          clientX: touch.clientX, clientY: touch.clientY, view: window
        });
        if ('vibrate' in navigator) navigator.vibrate(50);
        handleContextMenu(syntheticEvent);
      }
    }, LONG_PRESS_DURATION);
  }
};

const handleTouchMove = () => {
  touchMoved.value = true;
  clearLongPressTimer();
};

const handleTouchEnd = () => {
  clearLongPressTimer();
  setTimeout(() => { touchStartTime.value = 0; }, 50);
};

const handleTouchCancel = () => {
  clearLongPressTimer();
  touchStartTime.value = 0;
  touchMoved.value = false;
};

const clearLongPressTimer = () => {
  if (longPressTimer.value) {
    clearTimeout(longPressTimer.value);
    longPressTimer.value = null;
  }
};
</script>

<style scoped>
.line-clamp-2 {
  display: -webkit-box;
  -webkit-line-clamp: 2;
  -webkit-box-orient: vertical;
  overflow: hidden;
}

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

.tag-chip {
  display: inline-block;
}
</style>

<template>
  <Transition name="context-menu">
    <div
      v-if="show"
      class="fixed inset-0 z-50"
      @click.self="$emit('close')"
      @contextmenu.prevent.self="$emit('close')"
      @touchstart.self="$emit('close')"
    >
      <!-- 右键菜单 -->
      <div
        ref="menuRef"
        role="menu"
        :aria-label="displayTitle ? `${displayTitle} 操作菜单` : '漫画操作菜单'"
        :style="{ left: `${position.x}px`, top: `${position.y}px` }"
        class="context-menu-surface mobile-action-sheet absolute bg-[var(--bg-card)]/95 backdrop-blur-xl border border-[var(--border)] rounded-xl shadow-2xl py-2 w-[320px] max-w-[calc(100vw-20px)] max-h-[85vh] overflow-y-auto z-50 touch-manipulation select-none"
        @click.stop
        @contextmenu.prevent.stop
        @touchstart.stop
        @keydown="handleMenuKeydown"
      >
        <!-- 漫画信息 -->
        <div
          v-if="archive"
          class="px-4 py-3 border-b border-[var(--border)] bg-[var(--bg-primary)]/55"
        >
          <div
            class="text-[var(--text-primary)] text-sm font-medium leading-snug whitespace-normal break-words [overflow-wrap:anywhere]"
          >
            {{ displayTitle }}
          </div>
          <div
            v-if="displaySubtitle"
            class="mt-1 text-[var(--text-tertiary)] text-xs leading-snug whitespace-normal break-words [overflow-wrap:anywhere]"
          >
            {{ displaySubtitle }}
          </div>
          <div class="text-[var(--text-secondary)] text-xs mt-1 tabular-nums">
            {{ archive.pageCount }} 页
          </div>
        </div>

        <!-- 菜单项 -->
        <div class="py-1">
          <!-- 阅读 -->
          <button
            type="button"
            role="menuitem"
            class="w-full px-4 py-2.5 text-left text-sm text-[var(--text-primary)] hover:bg-[var(--bg-tertiary)] active:bg-[var(--bg-tertiary)]/80 transition-colors flex items-center touch-manipulation"
            @click="$emit('open-reader-new-tab')"
          >
            <svg
              class="w-4 h-4 mr-3 text-[var(--text-secondary)] shrink-0"
              fill="none"
              stroke="currentColor"
              viewBox="0 0 24 24"
              aria-hidden="true"
            >
              <path
                stroke-linecap="round"
                stroke-linejoin="round"
                stroke-width="1.5"
                d="M14 3h7m0 0v7m0-7L10 14"
              />
              <path
                stroke-linecap="round"
                stroke-linejoin="round"
                stroke-width="1.5"
                d="M5 5h6M5 5v14h14v-6"
              />
            </svg>
            阅读
          </button>

          <ArchiveLikeButton v-if="archive" :archive="archive" variant="menu" />

          <!-- 编辑元信息 -->
          <button
            type="button"
            role="menuitem"
            class="w-full px-4 py-2.5 text-left text-sm text-[var(--text-primary)] hover:bg-[var(--bg-tertiary)] active:bg-[var(--bg-tertiary)]/80 transition-colors flex items-center touch-manipulation"
            @click="$emit('edit-metadata')"
          >
            <svg
              class="w-4 h-4 mr-3 text-[var(--text-secondary)] shrink-0"
              fill="none"
              stroke="currentColor"
              viewBox="0 0 24 24"
              aria-hidden="true"
            >
              <path
                stroke-linecap="round"
                stroke-linejoin="round"
                stroke-width="1.5"
                d="M11 5H6a2 2 0 00-2 2v11a2 2 0 002 2h11a2 2 0 002-2v-5m-1.414-9.414a2 2 0 112.828 2.828L11.828 15H9v-2.828l8.586-8.586z"
              />
            </svg>
            编辑元信息
          </button>

          <button
            type="button"
            role="menuitem"
            class="w-full px-4 py-2.5 text-left text-sm text-[var(--text-primary)] hover:bg-[var(--bg-tertiary)] active:bg-[var(--bg-tertiary)]/80 transition-colors flex items-center touch-manipulation"
            @click="$emit('retry-title-translation')"
          >
            <ArrowPathIcon class="w-4 h-4 mr-3 text-[var(--text-secondary)] shrink-0" aria-hidden="true" />
            重新翻译标题
          </button>

          <button
            type="button"
            role="menuitem"
            class="w-full px-4 py-2.5 text-left text-sm text-[var(--text-primary)] hover:bg-[var(--bg-tertiary)] active:bg-[var(--bg-tertiary)]/80 transition-colors flex items-center touch-manipulation"
            @click="$emit('show-collections')"
          >
            <svg class="w-4 h-4 mr-3 text-[var(--text-secondary)] shrink-0" fill="none" stroke="currentColor" viewBox="0 0 24 24" aria-hidden="true">
              <path stroke-linecap="round" stroke-linejoin="round" stroke-width="1.5" d="M4 6h16M4 12h16M4 18h10" />
            </svg>
            在合集中查看
          </button>

          <!-- 分隔线 -->
          <div class="my-1 border-t border-[var(--border)]"></div>

          <!-- 添加标签 -->
          <button
            type="button"
            role="menuitem"
            class="w-full px-4 py-2.5 text-left text-sm text-[var(--text-primary)] hover:bg-[var(--bg-tertiary)] active:bg-[var(--bg-tertiary)]/80 transition-colors flex items-center touch-manipulation"
            @click="$emit('add-tag')"
          >
            <svg
              class="w-4 h-4 mr-3 text-[var(--text-secondary)] shrink-0"
              fill="none"
              stroke="currentColor"
              viewBox="0 0 24 24"
              aria-hidden="true"
            >
              <path
                stroke-linecap="round"
                stroke-linejoin="round"
                stroke-width="1.5"
                d="M7 7h.01M7 3h5c.512 0 1.024.195 1.414.586l7 7a2 2 0 010 2.828l-7 7a2 2 0 01-2.828 0l-7-7A1.994 1.994 0 013 12V7a4 4 0 014-4z"
              />
            </svg>
            添加标签
          </button>

          <!-- 添加到分类 -->
          <button
            type="button"
            role="menuitem"
            :aria-expanded="showCategorySubmenu"
            class="w-full px-4 py-2.5 text-left text-sm text-[var(--text-primary)] hover:bg-[var(--bg-tertiary)] active:bg-[var(--bg-tertiary)]/80 transition-colors flex items-center touch-manipulation"
            @click="toggleCategorySubmenu"
          >
            <svg
              class="w-4 h-4 mr-3 text-[var(--text-secondary)] shrink-0"
              fill="none"
              stroke="currentColor"
              viewBox="0 0 24 24"
              aria-hidden="true"
            >
              <path
                stroke-linecap="round"
                stroke-linejoin="round"
                stroke-width="1.5"
                d="M19 11H5m14 0a2 2 0 012 2v6a2 2 0 01-2 2H5a2 2 0 01-2-2v-6a2 2 0 012-2m14 0V9a2 2 0 00-2-2M5 11V9a2 2 0 012-2m0 0V5a2 2 0 012-2h6a2 2 0 012 2v2M7 7h10"
              />
            </svg>
            添加到分类
            <svg
              :class="[
                'w-4 h-4 ml-auto transition-transform text-[var(--text-secondary)]',
                showCategorySubmenu ? 'rotate-90' : ''
              ]"
              fill="none"
              stroke="currentColor"
              viewBox="0 0 24 24"
              aria-hidden="true"
            >
              <path
                stroke-linecap="round"
                stroke-linejoin="round"
                stroke-width="1.5"
                d="M9 5l7 7-7 7"
              />
            </svg>
          </button>

          <!-- 分类子菜单 -->
          <div
            v-if="showCategorySubmenu"
            class="mx-2 mt-1 rounded-lg border border-[var(--border)] bg-[var(--bg-primary)]/60 p-1"
          >
            <div v-if="isLoadingCategories" class="px-3 py-2 text-[var(--text-tertiary)] text-sm">
              加载中...
            </div>
            <div
              v-else-if="staticCategories.length === 0"
              class="px-3 py-2 text-[var(--text-tertiary)] text-sm"
            >
              暂无静态分类
            </div>
            <div v-else>
              <button
                v-for="category in staticCategories"
                :key="category.id"
                type="button"
                role="menuitem"
                class="w-full px-3 py-2 text-left text-sm transition-colors touch-manipulation flex items-center justify-between rounded-md"
                :class="isArchiveInCategory(category.id) 
                  ? 'text-[var(--positive-ink)] hover:bg-[var(--positive-ink)]/10 active:bg-[var(--positive-ink)]/15' 
                  : 'text-[var(--text-secondary)] hover:bg-[var(--bg-tertiary)] active:bg-[var(--bg-tertiary)]/80'"
                @click="handleCategoryAction(category.id)"
              >
                <span class="flex items-center">
                  <svg
                    v-if="isArchiveInCategory(category.id)"
                    class="w-3.5 h-3.5 mr-2 text-[var(--positive-ink)] shrink-0"
                    fill="none"
                    stroke="currentColor"
                    viewBox="0 0 24 24"
                    aria-hidden="true"
                  >
                    <path
                      stroke-linecap="round"
                      stroke-linejoin="round"
                      stroke-width="2"
                      d="M5 13l4 4L19 7"
                    />
                  </svg>
                  {{ category.name }}
                </span>
                <span class="text-xs opacity-75">
                  {{ isArchiveInCategory(category.id) ? '移出' : '添加' }}
                </span>
              </button>
            </div>
          </div>

          <!-- 分隔线 -->
          <div class="my-1 border-t border-[var(--border)]"></div>

          <!-- 删除漫画 -->
          <button
            type="button"
            role="menuitem"
            class="w-full px-4 py-2.5 text-left text-sm text-[var(--error-ink)] hover:bg-[var(--error-ink)]/10 active:bg-[var(--error-ink)]/15 transition-colors flex items-center touch-manipulation"
            @click="$emit('delete-archive')"
          >
            <svg
              class="w-4 h-4 mr-3 shrink-0"
              fill="none"
              stroke="currentColor"
              viewBox="0 0 24 24"
              aria-hidden="true"
            >
              <path
                stroke-linecap="round"
                stroke-linejoin="round"
                stroke-width="1.5"
                d="M19 7l-.867 12.142A2 2 0 0116.138 21H7.862a2 2 0 01-1.995-1.858L5 7m5 4v6m4-6v6m1-10V4a1 1 0 00-1-1h-4a1 1 0 00-1 1v3M4 7h16"
              />
            </svg>
            删除漫画
          </button>
        </div>
      </div>
    </div>
  </Transition>
</template>

<script setup lang="ts">
import { ref, computed, onMounted, nextTick, watch } from 'vue'
import { useQuery } from '@tanstack/vue-query'
import { ArrowPathIcon } from '@heroicons/vue/24/outline'
import { getCategories, getArchiveCategories } from '@/utils/api'
import type { Archive, Category } from '@/types/api'
import { useTitleDisplayStore } from '@/stores/titleDisplay'
import { archiveDisplaySubtitle, archiveDisplayTitle } from '@/utils/archiveTitle'
import ArchiveLikeButton from '@/components/ArchiveLikeButton.vue'

interface Props {
  show: boolean
  archive: Archive | null
  position: { x: number; y: number }
}

const props = defineProps<Props>()
const titleDisplayStore = useTitleDisplayStore()

const emit = defineEmits<{
  close: []
  'open-reader-new-tab': []
  'edit-metadata': []
  'retry-title-translation': []
  'show-collections': []
  'add-tag': []
  'add-to-category': [categoryId: string]
  'remove-from-category': [categoryId: string]
  'delete-archive': []
}>()

const menuRef = ref<HTMLElement>()
const showCategorySubmenu = ref(false)
const displayTitle = computed(() =>
  archiveDisplayTitle(props.archive, titleDisplayStore.displayTranslatedTitle),
)
const displaySubtitle = computed(() =>
  archiveDisplaySubtitle(props.archive, titleDisplayStore.displayTranslatedTitle),
)

// 获取分类数据
const { data: categories, isLoading: isLoadingCategories } = useQuery({
  queryKey: ['categories'],
  queryFn: getCategories,
})

// 获取档案所属分类数据
const { data: archiveCategories } = useQuery({
  queryKey: ['archiveCategories', computed(() => props.archive?.id)],
  queryFn: () => getArchiveCategories(props.archive!.id),
  enabled: computed(() => props.show && !!props.archive?.id),
})

// 静态分类
const staticCategories = computed(() => {
  return categories.value?.filter(cat => cat.isStatic) || []
})

const toggleCategorySubmenu = () => {
  showCategorySubmenu.value = !showCategorySubmenu.value
}

// 检查档案是否在指定分类中
const isArchiveInCategory = (categoryId: string): boolean => {
  return archiveCategories.value?.includes(categoryId) ?? false
}

// 处理分类操作（添加或移出）
const handleCategoryAction = (categoryId: string) => {
  if (isArchiveInCategory(categoryId)) {
    emit('remove-from-category', categoryId)
  } else {
    emit('add-to-category', categoryId)
  }
}

// 调整菜单位置，确保不超出屏幕边界
const adjustMenuPosition = async () => {
  await nextTick()
  // 等待菜单 DOM 完整渲染后再读取尺寸，否则首次打开时可能拿不到宽高
  await new Promise((resolve) => requestAnimationFrame(() => resolve(null)))

  const menu = menuRef.value
  if (!menu) return
  const rect = menu.getBoundingClientRect()
  const windowWidth = window.innerWidth
  const windowHeight = window.innerHeight

  const margin = 10
  let { x, y } = props.position

  // 将菜单坐标夹紧在可视区域内
  const maxX = Math.max(margin, windowWidth - rect.width - margin)
  const maxY = Math.max(margin, windowHeight - rect.height - margin)
  x = Math.min(Math.max(margin, x), maxX)
  y = Math.min(Math.max(margin, y), maxY)

  menu.style.left = `${x}px`
  menu.style.top = `${y}px`
}

const getMenuItems = () =>
  Array.from(menuRef.value?.querySelectorAll<HTMLButtonElement>('[role="menuitem"]:not(:disabled), [role="menuitemcheckbox"]:not(:disabled)') ?? []);

const handleMenuKeydown = (event: KeyboardEvent) => {
  if (event.key === 'Escape') {
    event.preventDefault();
    emit('close');
    return;
  }
  const items = getMenuItems();
  if (!items.length) return;
  const currentIndex = items.indexOf(document.activeElement as HTMLButtonElement);
  if (event.key === 'ArrowDown') {
    event.preventDefault();
    items[(currentIndex + 1) % items.length]?.focus();
  } else if (event.key === 'ArrowUp') {
    event.preventDefault();
    items[(currentIndex - 1 + items.length) % items.length]?.focus();
  } else if (event.key === 'Home') {
    event.preventDefault();
    items[0]?.focus();
  } else if (event.key === 'End') {
    event.preventDefault();
    items[items.length - 1]?.focus();
  }
};

// 监听显示状态变化，调整位置
watch(() => props.show, async (show) => {
  if (show) {
    showCategorySubmenu.value = false
    await adjustMenuPosition()
    getMenuItems()[0]?.focus()
  }
})

// 监听分类子菜单展开，重新调整位置
watch(showCategorySubmenu, () => {
  adjustMenuPosition()
})

watch(
  () => props.position,
  () => {
    if (props.show) {
      adjustMenuPosition()
    }
  },
  { deep: true }
)

onMounted(() => {
  if (props.show) {
    adjustMenuPosition()
  }
})
</script>

<style scoped>
.context-menu-enter-active {
  transition: opacity var(--motion-enter) var(--motion-ease);
}
.context-menu-leave-active {
  transition: opacity var(--motion-exit) ease;
}
.context-menu-enter-active .context-menu-surface {
  transition: transform var(--motion-enter) var(--motion-ease);
}
.context-menu-leave-active .context-menu-surface {
  transition: transform var(--motion-exit) ease;
}
.context-menu-enter-from,
.context-menu-leave-to {
  opacity: 0;
}
.context-menu-enter-from .context-menu-surface,
.context-menu-leave-to .context-menu-surface {
  transform: translateY(4px) scale(0.985);
}

@media (prefers-reduced-motion: reduce) {
  .context-menu-enter-from .context-menu-surface,
  .context-menu-leave-to .context-menu-surface {
    transform: none;
  }
}

@media (max-width: 767px) {
  .mobile-action-sheet {
    top: auto !important;
    right: 0.5rem;
    bottom: calc(env(safe-area-inset-bottom, 0px) + 0.5rem);
    left: 0.5rem !important;
    width: auto;
    max-width: none;
    max-height: min(72dvh, 38rem);
    border-radius: 0.75rem;
    padding-bottom: 0.5rem;
  }
}
</style>

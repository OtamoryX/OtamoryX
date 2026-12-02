<template>
  <header
    class="fixed left-0 right-0 top-[calc(env(safe-area-inset-top,0px)+3.5rem)] z-30 border-b border-[var(--border)] bg-[var(--bg-primary)] md:top-14"
  >
    <!-- 移动端书库工具栏 -->
    <div class="flex h-14 items-center justify-between px-4 md:hidden">
      <div
        class="flex items-center rounded-lg border border-[var(--border)] bg-[var(--bg-tertiary)] p-1"
      >
        <button
          class="min-h-9 rounded-md px-3 py-1 text-sm transition-colors"
          :class="
            viewMode !== 'collections'
              ? 'bg-[var(--bg-card)] text-[var(--text-primary)]'
              : 'text-[var(--text-secondary)] hover:text-[var(--text-primary)]'
          "
          :aria-pressed="viewMode !== 'collections'"
          @click="emit('set-view-mode', 'single')"
        >
          单本
        </button>
        <button
          class="min-h-9 rounded-md px-3 py-1 text-sm transition-colors"
          :class="
            viewMode === 'collections'
              ? 'bg-[var(--bg-card)] text-[var(--text-primary)]'
              : 'text-[var(--text-secondary)] hover:text-[var(--text-primary)]'
          "
          :aria-pressed="viewMode === 'collections'"
          @click="emit('set-view-mode', 'collections')"
        >
          合集
        </button>
      </div>

      <button
        type="button"
        class="relative flex h-10 w-10 items-center justify-center rounded text-[var(--text-secondary)] transition-colors hover:bg-[var(--bg-tertiary)] hover:text-[var(--text-primary)]"
        aria-label="搜索"
        title="搜索"
        @click="emit('toggle-mobile-search')"
      >
        <svg
          class="h-5 w-5"
          fill="none"
          stroke="currentColor"
          viewBox="0 0 24 24"
          aria-hidden="true"
        >
          <path
            stroke-linecap="round"
            stroke-linejoin="round"
            stroke-width="2"
            d="M21 21l-6-6m2-5a7 7 0 11-14 0a7 7 0 0114 0z"
          />
        </svg>
        <span
          v-if="activeFilterCount > 0 || searchQuery"
          class="absolute right-1 top-1 h-2.5 w-2.5 rounded-full border border-[var(--bg-primary)] bg-[var(--accent)]"
        />
      </button>
    </div>

    <!-- 桌面端书库工具栏 -->
    <div class="mx-auto hidden h-14 max-w-[1440px] items-center gap-4 px-6 md:flex">
      <!-- 视图切换 -->
      <div
        class="flex shrink-0 items-center rounded-lg border border-[var(--border)] bg-[var(--bg-tertiary)] p-1"
      >
        <button
          type="button"
          class="h-8 rounded-md px-3 text-sm transition-colors"
          :class="
            viewMode === 'single'
              ? 'bg-[var(--bg-card)] text-[var(--text-primary)]'
              : 'text-[var(--text-secondary)] hover:text-[var(--text-primary)]'
          "
          :aria-pressed="viewMode === 'single'"
          @click="emit('set-view-mode', 'single')"
        >
          单本
        </button>
        <button
          type="button"
          class="h-8 rounded-md px-3 text-sm transition-colors"
          :class="
            viewMode === 'collections'
              ? 'bg-[var(--bg-card)] text-[var(--text-primary)]'
              : 'text-[var(--text-secondary)] hover:text-[var(--text-primary)]'
          "
          :aria-pressed="viewMode === 'collections'"
          @click="emit('set-view-mode', 'collections')"
        >
          合集
        </button>
        <button
          type="button"
          class="h-8 rounded-md px-3 text-sm transition-colors"
          :class="
            viewMode === 'versions'
              ? 'bg-[var(--bg-card)] text-[var(--text-primary)]'
              : 'text-[var(--text-secondary)] hover:text-[var(--text-primary)]'
          "
          :aria-pressed="viewMode === 'versions'"
          @click="emit('set-view-mode', 'versions')"
        >
          多版本
        </button>
      </div>

      <!-- 搜索框 -->
      <div class="min-w-0 max-w-lg flex-1">
        <div class="flex items-center gap-2">
          <div class="relative min-w-0 flex-1">
            <input
              ref="desktopSearchInput"
              v-model="localSearchQuery"
              type="text"
              aria-label="搜索漫画或标签"
              placeholder="搜索漫画或标签"
              class="h-10 w-full rounded-lg border border-[var(--border)] bg-[var(--bg-card)] pl-9 pr-9 text-sm text-[var(--text-primary)] placeholder-[var(--text-tertiary)] transition-colors focus:border-[var(--accent)] focus:bg-[var(--bg-card)] focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-[var(--accent)]"
              @focus="isSearchFocused = true"
              @blur="isSearchFocused = false"
              @input="handleSearch"
            />
            <svg
              class="pointer-events-none absolute left-2.5 top-1/2 h-4 w-4 -translate-y-1/2 text-[var(--text-tertiary)]"
              fill="none"
              stroke="currentColor"
              viewBox="0 0 24 24"
              aria-hidden="true"
            >
              <path
                stroke-linecap="round"
                stroke-linejoin="round"
                stroke-width="2"
                d="M21 21l-6-6m2-5a7 7 0 11-14 0a7 7 0 0114 0z"
              />
            </svg>
            <button
              v-if="localSearchQuery"
              type="button"
              class="absolute right-1.5 top-1/2 flex h-7 w-7 -translate-y-1/2 items-center justify-center rounded-md text-[var(--text-tertiary)] transition-colors hover:bg-[var(--bg-tertiary)] hover:text-[var(--text-primary)]"
              aria-label="清除搜索"
              title="清除搜索"
              @click="clearSearch"
            >
              <svg class="h-3.5 w-3.5" fill="none" stroke="currentColor" viewBox="0 0 24 24" aria-hidden="true">
                <path stroke-linecap="round" stroke-linejoin="round" stroke-width="2" d="M6 18L18 6M6 6l12 12" />
              </svg>
            </button>
            <kbd
              v-else-if="!isSearchFocused"
              aria-hidden="true"
              class="pointer-events-none absolute right-2.5 top-1/2 -translate-y-1/2 rounded border border-[var(--border)] bg-[var(--bg-secondary)] px-1.5 py-0.5 font-mono text-[11px] leading-none text-[var(--text-tertiary)]"
            >/</kbd>
          </div>

          <button
            type="button"
            :class="[
              'relative flex h-10 w-10 flex-shrink-0 items-center justify-center rounded-lg border transition-colors',
              showAdvancedSearch
                ? 'border-[var(--accent)] bg-[var(--accent)]/20 text-[var(--accent-ink)]'
                : 'border-[var(--border)] bg-[var(--bg-tertiary)] text-[var(--text-secondary)] hover:border-[var(--accent)] hover:text-[var(--text-primary)]',
            ]"
            aria-label="高级筛选"
            title="高级筛选"
            :aria-expanded="showAdvancedSearch"
            @click="emit('toggle-advanced-search')"
          >
            <svg
              class="h-4 w-4"
              fill="none"
              stroke="currentColor"
              viewBox="0 0 24 24"
              aria-hidden="true"
            >
              <path
                stroke-linecap="round"
                stroke-linejoin="round"
                stroke-width="2"
                d="M3 4a1 1 0 011-1h16a1 1 0 011 1v2a1 1 0 01-.293.707L13 13.414V19a1 1 0 01-.553.894l-4 2A1 1 0 017 21v-7.586L3.293 6.707A1 1 0 013 6V4z"
              />
            </svg>
            <span
              v-if="activeFilterCount > 0"
              class="absolute -right-1.5 -top-1.5 flex h-4 w-4 items-center justify-center rounded-full bg-[var(--accent)] text-[11px] font-medium text-white"
            >
              {{ activeFilterCount }}
            </span>
          </button>
        </div>
      </div>

      <CategoryDropdown
        :selected-category-id="selectedCategoryId"
        :total-archives="totalArchives"
        @select-category="emit('select-category', $event)"
        @edit-category="emit('edit-category', $event)"
        @create-category="emit('create-category')"
      />
    </div>
  </header>
</template>

<script setup lang="ts">
import { onMounted, onUnmounted, ref, watch } from "vue";
import CategoryDropdown from "@/components/library/CategoryDropdown.vue";
import type { Category } from "@/types/api";

interface Props {
  searchQuery?: string;
  showAdvancedSearch?: boolean;
  activeFilterCount?: number;
  selectedCategoryId?: string | null;
  totalArchives?: number;
  viewMode?: "single" | "collections" | "versions";
}

const props = withDefaults(defineProps<Props>(), {
  searchQuery: "",
  showAdvancedSearch: false,
  activeFilterCount: 0,
  selectedCategoryId: null,
  totalArchives: 0,
  viewMode: "single",
});

const emit = defineEmits<{
  "toggle-mobile-search": [];
  search: [query: string];
  "toggle-advanced-search": [];
  "select-category": [categoryId: string | null];
  "edit-category": [category: Category];
  "create-category": [];
  "set-view-mode": [mode: "single" | "collections" | "versions"];
}>();

const localSearchQuery = ref(props.searchQuery);
const desktopSearchInput = ref<HTMLInputElement | null>(null);
const isSearchFocused = ref(false);

watch(
  () => props.searchQuery,
  (newValue) => {
    localSearchQuery.value = newValue;
  },
);

const handleSearch = () => {
  emit("search", localSearchQuery.value);
};

const clearSearch = () => {
  localSearchQuery.value = "";
  emit("search", "");
  desktopSearchInput.value?.focus();
};

const handleShortcutKeydown = (event: KeyboardEvent) => {
  if (
    event.key !== "/" ||
    event.ctrlKey ||
    event.metaKey ||
    event.altKey ||
    event.shiftKey
  ) {
    return;
  }
  const target = event.target as HTMLElement | null;
  if (
    target &&
    (target.tagName === "INPUT" ||
      target.tagName === "TEXTAREA" ||
      target.tagName === "SELECT" ||
      target.isContentEditable)
  ) {
    return;
  }
  const input = desktopSearchInput.value;
  if (!input || input.offsetParent === null) return;
  event.preventDefault();
  input.focus();
  input.select();
};

onMounted(() => {
  document.addEventListener("keydown", handleShortcutKeydown);
});

onUnmounted(() => {
  document.removeEventListener("keydown", handleShortcutKeydown);
});
</script>

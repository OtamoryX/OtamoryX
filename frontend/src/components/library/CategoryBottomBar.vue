<template>
  <div
    class="fixed bottom-0 left-0 right-0 z-40 md:hidden bg-[var(--bg-primary)] border-t border-[var(--border)] pb-[env(safe-area-inset-bottom,0px)]"
    style="height: calc(env(safe-area-inset-bottom, 0px) + 56px)"
  >
    <div
      class="h-[56px] overflow-x-auto overflow-y-hidden flex items-center px-4 gap-2 scrollbar-hide snap-x"
    >
      <!-- 全部标签 -->
      <button
        type="button"
        :class="[
          'snap-start flex-shrink-0 max-w-32 truncate px-3 h-11 rounded-lg text-xs font-medium transition-colors duration-150',
          !selectedCategoryId
            ? 'bg-[var(--bg-tertiary)] text-[var(--text-primary)] ring-1 ring-inset ring-[var(--border)]'
            : 'bg-transparent text-[var(--text-secondary)] hover:text-[var(--text-primary)] hover:bg-[var(--bg-tertiary)]',
        ]"
        style="min-width: 64px"
        :aria-pressed="!selectedCategoryId"
        @click="selectCategory(null)"
      >
        全部
      </button>

      <!-- 分类标签 -->
      <button
        v-for="category in categories"
        :key="category.id"
        type="button"
        :class="[
          'snap-start flex-shrink-0 max-w-32 truncate px-3 h-11 rounded-lg text-xs font-medium transition-colors duration-150',
          selectedCategoryId === category.id
            ? 'bg-[var(--bg-tertiary)] text-[var(--text-primary)] ring-1 ring-inset ring-[var(--border)]'
            : 'bg-transparent text-[var(--text-secondary)] hover:text-[var(--text-primary)] hover:bg-[var(--bg-tertiary)]',
        ]"
        style="min-width: 64px"
        :aria-pressed="selectedCategoryId === category.id"
        @click="selectCategory(category.id)"
      >
        {{ category.name }}
      </button>

      <!-- 创建按钮 -->
      <button
        class="snap-start flex-shrink-0 w-11 h-11 rounded-lg bg-[var(--bg-tertiary)] text-[var(--text-secondary)] hover:text-[var(--text-primary)] hover:bg-[var(--border)] transition-colors flex items-center justify-center"
        type="button"
        aria-label="创建分类"
        @click="createCategory"
      >
        <svg class="w-4 h-4" fill="none" stroke="currentColor" viewBox="0 0 24 24">
          <path stroke-linecap="round" stroke-linejoin="round" stroke-width="2" d="M12 6v6m0 0v6m0-6h6m-6 0H6" />
        </svg>
      </button>
    </div>
  </div>
</template>

<script setup lang="ts">
import { useQuery } from "@tanstack/vue-query";
import { getCategories } from "@/utils/api";

interface Props {
  selectedCategoryId?: string | null;
}

defineProps<Props>();

const emit = defineEmits<{
  "select-category": [categoryId: string | null];
  "create-category": [];
}>();

// 获取分类数据
const { data: categories } = useQuery({
  queryKey: ["categories"],
  queryFn: getCategories,
});

const selectCategory = (categoryId: string | null) => {
  emit("select-category", categoryId);
};

const createCategory = () => {
  emit("create-category");
};
</script>

<style scoped>
/* 隐藏滚动条但保持可滚动 */
.scrollbar-hide {
  -ms-overflow-style: none; /* IE and Edge */
  scrollbar-width: none; /* Firefox */
}

.scrollbar-hide::-webkit-scrollbar {
  display: none; /* Chrome, Safari and Opera */
}

/* Snap 滚动优化 */
.snap-x {
  scroll-snap-type: x mandatory;
}

.snap-start {
  scroll-snap-align: start;
}
</style>

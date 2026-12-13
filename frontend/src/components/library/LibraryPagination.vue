<template>
  <nav v-if="totalPages > 1" class="library-pagination" :aria-label="label">
    <button
      type="button"
      class="library-pagination__control"
      :disabled="currentPage === 1"
      @click="emit('change', currentPage - 1)"
    >
      上一页
    </button>
    <button
      type="button"
      class="library-pagination__control library-pagination__jump"
      :aria-label="`第 ${currentPage} 页，共 ${totalPages} 页，跳转页码`"
      aria-current="page"
      aria-haspopup="dialog"
      @click="emit('jump')"
    >
      {{ currentPage }} / {{ totalPages }}
    </button>
    <div class="library-pagination__pages">
      <template v-for="(page, index) in pages" :key="page ?? `gap-${index}`">
        <button
          v-if="page !== null"
          type="button"
          class="library-pagination__control library-pagination__number"
          :aria-label="`第 ${page} 页`"
          :aria-current="currentPage === page ? 'page' : undefined"
          @click="emit('change', page)"
        >
          {{ page }}
        </button>
        <span v-else class="library-pagination__ellipsis" aria-hidden="true"
          >...</span
        >
      </template>
    </div>
    <button
      type="button"
      class="library-pagination__control"
      :disabled="currentPage === totalPages"
      @click="emit('change', currentPage + 1)"
    >
      下一页
    </button>
  </nav>
</template>

<script setup lang="ts">
import { computed } from "vue";

const props = defineProps<{
  currentPage: number;
  totalPages: number;
  label: string;
}>();

const emit = defineEmits<{
  change: [page: number];
  jump: [];
}>();

// Keep the existing five-page window, with first/last pages always reachable.
const pages = computed(() => {
  const maxVisible = 5;
  const end = Math.min(
    props.totalPages,
    Math.max(1, props.currentPage - Math.floor(maxVisible / 2)) +
      maxVisible -
      1,
  );
  const start = Math.max(1, end - maxVisible + 1);
  const visible = new Set([1, props.totalPages]);
  for (let page = start; page <= end; page++) visible.add(page);
  const result: (number | null)[] = [];
  for (const page of [...visible].sort((a, b) => a - b)) {
    const previous = result[result.length - 1];
    if (previous != null && page > previous + 1) result.push(null);
    result.push(page);
  }
  return result;
});
</script>

<style scoped>
.library-pagination,
.library-pagination__pages {
  display: flex;
  align-items: center;
  justify-content: center;
  gap: 6px;
}

.library-pagination {
  max-width: 100%;
  padding: 16px 0;
}

.library-pagination__control {
  display: inline-flex;
  flex: 0 0 auto;
  align-items: center;
  justify-content: center;
  height: 44px;
  min-width: 44px;
  padding: 0 12px;
  border: 1px solid var(--border);
  border-radius: 6px;
  background: var(--bg-card);
  color: var(--text-secondary);
  font-size: 12px;
  font-weight: 500;
  line-height: 1;
  font-variant-numeric: tabular-nums;
  white-space: nowrap;
  cursor: pointer;
  transition:
    background-color var(--motion-fast) var(--motion-ease),
    border-color var(--motion-fast) var(--motion-ease),
    color var(--motion-fast) var(--motion-ease),
    scale var(--motion-fast) var(--motion-ease);
}

.library-pagination__control:not(:disabled):hover {
  background: var(--bg-tertiary);
  color: var(--text-primary);
}

.library-pagination__control[aria-current="page"] {
  border-color: var(--accent-ink);
  background: var(--bg-secondary);
  color: var(--text-primary);
}

.library-pagination__control:focus-visible {
  outline: 2px solid var(--accent-ink);
  outline-offset: 3px;
}

.library-pagination__control:disabled {
  opacity: 0.4;
  cursor: not-allowed;
}

.library-pagination__jump {
  flex-shrink: 1;
  min-width: 0;
}

.library-pagination__pages {
  display: none;
}

.library-pagination__ellipsis {
  min-width: 16px;
  color: var(--text-tertiary);
  font-size: 12px;
  text-align: center;
}

@media (min-width: 768px) {
  .library-pagination__control {
    height: 40px;
    min-width: 40px;
  }

  .library-pagination__number {
    padding-inline: 10px;
  }

  .library-pagination__jump {
    display: none;
  }

  .library-pagination__pages {
    display: flex;
  }
}

@media (prefers-reduced-motion: reduce) {
  .library-pagination__control {
    transition: none !important;
  }

  .library-pagination__control:active {
    scale: 1;
  }
}
</style>

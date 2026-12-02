<template>
  <div
    class="group-card relative overflow-hidden rounded-[14px] border bg-[var(--bg-card)] shadow-[var(--shadow-card)] cursor-pointer transition-[border-color,box-shadow] duration-200 hover:shadow-[var(--shadow-card-hover)]"
    :class="
      selected
        ? 'border-[var(--accent)]'
        : 'border-[var(--border)] hover:border-[var(--accent)]'
    "
    @click="emit('open', group)"
  >
    <div
      class="relative mx-2 mt-2 sm:mx-3 sm:mt-3 aspect-[2/3] overflow-hidden rounded-md bg-[var(--bg-tertiary)]"
    >
      <img
        v-if="coverUrl"
        :src="coverUrl"
        :alt="group.displayTitle"
        class="h-full w-full object-cover"
      />
      <div
        v-else
        class="flex h-full w-full items-center justify-center text-[var(--text-tertiary)]"
      >
        <svg
          class="h-10 w-10"
          fill="none"
          stroke="currentColor"
          viewBox="0 0 24 24"
          aria-hidden="true"
        >
          <path
            stroke-linecap="round"
            stroke-linejoin="round"
            stroke-width="1.5"
            d="M4 16l4.586-4.586a2 2 0 012.828 0L16 16m-2-2l1.586-1.586a2 2 0 012.828 0L20 14m-6-6h.01M6 20h12a2 2 0 002-2V6a2 2 0 00-2-2H6a2 2 0 00-2 2v12a2 2 0 002 2z"
          />
        </svg>
      </div>
      <label
        class="relative z-20 absolute left-1.5 top-1.5 flex h-6 w-6 cursor-pointer items-center justify-center rounded-md bg-black/55"
        @click.stop
      >
        <input
          :checked="selected"
          type="checkbox"
          class="h-4 w-4 accent-[var(--accent)]"
          :aria-label="`选择多版本组 ${group.displayTitle}`"
          @change="emit('toggle', group.id)"
        />
      </label>
    </div>
    <div class="px-2 pb-2 pt-2 sm:px-3 sm:pb-3">
      <h3
        class="min-h-8 sm:min-h-10 text-xs sm:text-sm font-medium leading-4 sm:leading-5 text-[var(--text-primary)]"
        :title="group.displayTitle"
      >
        <button
          type="button"
          class="group-open w-full text-left line-clamp-2 [overflow-wrap:anywhere] focus-visible:outline-none"
          :aria-label="`比较版本 ${group.displayTitle}`"
          @click.stop="emit('open', group)"
        >
          {{ group.displayTitle }}
        </button>
      </h3>
      <div class="mt-1 flex items-center justify-between gap-1 text-xs tabular-nums">
        <span class="min-w-0 truncate text-[var(--text-tertiary)]">
          {{ group.unitLabel }} · {{ group.members.length }} 本<span
            v-if="group.matchedMemberCount < group.members.length"
          >
            · 命中 {{ group.matchedMemberCount }}</span
          >
        </span>
        <span
          class="shrink-0"
          :class="
            group.recommendedArchiveId
              ? 'text-[var(--positive-ink)]'
              : group.status === 'keep_all'
                ? 'text-[var(--text-secondary)]'
                : 'text-[var(--warning-ink)]'
          "
        >
          {{
            group.recommendedArchiveId
              ? "已推荐保留"
              : group.status === "keep_all"
                ? "无需处理"
                : "需要人工比较"
          }}
        </span>
      </div>
    </div>
  </div>
</template>

<script setup lang="ts">
import { computed, onMounted, ref } from "vue";
import type { VersionGroup } from "@/types/api";
import { getArchiveThumbnail } from "@/utils/api";

const props = defineProps<{ group: VersionGroup; selected?: boolean }>();
const emit = defineEmits<{
  open: [group: VersionGroup];
  toggle: [id: string];
}>();
const coverUrl = ref<string | null>(null);
const coverId = computed(
  () => props.group.recommendedArchiveId || props.group.members[0]?.archive.id,
);
onMounted(async () => {
  if (coverId.value)
    coverUrl.value = await getArchiveThumbnail(coverId.value).catch(() => null);
});
</script>

<style scoped>
.line-clamp-2 {
  display: -webkit-box;
  -webkit-line-clamp: 2;
  -webkit-box-orient: vertical;
  overflow: hidden;
}

.group-open::after {
  content: "";
  position: absolute;
  inset: 0;
  z-index: 10;
}

.group-card:has(.group-open:focus-visible) {
  outline: 2px solid var(--accent-ink);
  outline-offset: 3px;
}
</style>

<template>
  <button
    v-if="removable"
    type="button"
    :class="[
      'group inline-flex items-center px-2.5 py-1 rounded-md text-xs font-medium transition-colors cursor-pointer',
      colorClasses,
    ]"
    :aria-label="`移除标签 ${displayText}`"
    @click="handleClick"
  >
    <span class="mr-1.5 truncate">{{ displayText }}</span>
    <svg
      class="w-3 h-3 opacity-60 group-hover:opacity-100 transition-opacity shrink-0"
      fill="none"
      stroke="currentColor"
      viewBox="0 0 24 24"
      aria-hidden="true"
    >
      <path
        stroke-linecap="round"
        stroke-linejoin="round"
        stroke-width="2"
        d="M6 18L18 6M6 6l12 12"
      />
    </svg>
  </button>
  <span
    v-else
    :class="[
      'inline-flex items-center px-2.5 py-1 rounded-md text-xs font-medium transition-colors',
      colorClasses,
    ]"
    @click="handleClick"
  >
    <span class="truncate">{{ displayText }}</span>
  </span>
</template>

<script setup lang="ts">
import { computed } from "vue";
import type { Tag } from "@/types/api";
import { tagDisplayText } from "@/utils/tagDisplay";

interface Props {
  tag: Tag;
  removable?: boolean;
  color?: "default" | "blue" | "green" | "purple" | "red" | "yellow";
  showNamespace?: boolean;
}

const props = withDefaults(defineProps<Props>(), {
  removable: false,
  color: "default",
  showNamespace: true,
});

const emit = defineEmits<{
  remove: [tagId: string];
  click: [tag: Tag];
}>();

const displayText = computed(() => tagDisplayText(props.tag, props.showNamespace));

const colorClasses = computed(() => {
  const colorMap = {
    default:
      "bg-[var(--bg-tertiary)] border border-[var(--border)] hover:border-[var(--accent)] text-[var(--text-primary)]",
    blue: "bg-[var(--accent)]/12 border border-[var(--accent)]/30 hover:bg-[var(--accent)]/18 text-[var(--accent-ink)]",
    green:
      "bg-[var(--positive-ink)]/12 border border-[var(--positive-ink)]/30 hover:bg-[var(--positive-ink)]/18 text-[var(--positive-ink)]",
    purple:
      "bg-[var(--bg-tertiary)] border border-[var(--border)] hover:border-[var(--accent)] text-[var(--text-primary)]",
    red: "bg-[var(--error-ink)]/12 border border-[var(--error-ink)]/30 hover:bg-[var(--error-ink)]/18 text-[var(--error-ink)]",
    yellow:
      "bg-[var(--warning-ink)]/12 border border-[var(--warning-ink)]/30 hover:bg-[var(--warning-ink)]/18 text-[var(--warning-ink)]",
  };
  return colorMap[props.color];
});

const handleClick = () => {
  if (props.removable) {
    emit("remove", props.tag.id);
  } else {
    emit("click", props.tag);
  }
};
</script>

<style scoped>
.truncate {
  max-width: 200px;
}
</style>

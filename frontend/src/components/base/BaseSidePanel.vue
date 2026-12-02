<template>
  <transition name="side-panel">
    <div
      v-if="show"
      :class="['fixed inset-0', zIndex === undefined ? 'z-40' : '']"
      :style="zIndexStyle"
      @click="handleMaskClick"
    >
      <!-- 背景遮罩 -->
      <div class="absolute inset-0 bg-black/30 backdrop-blur-sm" />

      <!-- 侧边面板 -->
      <div
        ref="panelRef"
        tabindex="-1"
        role="dialog"
        aria-modal="true"
        :aria-label="title"
        :class="[
          'side-panel-surface absolute right-0 top-0 h-full w-full bg-[var(--bg-primary)] backdrop-blur-md text-[var(--text-primary)] overflow-y-auto focus-visible:outline-none md:border-l md:border-[var(--border)]',
          widthClass,
        ]"
        @click.stop
      >
        <!-- 面板头部 -->
        <div
          class="sticky top-0 z-10 bg-[var(--bg-primary)]/95 backdrop-blur-md border-b border-[var(--border)] px-4 pb-3 pt-[calc(env(safe-area-inset-top,0px)+0.75rem)] md:p-6"
        >
          <slot name="header"
:title="title" :on-close="handleClose">
            <div class="flex items-center justify-between">
              <h2 class="text-lg font-semibold">
                {{ title }}
              </h2>
              <button
                v-if="closable"
                class="toolbar-button flex h-11 w-11 items-center justify-center rounded-lg hover:bg-[var(--bg-tertiary)] transition-colors"
                type="button"
                aria-label="关闭侧边面板"
                @click="handleClose"
              >
                <svg
                  class="w-5 h-5"
                  fill="none"
                  stroke="currentColor"
                  viewBox="0 0 24 24"
                >
                  <path
                    stroke-linecap="round"
                    stroke-linejoin="round"
                    stroke-width="2"
                    d="M6 18L18 6M6 6l12 12"
                  />
                </svg>
              </button>
            </div>
          </slot>
        </div>

        <!-- 面板内容 -->
        <div class="panel-content p-4 pb-[calc(env(safe-area-inset-bottom,0px)+1rem)] md:p-6">
          <slot />
        </div>

        <!-- 面板底部 -->
        <div
          v-if="$slots.footer"
          class="sticky bottom-0 bg-[var(--bg-primary)] backdrop-blur-md border-t border-[var(--border)] px-4 pb-[calc(env(safe-area-inset-bottom,0px)+1rem)] pt-4 md:p-6"
        >
          <slot name="footer" />
        </div>
      </div>
    </div>
  </transition>
</template>

<script setup lang="ts">
import { computed, nextTick, onMounted, onUnmounted, ref, watch } from "vue";

interface Props {
  show: boolean;
  title: string;
  width?: "narrow" | "normal" | "wide";
  closable?: boolean;
  maskClosable?: boolean;
  zIndex?: number;
}

const props = withDefaults(defineProps<Props>(), {
  width: "normal",
  closable: true,
  maskClosable: true,
});

const emit = defineEmits<{
  close: [];
}>();

const panelRef = ref<HTMLElement | null>(null);
const previouslyFocused = ref<HTMLElement | null>(null);

const widthClass = computed(() => {
  const widthMap = {
    narrow: "md:w-80 md:max-w-80",
    normal: "md:w-96 md:max-w-96",
    wide: "md:w-lg md:max-w-lg",
  };
  return widthMap[props.width];
});

const zIndexStyle = computed(() =>
  props.zIndex !== undefined ? { zIndex: props.zIndex } : undefined,
);

const handleClose = () => {
  emit("close");
};

const handleMaskClick = () => {
  if (props.maskClosable) {
    handleClose();
  }
};

const focusableSelector = [
  "a[href]",
  "button:not([disabled])",
  "input:not([disabled])",
  "select:not([disabled])",
  "textarea:not([disabled])",
  "[tabindex]:not([tabindex='-1'])",
].join(",");

const focusInitialElement = async () => {
  await nextTick();
  const panel = panelRef.value;
  if (!panel) return;
  const firstFocusable = panel.querySelector<HTMLElement>(focusableSelector);
  (firstFocusable ?? panel).focus();
};

watch(
  () => props.show,
  async (show) => {
    if (show) {
      previouslyFocused.value = document.activeElement as HTMLElement | null;
      await focusInitialElement();
      return;
    }
    if (previouslyFocused.value?.isConnected) {
      previouslyFocused.value.focus();
    }
    previouslyFocused.value = null;
  },
);

const handleKeydown = (event: KeyboardEvent) => {
  if (!props.show) return;
  if (event.key === "Escape" && props.closable) {
    event.stopPropagation();
    handleClose();
    return;
  }
  if (event.key !== "Tab") return;

  const panel = panelRef.value;
  if (!panel) return;
  const focusable = Array.from(
    panel.querySelectorAll<HTMLElement>(focusableSelector),
  );
  if (focusable.length === 0) {
    event.preventDefault();
    panel.focus();
    return;
  }

  const first = focusable[0];
  const last = focusable[focusable.length - 1];
  if (event.shiftKey && document.activeElement === first) {
    event.preventDefault();
    last.focus();
  } else if (!event.shiftKey && document.activeElement === last) {
    event.preventDefault();
    first.focus();
  }
};

onMounted(() => {
  document.addEventListener("keydown", handleKeydown, true);
});

onUnmounted(() => {
  document.removeEventListener("keydown", handleKeydown, true);
});
</script>

<style scoped>
.side-panel-enter-active { transition: opacity var(--motion-enter) var(--motion-ease); }
.side-panel-leave-active { transition: opacity var(--motion-exit) ease; }
.side-panel-enter-active .side-panel-surface { transition: transform var(--motion-enter) var(--motion-ease); }
.side-panel-leave-active .side-panel-surface { transition: transform var(--motion-exit) ease; }
.side-panel-enter-from, .side-panel-leave-to { opacity: 0; }
.side-panel-enter-from .side-panel-surface, .side-panel-leave-to .side-panel-surface { transform: translateX(100%); }
@media (prefers-reduced-motion: reduce) {
  .side-panel-enter-from .side-panel-surface, .side-panel-leave-to .side-panel-surface { transform: none; }
}

/* 工具栏按钮样式 */
.toolbar-button {
  backdrop-filter: blur(8px);
  border: 1px solid var(--border);
  transition: background-color var(--motion-fast) var(--motion-ease), border-color var(--motion-fast) var(--motion-ease), scale var(--motion-fast) var(--motion-ease);
}

.toolbar-button:hover {
  background: var(--bg-tertiary);
  border-color: var(--border);
}

/* 滚动条样式 */
.panel-content::-webkit-scrollbar {
  width: 6px;
}

.panel-content::-webkit-scrollbar-track {
  background: var(--bg-tertiary);
  border-radius: 3px;
}

.panel-content::-webkit-scrollbar-thumb {
  background: var(--border);
  border-radius: 3px;
}

.panel-content::-webkit-scrollbar-thumb:hover {
  background: var(--text-tertiary);
}
</style>

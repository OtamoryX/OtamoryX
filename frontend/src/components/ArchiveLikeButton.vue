<template>
  <span class="archive-like" :class="{ 'archive-like-menu': variant === 'menu' }" @click.stop @touchstart.stop @touchend.stop @contextmenu.stop>
    <button
      type="button"
      class="like-button"
      :class="[`like-button-${variant}`, { 'is-liked': liked }]"
      :role="variant === 'menu' ? 'menuitemcheckbox' : undefined"
      :aria-checked="variant === 'menu' ? liked : undefined"
      :aria-pressed="variant !== 'menu' ? liked : undefined"
      :aria-label="liked ? '取消喜欢' : '喜欢'"
      :title="liked ? '取消喜欢' : '喜欢'"
      :aria-busy="pending"
      :disabled="pending || !archive"
      @click.stop.prevent="toggle()"
      @keydown.enter.stop
      @keydown.space.stop
    >
      <HeartIcon class="like-heart" aria-hidden="true" :fill="liked ? 'currentColor' : 'none'" />
      <span v-if="variant === 'menu'">{{ liked ? '取消喜欢' : '喜欢' }}</span>
    </button>
    <span v-if="error && variant !== 'card'" role="alert" class="like-error">{{ error }}</span>
    <!-- Fixed so the message escapes the card's overflow clipping; never shifts the grid. -->
    <span v-if="error && variant === 'card' && toastVisible" role="alert" class="like-toast">{{ error }}</span>
  </span>
</template>

<script setup lang="ts">
import { onUnmounted, ref, watch } from 'vue';
import { HeartIcon } from '@heroicons/vue/24/outline';
import type { Archive } from '@/types/api';
import { useArchiveLike, claimPersonalErrorToast, releasePersonalErrorToast } from '@/composables/useArchiveLike';

const props = withDefaults(defineProps<{
  archive?: Archive | null;
  variant?: 'card' | 'menu' | 'reader';
}>(), { variant: 'card' });
const { liked, pending, error, toggle } = useArchiveLike(() => props.archive);

const toastVisible = ref(false);
let toastTimer: ReturnType<typeof setTimeout> | null = null;
const toastOwner = Symbol();
const releaseToast = () => {
  if (toastTimer) clearTimeout(toastTimer);
  toastTimer = null;
  toastVisible.value = false;
  if (props.archive) releasePersonalErrorToast(props.archive.id, toastOwner);
};
watch(error, (message) => {
  const id = props.archive?.id;
  if (message && props.variant === 'card' && id) {
    if (claimPersonalErrorToast(id, toastOwner)) {
      if (toastTimer) clearTimeout(toastTimer);
      toastVisible.value = true;
      toastTimer = setTimeout(() => { toastVisible.value = false; }, 6000);
    }
  } else {
    releaseToast();
  }
}, { immediate: true });
onUnmounted(releaseToast);
</script>

<style scoped>
.archive-like { position: relative; display: inline-flex; }
.like-button { display: inline-flex; align-items: center; justify-content: center; min-width: 44px; min-height: 44px; border-radius: 8px; color: var(--text-secondary); }
.like-button:hover { color: var(--accent-ink); background: var(--bg-tertiary); }
.like-button.is-liked { color: var(--accent-ink); }
.like-button.is-liked .like-heart { fill: currentColor; }
.like-button:disabled { cursor: wait; opacity: .65; }
.like-heart { width: 20px; height: 20px; stroke-width: 1.5; transition: scale var(--motion-fast) var(--motion-ease); }
.like-button:not(:disabled):active .like-heart { scale: .9; }
.like-button-card { background: var(--bg-card); border: 1px solid var(--border); box-shadow: var(--shadow-card); }
.archive-like-menu { display: block; }
.like-button-menu { width: 100%; justify-content: flex-start; gap: 12px; padding: 10px 16px; border-radius: 0; font-size: 14px; color: var(--text-primary); }
.like-button-menu .like-heart { width: 16px; height: 16px; }
.like-button-reader {
  width: 44px;
  height: 44px;
  color: var(--reader-text, #f3ede2);
  border: 1px solid rgb(243 237 226 / .14);
  transition: background-color var(--motion-fast) var(--motion-ease), border-color var(--motion-fast) var(--motion-ease);
}
.like-button-reader .like-heart { stroke-width: 2; }
.like-button-reader:hover:not(:disabled) { background: rgb(243 237 226 / .14); border-color: rgb(243 237 226 / .24); color: var(--reader-text, #f3ede2); }
.like-button-reader.is-liked,
.like-button-reader.is-liked:hover:not(:disabled) { color: var(--seal-on-dark); border-color: var(--seal-on-dark); }
.like-button-reader:focus-visible { outline: 2px solid var(--seal-on-dark); outline-offset: 3px; }
@media (min-width: 768px) {
  .like-button-reader { width: 38px; height: 38px; min-width: 38px; min-height: 38px; }
}
.like-error { position: absolute; z-index: 30; top: calc(100% + 4px); right: 0; width: 190px; border: 1px solid var(--border); border-radius: 8px; padding: 8px 10px; background: var(--bg-card); color: var(--error-ink); font-size: 12px; line-height: 1.5; box-shadow: var(--shadow-card-hover); }
.like-toast { position: fixed; left: 50%; bottom: calc(env(safe-area-inset-bottom, 0px) + 1.25rem); transform: translateX(-50%); z-index: 80; width: min(22rem, calc(100vw - 2rem)); border: 1px solid var(--border); border-radius: 10px; padding: 10px 14px; background: var(--bg-card); color: var(--error-ink); font-size: 13px; line-height: 1.5; text-align: center; box-shadow: var(--shadow-card-hover); pointer-events: none; }
.archive-like-menu .like-error { position: static; display: block; width: auto; margin: 0 16px 8px; box-shadow: none; }
.like-button-reader + .like-error { top: auto; bottom: calc(100% + 96px); }
@media (prefers-reduced-motion: reduce) {
  .like-heart { transition: none; }
  .like-button:not(:disabled):active .like-heart { scale: 1; }
}
</style>

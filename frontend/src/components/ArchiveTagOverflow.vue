<template>
  <button
    ref="trigger"
    type="button"
    class="archive-tag-overflow-trigger relative z-20 shrink-0 rounded-md px-1.5 text-xs leading-6 text-[var(--text-secondary)] hover:bg-[var(--bg-tertiary)] hover:text-[var(--text-primary)]"
    :aria-label="`查看其余 ${tags.length} 个标签`"
    :aria-expanded="isOpen"
    :aria-controls="isOpen ? panelId : undefined"
    aria-haspopup="dialog"
    @pointerdown.stop="pointerType = $event.pointerType"
    @pointerenter="hoverOpen"
    @pointerleave="scheduleClose"
    @focus="focusOpen"
    @blur="focusLeave"
    @click.stop="togglePinned"
    @touchstart.stop
    @touchend.stop
    @touchmove.stop
    @touchcancel.stop
    @contextmenu.stop.prevent
    @keydown.tab="enterPanel"
  >+{{ tags.length }}</button>
  <Teleport to="body">
    <div
      v-if="isOpen"
      :id="panelId"
      ref="panel"
      class="archive-tag-popover"
      role="dialog"
      aria-label="其余标签"
      :style="panelStyle"
      @pointerenter="cancelClose"
      @pointerleave="scheduleClose"
      @focusout="focusLeave"
      @click.stop
      @pointerdown.stop
      @touchstart.stop
      @touchend.stop
      @touchmove.stop
      @touchcancel.stop
      @contextmenu.stop.prevent
    >
      <p class="mb-2 text-xs text-[var(--text-secondary)]">其余标签</p>
      <div class="flex flex-wrap gap-1.5">
        <button
          v-for="(tag, index) in tags"
          :key="tag.id"
          type="button"
          class="archive-overflow-tag rounded-md bg-[var(--bg-tertiary)] px-2 py-1 text-left text-xs leading-5 text-[var(--text-secondary)] hover:text-[var(--text-primary)]"
          :title="tagDisplayText(tag)"
          :aria-label="`按标签筛选：${tagDisplayText(tag)}`"
          @click.stop="selectTag(tag)"
          @keydown.tab="leavePanel($event, index)"
        >{{ tagDisplayText(tag) }}</button>
      </div>
    </div>
  </Teleport>
</template>

<script lang="ts">
// One owner across card instances, including pinned and hover-open previews.
let closeActiveTagPopover: (() => void) | undefined;
</script>

<script setup lang="ts">
import { nextTick, onDeactivated, onUnmounted, ref, useId, watch } from 'vue';
import type { CSSProperties } from 'vue';
import type { Tag } from '@/types/api';
import { tagDisplayText } from '@/utils/tagDisplay';

const props = defineProps<{ tags: Tag[] }>();
const emit = defineEmits<{ 'tag-click': [tag: Tag] }>();
const panelId = `archive-tags-${useId()}`;
const trigger = ref<HTMLButtonElement | null>(null);
const panel = ref<HTMLElement | null>(null);
const isOpen = ref(false);
const panelStyle = ref<CSSProperties>({ visibility: 'hidden' });
let pinned = false;
let pointerType = '';
let suppressFocus = false;
let closeTimer: ReturnType<typeof setTimeout> | undefined;
let frame: number | undefined;
let resizeObserver: ResizeObserver | undefined;

const cancelClose = () => { clearTimeout(closeTimer); };
const open = () => {
  cancelClose();
  if (closeActiveTagPopover !== close) closeActiveTagPopover?.();
  closeActiveTagPopover = close;
  if (!isOpen.value) panelStyle.value = { visibility: 'hidden' };
  isOpen.value = true;
};
const close = () => {
  cancelClose();
  if (closeActiveTagPopover === close) closeActiveTagPopover = undefined;
  pinned = false;
  isOpen.value = false;
  cleanup();
};
const hoverOpen = (event: PointerEvent) => {
  if (event.pointerType === 'mouse') open();
};
const focusOpen = () => {
  if (!suppressFocus && pointerType !== 'touch') open();
  pointerType = '';
};
const scheduleClose = () => {
  cancelClose();
  if (pinned) return;
  closeTimer = setTimeout(() => {
    if (!trigger.value?.contains(document.activeElement) && !panel.value?.contains(document.activeElement)) close();
  }, 180);
};
const focusLeave = (event: FocusEvent) => {
  const next = event.relatedTarget;
  if (next instanceof Node && (trigger.value?.contains(next) || panel.value?.contains(next))) return;
  close();
};
const togglePinned = () => {
  if (pinned) close();
  else { pinned = true; open(); }
};
const selectTag = (tag: Tag) => {
  emit('tag-click', tag);
  close();
};
const focusTrigger = () => {
  suppressFocus = true;
  trigger.value?.focus({ preventScroll: true });
  suppressFocus = false;
};
const enterPanel = (event: KeyboardEvent) => {
  if (!event.shiftKey && isOpen.value) {
    event.preventDefault();
    panel.value?.querySelector<HTMLButtonElement>('button')?.focus();
  }
};
const leavePanel = (event: KeyboardEvent, index: number) => {
  if (event.shiftKey && index === 0) {
    event.preventDefault();
    focusTrigger();
  } else if (!event.shiftKey && index === props.tags.length - 1) {
    // Teleport must not move the next Tab to the end of the document.
    const focusables = Array.from(document.querySelectorAll<HTMLElement>('button, a[href], input, select, textarea, [tabindex]'))
      .filter(element => element.tabIndex >= 0 && !element.matches(':disabled') && !element.closest('[inert]') && !panel.value?.contains(element) && element.getClientRects().length > 0);
    const next = focusables[focusables.indexOf(trigger.value!) + 1];
    if (next) { event.preventDefault(); next.focus(); }
    close();
  }
};
const outsidePointer = (event: PointerEvent) => {
  if (event.target instanceof Node && !trigger.value?.contains(event.target) && !panel.value?.contains(event.target)) close();
};
const escape = (event: KeyboardEvent) => {
  if (event.key !== 'Escape') return;
  event.preventDefault();
  event.stopPropagation();
  if (panel.value?.contains(document.activeElement)) focusTrigger();
  close();
};
const position = () => {
  if (!trigger.value || !panel.value) return;
  const anchor = trigger.value.getBoundingClientRect();
  const viewport = window.visualViewport;
  const left = viewport?.offsetLeft ?? 0;
  const top = viewport?.offsetTop ?? 0;
  const width = viewport?.width ?? window.innerWidth;
  const height = viewport?.height ?? window.innerHeight;
  const inset = 8;
  if (anchor.bottom < top || anchor.top > top + height || anchor.right < left || anchor.left > left + width) { close(); return; }
  const bounds = panel.value.getBoundingClientRect();
  const panelWidth = Math.max(0, Math.min(320, width - inset * 2));
  const belowSpace = Math.max(0, top + height - inset - anchor.bottom - 6);
  const aboveSpace = Math.max(0, anchor.top - top - inset - 6);
  // Prefer below when the natural content fits. Otherwise choose the larger side,
  // cap the scrollable panel there, and never clamp it back over its trigger.
  const naturalHeight = Math.min(Math.max(bounds.height, panel.value.scrollHeight), 320);
  const placeBelow = belowSpace >= naturalHeight || belowSpace >= aboveSpace;
  const maxHeight = Math.min(320, placeBelow ? belowSpace : aboveSpace);
  const panelHeight = Math.min(naturalHeight, maxHeight);
  const y = placeBelow ? anchor.bottom + 6 : anchor.top - panelHeight - 6;
  panelStyle.value = {
    width: `${panelWidth}px`,
    left: `${Math.max(left + inset, Math.min(anchor.left, left + width - panelWidth - inset))}px`,
    top: `${y}px`,
    maxHeight: `${maxHeight}px`,
  };
};
const queuePosition = (event?: Event) => {
  if (event?.target instanceof Node && panel.value?.contains(event.target)) return;
  if (frame !== undefined) return;
  frame = requestAnimationFrame(() => { frame = undefined; position(); });
};
const cleanup = () => {
  document.removeEventListener('pointerdown', outsidePointer, true);
  document.removeEventListener('keydown', escape, true);
  window.removeEventListener('scroll', queuePosition, true);
  window.removeEventListener('resize', queuePosition);
  window.visualViewport?.removeEventListener('resize', queuePosition);
  window.visualViewport?.removeEventListener('scroll', queuePosition);
  resizeObserver?.disconnect();
  if (frame !== undefined) cancelAnimationFrame(frame);
  frame = undefined;
};
watch(isOpen, async value => {
  cleanup();
  if (!value) return;
  await nextTick();
  if (!isOpen.value) return;
  position();
  if (!isOpen.value) return;
  document.addEventListener('pointerdown', outsidePointer, true);
  document.addEventListener('keydown', escape, true);
  window.addEventListener('scroll', queuePosition, { capture: true, passive: true });
  window.addEventListener('resize', queuePosition, { passive: true });
  window.visualViewport?.addEventListener('resize', queuePosition, { passive: true });
  window.visualViewport?.addEventListener('scroll', queuePosition, { passive: true });
  if (typeof ResizeObserver !== 'undefined') {
    resizeObserver = new ResizeObserver(() => queuePosition());
    if (panel.value) resizeObserver.observe(panel.value);
  }
});
watch(() => props.tags, () => { if (isOpen.value) close(); });
onDeactivated(close);
onUnmounted(close);
</script>

<style scoped>
.archive-tag-overflow-trigger,
.archive-overflow-tag {
  transition: background-color 140ms ease, color 140ms ease;
}
.archive-tag-overflow-trigger:focus-visible,
.archive-overflow-tag:focus-visible {
  outline: 2px solid var(--accent-ink);
  outline-offset: 2px;
}
.archive-tag-popover {
  position: fixed;
  box-sizing: border-box;
  z-index: 160;
  width: min(320px, calc(100vw - 16px));
  max-height: min(320px, calc(100dvh - 16px));
  overflow-y: auto;
  overscroll-behavior: contain;
  padding: 12px;
  border: 1px solid var(--border);
  border-radius: 12px;
  background: var(--bg-card);
  box-shadow: var(--shadow-card-hover);
  scrollbar-width: thin;
  scrollbar-color: var(--border) var(--bg-card);
}
.archive-overflow-tag {
  max-width: 100%;
  overflow-wrap: anywhere;
}
@media (prefers-reduced-motion: reduce) {
  .archive-tag-overflow-trigger,
  .archive-overflow-tag { transition: none; }
}
</style>

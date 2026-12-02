<template>
  <Transition name="context-menu">
    <div v-if="show" class="fixed inset-0 z-50" @click.self="emit('close')" @contextmenu.prevent.self="emit('close')">
      <div
        ref="menuRef"
        role="menu"
        :aria-label="collection?.displayTitle ? `${collection.displayTitle} 操作菜单` : '合集操作菜单'"
        :style="{ left: `${position.x}px`, top: `${position.y}px` }"
        class="context-menu-surface mobile-action-sheet absolute w-[320px] max-w-[calc(100vw-20px)] bg-[var(--bg-card)]/95 backdrop-blur-xl border border-[var(--border)] rounded-xl shadow-2xl py-2"
        @click.stop
        @contextmenu.prevent.stop
        @keydown="handleMenuKeydown"
      >
        <div class="px-4 py-3 border-b border-[var(--border)] bg-[var(--bg-primary)]/55">
          <div class="text-sm font-medium leading-snug text-[var(--text-primary)] break-words">{{ collection?.displayTitle }}</div>
          <div v-if="collection?.subtitle" class="mt-1 text-xs text-[var(--text-tertiary)] break-words">{{ collection.subtitle }}</div>
          <div v-if="collection" class="mt-1 text-xs text-[var(--text-secondary)] tabular-nums">{{ collection.contentCount }} 个内容 · {{ collection.memberCount }} 个文件</div>
        </div>
        <div class="py-1">
          <button type="button" role="menuitem" class="w-full px-4 py-2.5 text-left text-sm text-[var(--text-primary)] hover:bg-[var(--bg-tertiary)] transition-colors flex items-center" @click="emit('continue-reading')"><BookOpenIcon class="w-4 h-4 mr-3 text-[var(--text-secondary)] shrink-0" aria-hidden="true" />继续阅读</button>
          <button type="button" role="menuitem" class="w-full px-4 py-2.5 text-left text-sm text-[var(--text-primary)] hover:bg-[var(--bg-tertiary)] transition-colors flex items-center" @click="emit('open')"><RectangleStackIcon class="w-4 h-4 mr-3 text-[var(--text-secondary)] shrink-0" aria-hidden="true" />查看合集</button>
          <button type="button" role="menuitem" class="w-full px-4 py-2.5 text-left text-sm text-[var(--text-primary)] hover:bg-[var(--bg-tertiary)] transition-colors flex items-center" @click="emit('edit')"><PencilSquareIcon class="w-4 h-4 mr-3 text-[var(--text-secondary)] shrink-0" aria-hidden="true" />编辑合集信息</button>
          <template v-if="canManage">
            <div class="my-1 border-t border-[var(--border)]" />
            <button type="button" role="menuitem" class="w-full px-4 py-2.5 text-left text-sm text-[var(--text-primary)] hover:bg-[var(--bg-tertiary)] transition-colors flex items-center" @click="emit('rebuild')"><ArrowPathIcon class="w-4 h-4 mr-3 text-[var(--text-secondary)] shrink-0" aria-hidden="true" />重新识别全部合集</button>
            <button type="button" role="menuitem" class="w-full px-4 py-2.5 text-left text-sm text-[var(--error-ink)] hover:bg-[var(--error-ink)]/10 transition-colors flex items-center" @click="emit('delete-with-members')"><TrashIcon class="w-4 h-4 mr-3 shrink-0" aria-hidden="true" />删除此合集及成员漫画</button>
          </template>
        </div>
      </div>
    </div>
  </Transition>
</template>

<script setup lang="ts">
import { nextTick, ref, watch } from 'vue'
import { ArrowPathIcon, BookOpenIcon, PencilSquareIcon, RectangleStackIcon, TrashIcon } from '@heroicons/vue/24/outline'
import type { CollectionSummary } from '@/types/api'

const props = defineProps<{ show: boolean; collection: CollectionSummary | null; position: { x: number; y: number }; canManage: boolean }>()
const emit = defineEmits<{ close: []; open: []; 'continue-reading': []; edit: []; rebuild: []; 'delete-with-members': [] }>()
const menuRef = ref<HTMLElement | null>(null)

const getMenuItems = () =>
  Array.from(menuRef.value?.querySelectorAll<HTMLButtonElement>('[role="menuitem"]') ?? [])

const handleMenuKeydown = (event: KeyboardEvent) => {
  if (event.key === 'Escape') {
    event.preventDefault()
    emit('close')
    return
  }
  const items = getMenuItems()
  if (!items.length) return
  const currentIndex = items.indexOf(document.activeElement as HTMLButtonElement)
  if (event.key === 'ArrowDown') {
    event.preventDefault()
    items[(currentIndex + 1) % items.length]?.focus()
  } else if (event.key === 'ArrowUp') {
    event.preventDefault()
    items[(currentIndex - 1 + items.length) % items.length]?.focus()
  } else if (event.key === 'Home') {
    event.preventDefault()
    items[0]?.focus()
  } else if (event.key === 'End') {
    event.preventDefault()
    items[items.length - 1]?.focus()
  }
}

watch(() => props.show, async (show) => {
  if (!show) return
  await nextTick()
  const menu = menuRef.value
  if (!menu) return
  const bounds = menu.getBoundingClientRect()
  if (bounds.right > window.innerWidth - 8) menu.style.left = `${Math.max(8, window.innerWidth - bounds.width - 8)}px`
  if (bounds.bottom > window.innerHeight - 8) menu.style.top = `${Math.max(8, window.innerHeight - bounds.height - 8)}px`
  getMenuItems()[0]?.focus()
})
</script>

<style scoped>
.context-menu-enter-active { transition: opacity var(--motion-enter) var(--motion-ease); }
.context-menu-leave-active { transition: opacity var(--motion-exit) ease; }
.context-menu-enter-active .context-menu-surface { transition: transform var(--motion-enter) var(--motion-ease); }
.context-menu-leave-active .context-menu-surface { transition: transform var(--motion-exit) ease; }
.context-menu-enter-from, .context-menu-leave-to { opacity: 0; }
.context-menu-enter-from .context-menu-surface, .context-menu-leave-to .context-menu-surface { transform: translateY(4px) scale(0.985); }

@media (prefers-reduced-motion: reduce) {
  .context-menu-enter-from .context-menu-surface, .context-menu-leave-to .context-menu-surface { transform: none; }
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
    overflow-y: auto;
    border-radius: 0.75rem;
    padding-bottom: 0.5rem;
  }
}
</style>

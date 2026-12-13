<template>
  <BaseModal
    :show="true"
    title="添加标签"
    width="md"
    :z-index="9999"
    @close="$emit('close')"
  >
    <div class="space-y-4">
      <!-- 标签名称 -->
      <div>
        <label for="tagName" class="block text-sm font-medium text-[var(--text-primary)] mb-2">
          标签名称 <span class="text-[var(--error-ink)]">*</span>
        </label>
        <input
          id="tagName"
          v-model="form.name"
          type="text"
          required
          class="w-full px-4 py-3 bg-[var(--bg-tertiary)] border border-[var(--border)] rounded-lg text-[var(--text-primary)] placeholder-[var(--text-tertiary)] focus:border-[var(--accent)] focus-visible:ring-2 focus-visible:ring-[var(--accent)] focus:bg-[var(--bg-secondary)] transition-colors"
          placeholder="输入标签名称"
          @keyup.enter="handleSubmit"
        />
      </div>

      <!-- 命名空间 -->
      <div>
        <label for="namespace" class="block text-sm font-medium text-[var(--text-primary)] mb-2">
          命名空间
        </label>
        <input
          id="namespace"
          v-model="form.namespace"
          type="text"
          class="w-full px-4 py-3 bg-[var(--bg-tertiary)] border border-[var(--border)] rounded-lg text-[var(--text-primary)] placeholder-[var(--text-tertiary)] focus:border-[var(--accent)] focus-visible:ring-2 focus-visible:ring-[var(--accent)] focus:bg-[var(--bg-secondary)] transition-colors"
          placeholder="输入命名空间（可选，默认为 general）"
          @keyup.enter="handleSubmit"
        />
      </div>

      <p v-if="reservedNamespace" role="alert" class="text-sm text-[var(--error-ink)]">个人状态由阅读和喜欢操作管理</p>
      <p v-else-if="reservedSystemNew" role="alert" class="text-sm text-[var(--error-ink)]">新入库状态由阅读进度自动维护</p>

      <!-- 预设命名空间快捷按钮 -->
      <div>
        <label class="block text-sm font-medium text-[var(--text-primary)] mb-2">
          常用命名空间
        </label>
        <div class="flex flex-wrap gap-2">
          <button
            v-for="preset in presetNamespaces"
            :key="preset"
            type="button"
            class="px-3 py-1 text-sm bg-[var(--bg-tertiary)] hover:bg-[var(--bg-tertiary)] border border-[var(--border)] rounded-md text-[var(--text-primary)] transition-colors"
            @click="form.namespace = preset"
          >
            {{ preset }}
          </button>
        </div>
      </div>

      <!-- 漫画信息 -->
      <div v-if="archive" class="bg-[var(--bg-tertiary)] p-3 rounded-lg border border-[var(--border)]">
        <div class="flex items-center space-x-3">
          <svg
            class="w-5 h-5 text-[var(--accent-ink)] flex-shrink-0"
            fill="none"
            stroke="currentColor"
            viewBox="0 0 24 24"
          >
            <path
              stroke-linecap="round"
              stroke-linejoin="round"
              stroke-width="2"
              d="M19 11H5m14 0a2 2 0 012 2v6a2 2 0 01-2 2H5a2 2 0 01-2-2v-6a2 2 0 012-2m14 0V9a2 2 0 00-2-2M5 11V9a2 2 0 012-2m0 0V5a2 2 0 012-2h6a2 2 0 012 2v2M7 7h10"
            />
          </svg>
          <div class="flex-1 min-w-0">
            <div class="text-[var(--text-primary)] font-medium truncate">{{ displayTitle }}</div>
            <div
              v-if="displaySubtitle"
              class="text-[var(--text-tertiary)] text-xs leading-4 truncate"
              :title="displaySubtitle"
            >
              {{ displaySubtitle }}
            </div>
            <div class="text-[var(--text-secondary)] text-sm">{{ archive.pageCount }} 页</div>
          </div>
        </div>
      </div>
    </div>

    <template #footer>
      <div class="flex justify-end space-x-3">
        <button
          type="button"
          class="px-6 py-2 text-[var(--text-secondary)] hover:text-[var(--text-primary)] bg-[var(--bg-tertiary)] hover:bg-[var(--bg-tertiary)] rounded-lg transition-colors duration-200"
          @click="$emit('close')"
        >
          取消
        </button>
        <button
          type="button"
          :disabled="isLoading || !form.name?.trim() || reservedNamespace || reservedSystemNew"
          class="px-6 py-2 bg-[var(--accent)] hover:bg-[var(--accent-hover)] text-white rounded-lg transition-colors duration-200 disabled:opacity-50 disabled:cursor-not-allowed flex items-center"
          @click="handleSubmit"
        >
          <svg
            v-if="isLoading"
            class="animate-spin -ml-1 mr-2 h-4 w-4"
            fill="none"
            viewBox="0 0 24 24"
          >
            <circle
              class="opacity-25"
              cx="12"
              cy="12"
              r="10"
              stroke="currentColor"
              stroke-width="4"
            />
            <path
              class="opacity-75"
              fill="currentColor"
              d="M4 12a8 8 0 018-8V0C5.373 0 0 5.373 0 12h4zm2 5.291A7.962 7.962 0 014 12H0c0 3.042 1.135 5.824 3 7.938l3-2.647z"
            />
          </svg>
          {{ isLoading ? '添加中...' : '添加标签' }}
        </button>
      </div>
    </template>
  </BaseModal>
</template>

<script setup lang="ts">
import { computed, ref, onMounted } from 'vue'
import BaseModal from '@/components/base/BaseModal.vue'
import type { Archive } from '@/types/api'
import { useTitleDisplayStore } from '@/stores/titleDisplay'
import { archiveDisplaySubtitle, archiveDisplayTitle } from '@/utils/archiveTitle'

interface Props {
  archive?: Archive
}

const props = defineProps<Props>()
const titleDisplayStore = useTitleDisplayStore()

const emit = defineEmits<{
  close: []
  submit: [tagName: string, namespace: string]
}>()

const isLoading = ref(false)
const displayTitle = computed(() =>
  archiveDisplayTitle(props.archive, titleDisplayStore.displayTranslatedTitle),
)
const displaySubtitle = computed(() =>
  archiveDisplaySubtitle(props.archive, titleDisplayStore.displayTranslatedTitle),
)
const form = ref({
  name: '',
  namespace: 'general',
})

const reservedNamespace = computed(() => form.value.namespace.trim().toLowerCase() === 'personal');
const reservedSystemNew = computed(() =>
  form.value.namespace.trim().toLowerCase() === 'system' && form.value.name.trim().toLowerCase() === 'new',
);

const presetNamespaces = ['general', 'artist', 'series', 'character', 'genre', 'language', 'publisher']

const handleSubmit = async () => {
  if (!form.value.name?.trim() || reservedNamespace.value || reservedSystemNew.value) return

  isLoading.value = true
  try {
    await emit('submit', form.value.name.trim(), form.value.namespace.trim() || 'general')
  } catch (error) {
    console.error('Tag submission error:', error)
  } finally {
    isLoading.value = false
  }
}

onMounted(() => {
  // 聚焦到标签名称输入框
  const tagNameInput = document.getElementById('tagName') as HTMLInputElement
  if (tagNameInput) {
    setTimeout(() => tagNameInput.focus(), 100)
  }
})
</script>

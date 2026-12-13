<template>
  <div :style="{ height: `${panelHeight}px` }">
  <Transition
    enter-active-class="transition-[opacity,transform,translate,scale] duration-200 ease-out"
    enter-from-class="opacity-0 -translate-y-2"
    enter-to-class="opacity-100 translate-y-0"
    leave-active-class="transition-[opacity,transform,translate,scale] duration-150 ease-in"
    leave-from-class="opacity-100 translate-y-0"
    leave-to-class="opacity-0 -translate-y-2"
  >
    <div v-if="show" ref="panelElement" class="fixed left-0 right-0 top-28 z-30 border-b border-[var(--border)] bg-[var(--bg-primary)] px-6 py-4 shadow-sm">
      <div class="max-w-[1392px] mx-auto">
        <div class="grid grid-cols-1 sm:grid-cols-2 lg:grid-cols-4 gap-3">

          <!-- 标签筛选 -->
          <div>
            <label class="block text-xs text-[var(--text-secondary)] mb-1">标签</label>
            <div class="relative">
              <input
                v-model="tagInput"
                type="text"
                placeholder="输入标签筛选..."
                class="w-full px-3 py-1.5 text-sm bg-[var(--bg-tertiary)] border border-[var(--border)] rounded text-[var(--text-primary)] placeholder-[var(--text-tertiary)] focus:border-[var(--accent)] focus-visible:ring-2 focus-visible:ring-[var(--accent)]/35 transition-colors"
                @focus="showTagDropdown = true"
                @blur="handleTagBlur"
                @input="tagInput = ($event.target as HTMLInputElement).value"
              />
              <!-- 标签下拉建议 -->
              <div
                v-if="showTagDropdown && filteredTagSuggestions.length > 0"
                class="absolute left-0 right-0 z-50 mt-1 max-h-[200px] overflow-y-auto bg-[var(--bg-primary)] border border-[var(--border)] rounded shadow-lg"
              >
                <button
                  v-for="tag in filteredTagSuggestions"
                  :key="`${tag.namespace}:${tag.name}`"
                  class="flex items-center w-full px-3 py-1.5 text-left text-sm hover:bg-[var(--bg-tertiary)] transition-colors"
                  @mousedown.prevent="addTag(tag)"
                >
                  <span class="text-[var(--accent-ink)] mr-1">{{ tagNamespaceLabel(tag.namespace) }}:</span>
                  <span class="text-[var(--text-primary)]">{{ tagDisplayName(tag) }}</span>
                </button>
              </div>
            </div>
            <!-- 已选标签 chips -->
            <div v-if="selectedTags.length > 0" class="flex flex-wrap gap-1 mt-1.5">
              <span
                v-for="tag in selectedTags"
                :key="tag"
                class="inline-flex items-center px-2 py-0.5 rounded text-xs bg-[var(--accent)]/20 text-[var(--accent-ink)] border border-[var(--accent)]/30"
              >
                {{ tagFilterDisplayText(tag) }}
                <button type="button" :aria-label="`移除标签 ${tag}`" class="ml-1 hover:text-[var(--text-primary)]" @click="removeTag(tag)">×</button>
              </span>
            </div>
            <div
              v-if="props.currentFilters?.themeIds?.length"
              class="mt-1.5 inline-flex items-center rounded border border-[var(--accent)]/30 bg-[var(--accent)]/15 px-2 py-0.5 text-xs text-[var(--accent-ink)]"
            >
              主题筛选
            </div>
          </div>

          <!-- 页数范围 -->
          <div>
            <label class="block text-xs text-[var(--text-secondary)] mb-1">页数范围</label>
            <div class="flex items-center gap-2">
              <input
                v-model.number="localFilters.minPages"
                type="number"
                min="0"
                placeholder="最少"
                class="w-full px-3 py-1.5 text-sm bg-[var(--bg-tertiary)] border border-[var(--border)] rounded text-[var(--text-primary)] placeholder-[var(--text-tertiary)] focus:border-[var(--accent)] focus-visible:ring-2 focus-visible:ring-[var(--accent)]/35 transition-colors"
              />
              <span class="text-[var(--text-tertiary)] text-xs">~</span>
              <input
                v-model.number="localFilters.maxPages"
                type="number"
                min="0"
                placeholder="最多"
                class="w-full px-3 py-1.5 text-sm bg-[var(--bg-tertiary)] border border-[var(--border)] rounded text-[var(--text-primary)] placeholder-[var(--text-tertiary)] focus:border-[var(--accent)] focus-visible:ring-2 focus-visible:ring-[var(--accent)]/35 transition-colors"
              />
            </div>
          </div>

          <!-- 添加时间范围 -->
          <div>
            <label class="block text-xs text-[var(--text-secondary)] mb-1">添加时间</label>
            <div class="flex items-center gap-2">
              <input
                v-model="localFilters.createdAfter"
                type="date"
                class="w-full px-2 py-1.5 text-sm bg-[var(--bg-tertiary)] border border-[var(--border)] rounded text-[var(--text-primary)] focus:border-[var(--accent)] focus-visible:ring-2 focus-visible:ring-[var(--accent)]/35 transition-colors"
              />
              <span class="text-[var(--text-tertiary)] text-xs">~</span>
              <input
                v-model="localFilters.createdBefore"
                type="date"
                class="w-full px-2 py-1.5 text-sm bg-[var(--bg-tertiary)] border border-[var(--border)] rounded text-[var(--text-primary)] focus:border-[var(--accent)] focus-visible:ring-2 focus-visible:ring-[var(--accent)]/35 transition-colors"
              />
            </div>
          </div>

          <!-- 文件大小范围 -->
          <div>
            <label class="block text-xs text-[var(--text-secondary)] mb-1">文件大小 (MB)</label>
            <div class="flex items-center gap-2">
              <input v-model.number="localFilters.minFileSizeMb" type="number" min="0" placeholder="最小" class="w-full px-3 py-1.5 text-sm bg-[var(--bg-tertiary)] border border-[var(--border)] rounded text-[var(--text-primary)] placeholder-[var(--text-tertiary)] focus:border-[var(--accent)] focus-visible:ring-2 focus-visible:ring-[var(--accent)]/35 transition-colors" />
              <span class="text-[var(--text-tertiary)] text-xs">~</span>
              <input v-model.number="localFilters.maxFileSizeMb" type="number" min="0" placeholder="最大" class="w-full px-3 py-1.5 text-sm bg-[var(--bg-tertiary)] border border-[var(--border)] rounded text-[var(--text-primary)] placeholder-[var(--text-tertiary)] focus:border-[var(--accent)] focus-visible:ring-2 focus-visible:ring-[var(--accent)]/35 transition-colors" />
            </div>
          </div>

          <!-- 排序 -->
          <div>
            <label class="block text-xs text-[var(--text-secondary)] mb-1">排序</label>
            <div class="flex items-center gap-2">
              <select
                v-model="localFilters.sortBy"
                class="flex-1 px-2 py-1.5 text-sm bg-[var(--bg-tertiary)] border border-[var(--border)] rounded text-[var(--text-primary)] focus:border-[var(--accent)] focus-visible:ring-2 focus-visible:ring-[var(--accent)]/35 transition-colors"
              >
                <option v-for="option in sortOptions" :key="option.value" :value="option.value">{{ option.label }}</option>
              </select>
              <button
                type="button"
                class="p-1.5 bg-[var(--bg-tertiary)] border border-[var(--border)] rounded text-[var(--text-secondary)] hover:text-[var(--text-primary)] hover:border-[var(--accent)] transition-colors"
                :aria-label="localFilters.sortOrder === 'asc' ? '切换为降序' : '切换为升序'"
                :title="localFilters.sortOrder === 'asc' ? '升序' : '降序'"
                @click="toggleSortOrder"
              >
                <svg v-if="localFilters.sortOrder === 'asc'" class="w-4 h-4" fill="none" stroke="currentColor" viewBox="0 0 24 24">
                  <path stroke-linecap="round" stroke-linejoin="round" stroke-width="2" d="M3 4h13M3 8h9m-9 4h6m4 0l4-4m0 0l4 4m-4-4v12" />
                </svg>
                <svg v-else class="w-4 h-4" fill="none" stroke="currentColor" viewBox="0 0 24 24">
                  <path stroke-linecap="round" stroke-linejoin="round" stroke-width="2" d="M3 4h13M3 8h9m-9 4h9m5-4v12m0 0l-4-4m4 4l4-4" />
                </svg>
              </button>
            </div>
          </div>

        </div>

        <!-- 操作按钮 -->
        <div class="flex items-center justify-between mt-3 pt-2 border-t border-[var(--bg-tertiary)]">
          <span v-if="activeFilterCount > 0" class="text-xs text-[var(--accent-ink)]">
            已启用 {{ activeFilterCount }} 项筛选
          </span>
          <span v-else class="text-xs text-[var(--text-secondary)]">暂无筛选条件</span>
          <div class="flex items-center gap-2">
            <button
              :disabled="!props.canSaveDynamicCategory"
              class="px-3 py-1 text-xs rounded border border-[var(--accent)]/45 text-[var(--accent-ink)] hover:bg-[var(--accent)]/15 disabled:opacity-40 disabled:cursor-not-allowed transition-colors"
              @click="emit('save-dynamic-category')"
            >
              保存为动态分类
            </button>
            <button
              class="px-3 py-1 text-xs text-[var(--text-secondary)] hover:text-[var(--text-primary)] transition-colors"
              @click="handleReset"
            >
              重置
            </button>
            <button
              class="px-4 py-1 text-xs bg-[var(--accent)] text-white rounded hover:bg-[var(--accent-hover)] transition-colors"
              @click="handleApply"
            >
              应用筛选
            </button>
          </div>
        </div>
      </div>
    </div>
  </Transition>
  </div>
</template>

<script setup lang="ts">
import { ref, computed, watch, onBeforeUnmount } from 'vue'
import { useQuery } from '@tanstack/vue-query'
import { getTags } from '@/utils/api'
import type { SearchParams, Tag } from '@/types/api'
import { tagDisplayName, tagFilterDisplayText, tagNamespaceLabel, tagSearchText } from '@/utils/tagDisplay'

interface Props {
  show: boolean
  currentFilters?: Partial<SearchParams>
  canSaveDynamicCategory?: boolean
  viewMode?: 'single' | 'collections' | 'versions'
}

const props = withDefaults(defineProps<Props>(), {
  show: false,
  canSaveDynamicCategory: false,
  viewMode: 'single',
})

const emit = defineEmits<{
  'apply-filters': [filters: Partial<SearchParams>]
  'reset-filters': []
  'save-dynamic-category': []
}>()

// Reserve the fixed panel's actual height, including breakpoint and tag wrapping changes.
const panelElement = ref<HTMLElement | null>(null)
const panelHeight = ref(0)
let panelObserver: ResizeObserver | null = null
watch(panelElement, (panel) => {
  panelObserver?.disconnect()
  panelObserver = null
  if (!panel) {
    panelHeight.value = 0
    return
  }
  const measure = () => { panelHeight.value = Math.ceil(panel.getBoundingClientRect().height) }
  measure()
  if (typeof ResizeObserver !== 'undefined') {
    panelObserver = new ResizeObserver(measure)
    panelObserver.observe(panel)
  }
}, { flush: 'post' })
onBeforeUnmount(() => panelObserver?.disconnect())

const tagInput = ref('')
const showTagDropdown = ref(false)
const selectedTags = ref<string[]>([])

interface LocalFilters {
  minPages?: number
  maxPages?: number
  minFileSizeMb?: number
  maxFileSizeMb?: number
  createdAfter?: string
  createdBefore?: string
  sortBy: string
  sortOrder: string
}

const localFilters = ref<LocalFilters>({
  sortBy: 'createdAt',
  sortOrder: 'asc',
})

const sortOptions = computed(() => {
  if (props.viewMode === 'collections') {
    return [
      { value: 'recognitionPriority', label: '识别优先' },
      { value: 'createdAt', label: '最近收录' },
      { value: 'title', label: '标题' },
      { value: 'contentCount', label: '内容数' },
      { value: 'memberCount', label: '文件数' },
    ]
  }
  if (props.viewMode === 'versions') {
    return [
      { value: 'recognitionPriority', label: '识别优先' },
      { value: 'title', label: '标题' },
      { value: 'reclaimableSize', label: '可释放空间' },
      { value: 'memberCount', label: '版本数' },
      { value: 'createdAt', label: '最近收录' },
    ]
  }
  return [
    { value: 'createdAt', label: '添加时间' },
    { value: 'title', label: '标题' },
    { value: 'fileSize', label: '文件大小' },
    { value: 'pageCount', label: '页数' },
    { value: 'updatedAt', label: '更新时间' },
  ]
})

// 获取所有标签用于自动完成
const { data: allTags } = useQuery({
  queryKey: ['tags'],
  queryFn: getTags,
  staleTime: 5 * 60 * 1000,
})

const filteredTagSuggestions = computed<Tag[]>(() => {
  const input = tagInput.value.trim().toLowerCase()
  if (!input || !allTags.value) return []
  return allTags.value
    .filter(tag => {
      const alreadySelected = selectedTags.value.includes(`${tag.namespace}:${tag.name}`)
      return !alreadySelected && tagSearchText(tag).includes(input)
    })
    .slice(0, 8)
})

const activeFilterCount = computed(() => {
  let count = 0
  if (selectedTags.value.length > 0) count++
  if (props.currentFilters?.themeIds?.length) count++
  if (localFilters.value.minPages != null || localFilters.value.maxPages != null) count++
  if (localFilters.value.minFileSizeMb != null || localFilters.value.maxFileSizeMb != null) count++
  if (localFilters.value.createdAfter || localFilters.value.createdBefore) count++
  if (localFilters.value.sortBy !== 'createdAt' || localFilters.value.sortOrder !== 'asc') count++
  return count
})

const addTag = (tag: Tag) => {
  const tagStr = `${tag.namespace}:${tag.name}`
  if (!selectedTags.value.includes(tagStr)) {
    selectedTags.value.push(tagStr)
  }
  tagInput.value = ''
  showTagDropdown.value = false
}

const removeTag = (tag: string) => {
  selectedTags.value = selectedTags.value.filter(t => t !== tag)
}

const handleTagBlur = () => {
  setTimeout(() => { showTagDropdown.value = false }, 150)
}

const toggleSortOrder = () => {
  localFilters.value.sortOrder = localFilters.value.sortOrder === 'asc' ? 'desc' : 'asc'
}

const handleApply = () => {
  const filters: Partial<SearchParams> = {
    sortBy: localFilters.value.sortBy,
    sortOrder: localFilters.value.sortOrder,
  }
  if (selectedTags.value.length > 0) {
    filters.tags = selectedTags.value
  }
  if (props.currentFilters?.themeIds?.length) {
    filters.themeIds = props.currentFilters.themeIds
  }
  if (localFilters.value.minPages != null) {
    filters.minPages = localFilters.value.minPages
  }
  if (localFilters.value.maxPages != null) {
    filters.maxPages = localFilters.value.maxPages
  }
  if (localFilters.value.minFileSizeMb != null) filters.minFileSize = Math.round(localFilters.value.minFileSizeMb * 1024 * 1024)
  if (localFilters.value.maxFileSizeMb != null) filters.maxFileSize = Math.round(localFilters.value.maxFileSizeMb * 1024 * 1024)
  if (localFilters.value.createdAfter) {
    filters.createdAfter = localFilters.value.createdAfter
  }
  if (localFilters.value.createdBefore) {
    filters.createdBefore = localFilters.value.createdBefore
  }
  emit('apply-filters', filters)
}

const handleReset = () => {
  selectedTags.value = []
  tagInput.value = ''
  localFilters.value = { sortBy: 'createdAt', sortOrder: 'asc' }
  emit('reset-filters')
}

// 同步外部传入的当前筛选状态
watch(() => props.currentFilters, (filters) => {
  if (!filters) return
  if (filters.tags) selectedTags.value = [...filters.tags]
  if (filters.minPages != null) localFilters.value.minPages = filters.minPages
  if (filters.maxPages != null) localFilters.value.maxPages = filters.maxPages
  if (filters.minFileSize != null) localFilters.value.minFileSizeMb = filters.minFileSize / 1024 / 1024
  if (filters.maxFileSize != null) localFilters.value.maxFileSizeMb = filters.maxFileSize / 1024 / 1024
  if (filters.createdAfter) localFilters.value.createdAfter = filters.createdAfter
  if (filters.createdBefore) localFilters.value.createdBefore = filters.createdBefore
  if (filters.sortBy) localFilters.value.sortBy = filters.sortBy
  if (filters.sortOrder) localFilters.value.sortOrder = filters.sortOrder
}, { immediate: true })

watch(() => props.viewMode, () => {
  const firstOption = sortOptions.value[0]
  if (firstOption && !sortOptions.value.some(option => option.value === localFilters.value.sortBy)) {
    localFilters.value.sortBy = firstOption.value
  }
})
</script>

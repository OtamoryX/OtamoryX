<template>
  <BaseModal
    :show="true"
    :title="isEditing ? '编辑分类' : '创建分类'"
    width="lg"
    :z-index="9999"
    @close="$emit('close')"
  >
    <div class="space-y-6">
      <!-- 分类类型选择（仅创建时显示） -->
      <div v-if="!isEditing">
        <label class="block text-sm font-medium text-[var(--text-primary)] mb-2">分类类型</label>
        <div class="flex space-x-6">
          <label class="flex items-center cursor-pointer group">
            <input
              v-model="categoryType"
              type="radio"
              value="static"
              class="h-4 w-4 text-[var(--accent-ink)] bg-[var(--bg-tertiary)] border-[var(--border)] focus:ring-[var(--accent)] focus:ring-offset-0 rounded"
            />
            <span class="ml-3 text-sm text-[var(--text-primary)] group-hover:text-[var(--accent-ink)]">静态分类</span>
          </label>
          <label class="flex items-center cursor-pointer group">
            <input
              v-model="categoryType"
              type="radio"
              value="dynamic"
              class="h-4 w-4 text-[var(--accent-ink)] bg-[var(--bg-tertiary)] border-[var(--border)] focus:ring-[var(--accent)] focus:ring-offset-0 rounded"
            />
            <span class="ml-3 text-sm text-[var(--text-primary)] group-hover:text-[var(--accent-ink)]">动态分类</span>
          </label>
        </div>
      </div>

      <!-- 分类名称 -->
      <div>
        <label for="name"
class="block text-sm font-medium text-[var(--text-primary)] mb-2">
          分类名称 <span class="text-[var(--error-ink)]">*</span>
        </label>
        <input
          id="name"
          v-model="form.name"
          type="text"
          required
          class="w-full px-4 py-3 bg-[var(--bg-tertiary)] border border-[var(--border)] rounded-lg text-[var(--text-primary)] placeholder-[var(--text-tertiary)] focus:border-[var(--accent)] focus-visible:ring-2 focus-visible:ring-[var(--accent)] focus:bg-[var(--bg-secondary)] transition-colors"
          placeholder="输入分类名称"
        />
      </div>

      <!-- 描述 -->
      <div>
        <label
          for="description"
          class="block text-sm font-medium text-[var(--text-primary)] mb-2"
        >
          描述
        </label>
        <textarea
          id="description"
          v-model="form.description"
          rows="3"
          class="w-full px-4 py-3 bg-[var(--bg-tertiary)] border border-[var(--border)] rounded-lg text-[var(--text-primary)] placeholder-[var(--text-tertiary)] focus:border-[var(--accent)] focus-visible:ring-2 focus-visible:ring-[var(--accent)] focus:bg-[var(--bg-secondary)] transition-colors resize-none"
          placeholder="输入分类描述（可选）"
        />
      </div>

      <!-- 分类类型显示（编辑时显示） -->
      <div
        v-if="isEditing"
        class="bg-[var(--bg-tertiary)] p-4 rounded-lg border border-[var(--border)]"
      >
        <div class="flex items-center space-x-3">
          <div
            :class="[
              'p-2 rounded-lg',
              isStatic
                ? 'bg-[var(--accent)]/15 text-[var(--accent-ink)]'
                : 'bg-[var(--positive-ink)]/15 text-[var(--positive-ink)]',
            ]"
          >
            <svg
              v-if="isStatic"
              class="w-5 h-5"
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
            <svg
              v-else
              class="w-5 h-5"
              fill="none"
              stroke="currentColor"
              viewBox="0 0 24 24"
            >
              <path
                stroke-linecap="round"
                stroke-linejoin="round"
                stroke-width="2"
                d="M13 10V3L4 14h7v7l9-11h-7z"
              />
            </svg>
          </div>
          <div>
            <span class="text-[var(--text-primary)] font-medium">
              {{ isStatic ? "静态分类" : "动态分类" }}
            </span>
            <p class="text-xs text-[var(--text-secondary)] mt-1">
              {{ isStatic ? "手动管理漫画分类" : "根据搜索条件自动分类" }}
            </p>
          </div>
        </div>
      </div>

      <!-- 动态分类的搜索条件 -->
      <div v-if="!isEditing && categoryType === 'dynamic'"
class="space-y-4">
        <h4 class="text-sm font-semibold text-[var(--accent-ink)] flex items-center">
          <svg
            class="w-4 h-4 mr-2"
            fill="none"
            stroke="currentColor"
            viewBox="0 0 24 24"
          >
            <path
              stroke-linecap="round"
              stroke-linejoin="round"
              stroke-width="2"
              d="M13 10V3L4 14h7v7l9-11h-7z"
            />
          </svg>
          搜索条件
        </h4>

        <div class="bg-[var(--bg-tertiary)] rounded-lg p-4 space-y-4">
          <div
            v-if="hasInitialSearchParams"
            class="text-xs text-[var(--text-secondary)] bg-[var(--bg-secondary)] border border-[var(--border)] rounded px-3 py-2"
          >
            已载入当前搜索条件，可直接创建动态分类。
          </div>

          <div>
            <label class="block text-sm font-medium text-[var(--text-primary)] mb-2">标题关键词</label>
            <input
              v-model="searchParams.query"
              type="text"
              class="w-full px-4 py-3 bg-[var(--bg-secondary)] border border-[var(--border)] rounded-lg text-[var(--text-primary)] placeholder-[var(--text-tertiary)] focus:border-[var(--accent)] focus-visible:ring-2 focus-visible:ring-[var(--accent)] focus:bg-[var(--bg-secondary)] transition-colors"
              placeholder="例如：海贼王"
            />
          </div>

          <div class="grid grid-cols-2 gap-4">
            <div>
              <label class="block text-sm font-medium text-[var(--text-primary)] mb-2">最小页数</label>
              <input
                v-model.number="searchParams.minPages"
                type="number"
                class="w-full px-4 py-3 bg-[var(--bg-secondary)] border border-[var(--border)] rounded-lg text-[var(--text-primary)] placeholder-[var(--text-tertiary)] focus:border-[var(--accent)] focus-visible:ring-2 focus-visible:ring-[var(--accent)] focus:bg-[var(--bg-secondary)] transition-colors"
                placeholder="0"
              />
            </div>
            <div>
              <label class="block text-sm font-medium text-[var(--text-primary)] mb-2">最大页数</label>
              <input
                v-model.number="searchParams.maxPages"
                type="number"
                class="w-full px-4 py-3 bg-[var(--bg-secondary)] border border-[var(--border)] rounded-lg text-[var(--text-primary)] placeholder-[var(--text-tertiary)] focus:border-[var(--accent)] focus-visible:ring-2 focus-visible:ring-[var(--accent)] focus:bg-[var(--bg-secondary)] transition-colors"
                placeholder="999"
              />
            </div>
          </div>

          <div>
            <label class="block text-sm font-medium text-[var(--text-primary)] mb-2">标签（用逗号分隔）</label>
            <input
              v-model="tagsInput"
              type="text"
              class="w-full px-4 py-3 bg-[var(--bg-secondary)] border border-[var(--border)] rounded-lg text-[var(--text-primary)] placeholder-[var(--text-tertiary)] focus:border-[var(--accent)] focus-visible:ring-2 focus-visible:ring-[var(--accent)] focus:bg-[var(--bg-secondary)] transition-colors"
              placeholder="例如：少年漫画,冒险"
            />
          </div>

          <div>
            <label class="block text-sm font-medium text-[var(--text-primary)] mb-2">添加时间</label>
            <div class="grid grid-cols-2 gap-4">
              <input
                v-model="searchParams.createdAfter"
                type="date"
                class="w-full px-4 py-3 bg-[var(--bg-secondary)] border border-[var(--border)] rounded-lg text-[var(--text-primary)] focus:border-[var(--accent)] focus-visible:ring-2 focus-visible:ring-[var(--accent)] focus:bg-[var(--bg-secondary)] transition-colors"
              />
              <input
                v-model="searchParams.createdBefore"
                type="date"
                class="w-full px-4 py-3 bg-[var(--bg-secondary)] border border-[var(--border)] rounded-lg text-[var(--text-primary)] focus:border-[var(--accent)] focus-visible:ring-2 focus-visible:ring-[var(--accent)] focus:bg-[var(--bg-secondary)] transition-colors"
              />
            </div>
          </div>

          <div>
            <label class="block text-sm font-medium text-[var(--text-primary)] mb-2">排序</label>
            <div class="grid grid-cols-2 gap-4">
              <select
                v-model="searchParams.sortBy"
                class="w-full px-4 py-3 bg-[var(--bg-secondary)] border border-[var(--border)] rounded-lg text-[var(--text-primary)] focus:border-[var(--accent)] focus-visible:ring-2 focus-visible:ring-[var(--accent)] focus:bg-[var(--bg-secondary)] transition-colors"
              >
                <option value="createdAt">添加时间</option>
                <option value="title">标题</option>
                <option value="fileSize">文件大小</option>
                <option value="pageCount">页数</option>
                <option value="updatedAt">更新时间</option>
              </select>
              <select
                v-model="searchParams.sortOrder"
                class="w-full px-4 py-3 bg-[var(--bg-secondary)] border border-[var(--border)] rounded-lg text-[var(--text-primary)] focus:border-[var(--accent)] focus-visible:ring-2 focus-visible:ring-[var(--accent)] focus:bg-[var(--bg-secondary)] transition-colors"
              >
                <option value="asc">升序</option>
                <option value="desc">降序</option>
              </select>
            </div>
          </div>
        </div>
      </div>
    </div>

    <template #footer>
      <div class="flex justify-between">
        <!-- 删除按钮（仅编辑时显示） -->
        <button
          v-if="isEditing"
          type="button"
          :disabled="isLoading"
          class="px-6 py-2 bg-[var(--error-ink)]/12 hover:bg-[var(--error-ink)]/20 text-[var(--error-ink)] border border-[var(--error-ink)]/30 rounded-lg transition-colors duration-200 disabled:opacity-50 disabled:cursor-not-allowed flex items-center"
          @click="handleDelete"
        >
          <svg
            class="w-4 h-4 mr-2"
            fill="none"
            stroke="currentColor"
            viewBox="0 0 24 24"
          >
            <path
              stroke-linecap="round"
              stroke-linejoin="round"
              stroke-width="2"
              d="M19 7l-.867 12.142A2 2 0 0116.138 21H7.862a2 2 0 01-1.995-1.858L5 7m5 4v6m4-6v6m1-10V4a1 1 0 00-1-1h-4a1 1 0 00-1 1v3M4 7h16"
            />
          </svg>
          删除
        </button>
        <div v-else />
        <!-- 占位元素 -->

        <div class="flex space-x-3">
          <button
            type="button"
            class="px-6 py-2 text-[var(--text-secondary)] hover:text-[var(--text-primary)] bg-[var(--bg-tertiary)] hover:bg-[var(--bg-tertiary)] rounded-lg transition-colors duration-200"
            @click="$emit('close')"
          >
            取消
          </button>
          <button
            type="button"
            :disabled="isLoading || !form.name?.trim()"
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
            {{
              isLoading
                ? isEditing
                  ? "保存中..."
                  : "创建中..."
                : isEditing
                  ? "保存"
                  : "创建"
            }}
          </button>
        </div>
      </div>
    </template>
  </BaseModal>

  <ConfirmModal
    :show="showDeleteConfirm"
    title="确认删除分类"
    message="确定要删除这个分类吗？此操作不可撤销。"
    type="danger"
    confirm-text="删除"
    :loading="isLoading"
    loading-text="删除中..."
    @close="showDeleteConfirm = false"
    @confirm="confirmDelete"
  />
</template>

<script setup lang="ts">
import { ref, computed, onMounted } from "vue";
import BaseModal from "@/components/base/BaseModal.vue";
import ConfirmModal from "@/components/common/ConfirmModal.vue";
import {
  createCategory,
  createDynamicCategory,
  updateCategory,
  deleteCategory,
} from "@/utils/api";
import type {
  Category,
  DynamicCategory,
  CreateCategoryRequest,
  CreateDynamicCategoryRequest,
  UpdateCategoryRequest,
  SearchParams,
} from "@/types/api";

interface Props {
  category?: Category | DynamicCategory; // 编辑模式时传入
  initialCategoryType?: "static" | "dynamic";
  initialSearchParams?: Partial<SearchParams>;
}

const props = withDefaults(defineProps<Props>(), {
  initialCategoryType: "static",
});

const emit = defineEmits<{
  close: [];
  created: [];
  updated: [];
}>();

const isLoading = ref(false);
const showDeleteConfirm = ref(false);
const isEditing = computed(() => !!props.category);
const categoryType = ref<"static" | "dynamic">(props.initialCategoryType);

const form = ref({
  name: "",
  description: "",
});

const searchParams = ref<SearchParams>({
  query: "",
  minPages: undefined,
  maxPages: undefined,
  tags: [],
  createdAfter: undefined,
  createdBefore: undefined,
  sortBy: "createdAt",
  sortOrder: "asc",
});

const tagsInput = ref("");

const isStatic = computed(() => {
  if (!props.category) return true;
  return "isStatic" in props.category ? props.category.isStatic : false;
});

const hasInitialSearchParams = computed(() => {
  if (!props.initialSearchParams) return false;
  return Object.values(props.initialSearchParams).some((value) => {
    if (Array.isArray(value)) return value.length > 0;
    return value !== undefined && value !== null && value !== "";
  });
});

// 处理标签输入
const processedSearchParams = computed(() => ({
  ...searchParams.value,
  query: searchParams.value.query?.trim() || undefined,
  pageNumb: undefined,
  pageSize: undefined,
  tags: tagsInput.value
    ? tagsInput.value
        .split(",")
        .map((tag) => tag.trim())
        .filter(Boolean)
    : undefined,
  createdAfter: searchParams.value.createdAfter || undefined,
  createdBefore: searchParams.value.createdBefore || undefined,
  sortBy: searchParams.value.sortBy || "createdAt",
  sortOrder: searchParams.value.sortOrder || "asc",
}));

const handleSubmit = async () => {
  if (!form.value.name?.trim()) return;

  isLoading.value = true;
  try {
    if (isEditing.value) {
      // 编辑模式
      const request: UpdateCategoryRequest = {
        name: form.value.name.trim(),
        description: form.value.description?.trim() || undefined,
      };
      await updateCategory(props.category!.id, request);
      emit("updated");
    } else {
      // 创建模式
      if (categoryType.value === "static") {
        const request: CreateCategoryRequest = {
          name: form.value.name.trim(),
          description: form.value.description.trim() || undefined,
        };
        await createCategory(request);
      } else {
        const request: CreateDynamicCategoryRequest = {
          name: form.value.name.trim(),
          description: form.value.description.trim() || undefined,
          searchParams: processedSearchParams.value,
        };
        await createDynamicCategory(request);
      }
      emit("created");
    }
  } catch (error) {
    console.error("Failed to save category:", error);
    // TODO: 显示错误提示
  } finally {
    isLoading.value = false;
  }
};

const handleDelete = async () => {
  if (!props.category) return;
  showDeleteConfirm.value = true;
};

const confirmDelete = async () => {
  if (!props.category) return;

  isLoading.value = true;
  try {
    await deleteCategory(props.category.id);
    showDeleteConfirm.value = false;
    emit("updated");
  } catch (error) {
    console.error("Failed to delete category:", error);
    // TODO: 显示错误提示
  } finally {
    isLoading.value = false;
  }
};

onMounted(() => {
  if (props.category) {
    // 编辑模式：填充现有数据
    form.value.name = props.category.name;
    form.value.description = props.category.description || "";
    return;
  }

  categoryType.value = props.initialCategoryType;
  if (props.initialSearchParams) {
    searchParams.value = {
      ...searchParams.value,
      ...props.initialSearchParams,
      pageNumb: undefined,
      pageSize: undefined,
      sortBy: props.initialSearchParams.sortBy || searchParams.value.sortBy,
      sortOrder: props.initialSearchParams.sortOrder || searchParams.value.sortOrder,
    };
    if (props.initialSearchParams.tags?.length) {
      tagsInput.value = props.initialSearchParams.tags.join(",");
    }
  }
});
</script>

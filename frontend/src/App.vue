<template>
  <div id="app" class="min-h-screen w-full">
    <AppHeader v-if="authStore.isAuthenticated" />

    <main class="w-full">
      <RouterView v-slot="{ Component, route: currentRoute }">
        <KeepAlive :key="authStore.sessionRevision" :include="cachedViewNames">
          <component :is="Component" :key="currentRoute.name" class="w-full"
            @vue:mounted="handleViewEnter($event, currentRoute.name)" />
        </KeepAlive>
      </RouterView>
    </main>
  </div>
</template>

<script setup lang="ts">
import { onMounted, onUnmounted, watch, type VNode } from "vue";
import { getScrollBehavior } from "@/utils/motion";
import { RouterView } from "vue-router";
import { useAuthStore } from "@/stores/auth";
import { useTheme } from "@/composables/useTheme";
import { useTitleDisplayStore } from "@/stores/titleDisplay";
import AppHeader from "@/components/layout/AppHeader.vue";

const authStore = useAuthStore();
const titleDisplayStore = useTitleDisplayStore();
const cachedViewNames = ["LibraryView", "TagsView"];

// Animate a mounted surface, never wrap or delay the reader's fragment roots.
const activeEntrances = new Map<HTMLElement, Animation>();
const handleViewEnter = (vnode: VNode, routeName: unknown) => {
  if (routeName === "reader" || routeName === "version-compare") return;
  const surface = vnode.el;
  if (!(surface instanceof HTMLElement) || typeof surface.animate !== "function") return;
  activeEntrances.get(surface)?.cancel();
  const reduced = getScrollBehavior() === "auto";
  const animation = surface.animate(
    [{ opacity: reduced ? 0.85 : 0.65 }, { opacity: 1 }],
    { duration: reduced ? 80 : 140, easing: "cubic-bezier(0.22, 1, 0.36, 1)" },
  );
  activeEntrances.set(surface, animation);
  void animation.finished.catch(() => {}).then(() => {
    if (activeEntrances.get(surface) === animation) activeEntrances.delete(surface);
  });
};
onUnmounted(() => {
  activeEntrances.forEach((animation) => animation.cancel());
  activeEntrances.clear();
});

// 在根组件初始化主题，保证全局生效
useTheme();

onMounted(() => {
  // 初始化认证状态
  authStore.initAuth();

  if (authStore.isAuthenticated) {
    void titleDisplayStore.load();
  }

});

watch(
  () => authStore.isAuthenticated,
  (authenticated) => {
    if (authenticated) void titleDisplayStore.load(true);
  },
);
</script>

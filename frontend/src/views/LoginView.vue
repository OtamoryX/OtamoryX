<template>
  <div class="min-h-screen w-full flex items-center justify-center bg-[var(--bg-secondary)] py-12 px-4">
    <!-- 登录卡片 -->
    <div class="w-full max-w-sm bg-[var(--bg-card)] border border-[var(--border)] rounded-[14px] shadow-[var(--shadow-card)] p-8">
      <!-- Logo + 标题 -->
      <div class="text-center mb-8">
        <div class="flex justify-center mb-4">
          <img src="/vunori-icon.svg" alt="Vunori" class="w-16 h-16 rounded-xl" onerror="this.style.display='none'" />
        </div>
        <h1 class="text-2xl font-semibold text-[var(--text-primary)] mb-1">Vunori</h1>
        <p class="text-sm text-[var(--text-secondary)]">{{ isInitializing ? "初始化系统" : "登录到漫画图书馆" }}</p>
      </div>

      <!-- 系统状态检查 -->
      <div v-if="systemStatusLoading" class="text-center py-8">
        <div class="inline-flex items-center space-x-3">
          <div class="w-5 h-5 border-2 border-[var(--border)] border-t-[var(--accent)] rounded-full animate-spin" />
          <span class="text-[var(--text-secondary)] text-sm">检查系统状态...</span>
        </div>
      </div>

      <!-- 初始化表单 -->
      <form v-else-if="isInitializing" class="space-y-4" @submit.prevent="handleInitialize">
        <div>
          <label for="init-username" class="block text-sm text-[var(--text-secondary)] mb-1.5">管理员用户名 <span class="text-[var(--error-ink)]">*</span></label>
          <input id="init-username" v-model="initForm.username" type="text" required placeholder="设置用户名" :aria-describedby="error ? 'login-error' : undefined"
            class="w-full px-3 py-2.5 bg-[var(--bg-primary)] border border-[var(--border)] rounded-lg text-[var(--text-primary)] placeholder-[var(--text-tertiary)]
                   focus:border-[var(--accent)] focus-visible:ring-2 focus-visible:ring-[var(--accent)]/35 transition-colors" />
        </div>
        <div>
          <label for="init-email" class="block text-sm text-[var(--text-secondary)] mb-1.5">邮箱 <span class="text-[var(--text-tertiary)] text-xs">（可选）</span></label>
          <input id="init-email" v-model="initForm.email" type="email" placeholder="邮箱地址" :aria-describedby="error ? 'login-error' : undefined"
            class="w-full px-3 py-2.5 bg-[var(--bg-primary)] border border-[var(--border)] rounded-lg text-[var(--text-primary)] placeholder-[var(--text-tertiary)]
                   focus:border-[var(--accent)] focus-visible:ring-2 focus-visible:ring-[var(--accent)]/35 transition-colors" />
        </div>
        <div>
          <label for="init-password" class="block text-sm text-[var(--text-secondary)] mb-1.5">密码 <span class="text-[var(--error-ink)]">*</span></label>
          <input id="init-password" v-model="initForm.password" type="password" required placeholder="设置密码" :aria-describedby="error ? 'login-error' : undefined"
            class="w-full px-3 py-2.5 bg-[var(--bg-primary)] border border-[var(--border)] rounded-lg text-[var(--text-primary)] placeholder-[var(--text-tertiary)]
                   focus:border-[var(--accent)] focus-visible:ring-2 focus-visible:ring-[var(--accent)]/35 transition-colors" />
        </div>

        <button type="submit" :disabled="initLoading" :aria-busy="initLoading || undefined"
          class="w-full mt-2 py-2.5 bg-[var(--accent)] hover:bg-[var(--accent-hover)] text-white font-medium rounded-lg transition-colors disabled:opacity-50">
          {{ initLoading ? "初始化中..." : "初始化系统" }}
        </button>
      </form>

      <!-- 登录表单 -->
      <form v-else class="space-y-4" @submit.prevent="handleLogin">
        <div>
          <label for="login-username" class="block text-sm text-[var(--text-secondary)] mb-1.5">用户名</label>
          <input id="login-username" autocomplete="username" v-model="loginForm.username" type="text" required placeholder="请输入用户名" :aria-describedby="error ? 'login-error' : undefined"
            class="w-full px-3 py-2.5 bg-[var(--bg-primary)] border border-[var(--border)] rounded-lg text-[var(--text-primary)] placeholder-[var(--text-tertiary)]
                   focus:border-[var(--accent)] focus-visible:ring-2 focus-visible:ring-[var(--accent)]/35 transition-colors" />
        </div>
        <div>
          <label for="login-password" class="block text-sm text-[var(--text-secondary)] mb-1.5">密码</label>
          <input id="login-password" autocomplete="current-password" v-model="loginForm.password" type="password" required placeholder="请输入密码" :aria-describedby="error ? 'login-error' : undefined"
            class="w-full px-3 py-2.5 bg-[var(--bg-primary)] border border-[var(--border)] rounded-lg text-[var(--text-primary)] placeholder-[var(--text-tertiary)]
                   focus:border-[var(--accent)] focus-visible:ring-2 focus-visible:ring-[var(--accent)]/35 transition-colors" />
        </div>

        <button type="submit" :disabled="loginLoading" :aria-busy="loginLoading || undefined"
          class="w-full mt-2 py-2.5 bg-[var(--accent)] hover:bg-[var(--accent-hover)] text-white font-medium rounded-lg transition-colors disabled:opacity-50">
          {{ loginLoading ? "登录中..." : "登录" }}
        </button>
      </form>

      <!-- 错误提示 -->
      <div v-if="error" id="login-error" role="alert" class="mt-4 px-3 py-2.5 bg-[var(--error-ink)]/10 border border-[var(--error-ink)]/30 rounded-lg text-[var(--error-ink)] text-sm flex items-center gap-2">
        <svg class="w-4 h-4 shrink-0" fill="none" stroke="currentColor" viewBox="0 0 24 24">
          <path stroke-linecap="round" stroke-linejoin="round" stroke-width="2"
            d="M12 8v4m0 4h.01M21 12a9 9 0 11-18 0 9 9 0 0118 0z" />
        </svg>
        {{ error }}
      </div>
    </div>
  </div>
</template>

<script setup lang="ts">
import { ref, onMounted } from "vue";
import { useRouter } from "vue-router";
import { useAuthStore } from "@/stores/auth";
import { getApiErrorMessage } from "@/utils/error";
import { getSystemStatus, initializeSystem, login } from "@/utils/api";

const router = useRouter();
const authStore = useAuthStore();

const systemStatusLoading = ref(true);
const isInitializing = ref(false);
const initLoading = ref(false);
const loginLoading = ref(false);
const error = ref("");

const initForm = ref({ username: "", email: "", password: "" });
const loginForm = ref({ username: "", password: "" });

const getPostLoginRoute = () => {
  const redirect = router.currentRoute.value.query.redirect;

  // 只允许应用内绝对路径，避免 redirect 参数变成开放重定向入口。
  if (
    typeof redirect === "string" &&
    redirect.startsWith("/") &&
    !redirect.startsWith("//") &&
    !redirect.startsWith("/login")
  ) {
    return redirect;
  }

  return "/library";
};

const checkSystemStatus = async () => {
  try {
    const status = await getSystemStatus();
    isInitializing.value = !status.initialized;
  } catch (err) {
    error.value = "无法连接到服务器";
  } finally {
    systemStatusLoading.value = false;
  }
};

const handleInitialize = async () => {
  if (!initForm.value.username || !initForm.value.password) { error.value = "请填写用户名和密码"; return; }
  initLoading.value = true; error.value = "";
  try {
    const response = await initializeSystem(initForm.value);
    await authStore.login(response.token, response.user);
    await router.replace(getPostLoginRoute());
  } catch (err: any) {
    error.value = getApiErrorMessage(err, "初始化失败");
  } finally {
    initLoading.value = false;
  }
};

const handleLogin = async () => {
  if (!loginForm.value.username || !loginForm.value.password) { error.value = "请填写用户名和密码"; return; }
  loginLoading.value = true; error.value = "";
  try {
    const response = await login(loginForm.value);
    await authStore.login(response.token, response.user);
    await router.replace(getPostLoginRoute());
  } catch (err: any) {
    error.value = getApiErrorMessage(err, "用户名或密码错误");
  } finally {
    loginLoading.value = false;
  }
};

onMounted(() => {
  if (authStore.isAuthenticated) {
    void router.replace(getPostLoginRoute());
    return;
  }
  checkSystemStatus();
});
</script>

// @vitest-environment jsdom

import { flushPromises, mount } from "@vue/test-utils";
import { createPinia, setActivePinia } from "pinia";
import { QueryClient, VueQueryPlugin } from "@tanstack/vue-query";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { createI18n } from "vue-i18n";
import RecommendationInsightsSection from "./RecommendationInsightsSection.vue";
import { useAuthStore } from "@/stores/auth";
import type { PreferenceRule } from "@/types/api";
import enUS from "@/i18n/locales/en-US";
import zhCN from "@/i18n/locales/zh-CN";
import {
  getPreferenceRules,
  getRandomRecommendationMetrics,
  setPreferenceRuleEnabled,
} from "@/utils/api";

vi.mock("@/utils/api", () => ({
  getPreferenceRules: vi.fn(),
  getRandomRecommendationMetrics: vi.fn(),
  setPreferenceRuleEnabled: vi.fn(),
}));

const rule = (
  id: string,
  overrides: Partial<PreferenceRule> = {},
): PreferenceRule => ({
  id,
  userId: "user-1",
  name: "Sample preference",
  ruleVersion: "v1",
  conditions: { feature: "tag:general:sample tag", operator: "eq", value: 1 },
  exceptions: {},
  action: "keep",
  confidenceThreshold: 0.85,
  enabled: true,
  ownerRole: "user",
  falsePositiveCount: 0,
  autoPaused: false,
  source: "learned_cold_start",
  status: "active",
  ...overrides,
});

const mounted: Array<ReturnType<typeof mount>> = [];
const clients: QueryClient[] = [];
async function render(rules: PreferenceRule[], locale = "en-US") {
  vi.mocked(getPreferenceRules).mockResolvedValue(rules);
  const pinia = createPinia();
  setActivePinia(pinia);
  useAuthStore().$patch({
    user: { id: "user-1" } as ReturnType<typeof useAuthStore>["user"],
  });
  const queryClient = new QueryClient({
    defaultOptions: { queries: { retry: false }, mutations: { retry: false } },
  });
  clients.push(queryClient);
  const wrapper = mount(RecommendationInsightsSection, {
    global: {
      plugins: [
        pinia,
        [VueQueryPlugin, { queryClient }],
        createI18n({
          legacy: false,
          locale,
          messages: { "en-US": enUS, "zh-CN": zhCN },
        }),
      ],
      stubs: { GlassCard: { template: "<div><slot /></div>" } },
    },
  });
  mounted.push(wrapper);
  await flushPromises();
  return wrapper;
}

beforeEach(() => {
  vi.resetAllMocks();
  // Metrics are outside this display task; keep that request pending and isolated.
  vi.mocked(getRandomRecommendationMetrics).mockImplementation(
    () => new Promise(() => {}),
  );
  vi.mocked(setPreferenceRuleEnabled).mockResolvedValue(undefined);
});
afterEach(() => {
  mounted.splice(0).forEach((wrapper) => wrapper.unmount());
  clients.splice(0).forEach((client) => client.clear());
});

describe("preference rule identity and lifecycle groups", () => {
  it("shows nonempty groups in lifecycle order with accurate counts, independent of enabled", async () => {
    const wrapper = await render([
      rule("inactive", { status: "inactive" }),
      rule("paused", { status: "paused", enabled: false }),
      rule("observing-disabled", { status: "observing", enabled: false }),
      rule("active"),
      rule("observing-enabled", { status: "observing", enabled: true }),
    ]);
    const groups = wrapper.findAll("[data-rule-status]");
    expect(groups.map((group) => group.attributes("data-rule-status"))).toEqual(
      ["active", "observing", "paused", "inactive"],
    );
    expect(groups.map((group) => group.find("h3").text())).toEqual([
      "Active 1",
      "Observing 2",
      "User-paused 1",
      "Inactive 1",
    ]);
    expect(
      groups.map((group) => group.findAll("[data-preference-rule]").length),
    ).toEqual([1, 2, 1, 1]);
    expect(groups[1]!.findAll("button")).toHaveLength(0);
    expect(groups[3]!.findAll("button")).toHaveLength(0);
  });

  it.each(["en-US", "zh-CN"])(
    "retains namespace and colon names in titles and details (%s)",
    async (locale) => {
      const wrapper = await render(
        [
          rule("general"),
          rule("female", {
            conditions: {
              feature: "tag:female:sample tag",
              operator: "eq",
              value: 1,
            },
          }),
          rule("colon", {
            name: "Learned feature evidence: profile:profile-v1:tag:general:sample:chapter:eq:1",
            conditions: {
              feature: "tag:general:sample:chapter",
              operator: "eq",
              value: 1,
            },
          }),
        ],
        locale,
      );
      const rows = wrapper.findAll("[data-preference-rule]");
      for (const [index, label] of [
        "general · sample tag",
        "female · sample tag",
        "general · sample:chapter",
      ].entries()) {
        expect(rows[index]!.find("span").text()).toContain(label);
        expect(rows[index]!.find("p").text()).toContain(label);
      }
      expect(wrapper.findAll("[data-rule-status]")).toHaveLength(1);
    },
  );

  it("keeps system, auto-paused and other-user rules read-only", async () => {
    const wrapper = await render([
      rule("system", { ownerRole: "system" }),
      rule("auto", { status: "inactive", autoPaused: true, enabled: false }),
      rule("other", { userId: "user-2" }),
      rule("manual", { source: "manual" }),
    ]);
    expect(wrapper.findAll("[data-preference-rule] button")).toHaveLength(1);
    expect(wrapper.text()).toContain("Auto-paused after corrections");
    expect(wrapper.find("[data-rule-status='inactive']").text()).not.toContain(
      "User-paused",
    );
  });

  it("uses eligible/manual controls and shows pending and failure feedback", async () => {
    let rejectMutation!: (error: Error) => void;
    vi.mocked(setPreferenceRuleEnabled).mockImplementation(
      () =>
        new Promise((_, reject) => {
          rejectMutation = reject;
        }),
    );
    const wrapper = await render([
      rule("eligible-paused", { enabled: false, status: "paused" }),
    ]);
    const button = wrapper.find("[data-preference-rule] button");
    expect(button.attributes("aria-label")).toContain("Enable this rule:");
    await button.trigger("click");
    await flushPromises();
    expect(setPreferenceRuleEnabled).toHaveBeenCalledWith(
      "eligible-paused",
      true,
    );
    expect(button.attributes("disabled")).toBeDefined();
    expect(button.attributes("aria-busy")).toBe("true");
    expect(wrapper.find("[role='status']").text()).toBe("Updating rule…");
    rejectMutation(new Error("sample failure"));
    await flushPromises();
    expect(wrapper.find("[role='alert']").text()).toContain(
      "Could not update the rule",
    );
    expect(button.attributes("disabled")).toBeUndefined();
  });

  it("preserves empty, fetch error and reload behavior", async () => {
    const wrapper = await render([]);
    expect(wrapper.findAll("[data-rule-status]")).toHaveLength(0);
    expect(wrapper.text()).toContain(enUS.recommendationInsights.empty.rules);
    vi.mocked(getPreferenceRules).mockRejectedValue(
      new Error("sample fetch failure"),
    );
    await wrapper
      .find("button[aria-label='Reload preference rules']")
      .trigger("click");
    await flushPromises();
    expect(wrapper.text()).toContain(enUS.recommendationInsights.error.rules);
  });
});

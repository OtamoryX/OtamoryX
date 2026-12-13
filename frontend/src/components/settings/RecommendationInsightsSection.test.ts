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
  impact: "formal",
  effectiveAction: "keep",
  impactReason: "qualified_evidence",
  softLift: null,
  ...overrides,
});

const mounted: Array<ReturnType<typeof mount>> = [];
const clients: QueryClient[] = [];
async function render(
  rules: PreferenceRule[],
  locale = "en-US",
  loading = false,
) {
  if (loading)
    vi.mocked(getPreferenceRules).mockImplementation(
      () => new Promise(() => {}),
    );
  else vi.mocked(getPreferenceRules).mockResolvedValue(rules);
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

describe("preference rule identity and current impact groups", () => {
  it("groups by actual impact, shows counts and collapses unused preferences by default", async () => {
    const wrapper = await render([
      rule("unused", {
        status: "observing",
        impact: "none",
        effectiveAction: null,
        impactReason: "insufficient_evidence",
      }),
      rule("paused", {
        status: "paused",
        enabled: false,
        impact: "paused",
        effectiveAction: null,
        impactReason: "user_paused",
      }),
      rule("soft-disabled", {
        status: "observing",
        enabled: false,
        impact: "soft",
        softLift: 0.1,
        impactReason: "limited_evidence",
      }),
      rule("formal"),
      rule("soft-enabled", {
        status: "observing",
        impact: "soft",
        softLift: 0.1,
        impactReason: "limited_evidence",
      }),
    ]);
    const groups = wrapper.findAll("[data-rule-impact]");
    expect(groups.map((group) => group.attributes("data-rule-impact"))).toEqual(
      ["formal", "soft", "paused", "none"],
    );
    expect(groups.map((group) => group.find("h3, summary").text())).toEqual([
      "Influencing recommendations 1",
      "Small recommendation adjustments 2",
      "Paused 1",
      "Not participating now 1",
    ]);
    expect(
      groups.map((group) => group.findAll("[data-preference-rule]").length),
    ).toEqual([1, 2, 1, 1]);
    expect(groups[1]!.findAll("button")).toHaveLength(0);
    expect(groups[3]!.findAll("button")).toHaveLength(0);
    const disclosure = wrapper.find("details");
    expect((disclosure.element as HTMLDetailsElement).open).toBe(false);
    // jsdom does not implement summary's default action, so exercise native open state.
    (disclosure.element as HTMLDetailsElement).open = true;
    await disclosure.trigger("toggle");
    expect((disclosure.element as HTMLDetailsElement).open).toBe(true);
    expect(disclosure.text()).toContain(
      "other preferences may still affect recommendations",
    );
  });

  it("does not imply that manual paused rules reactivate through learning", async () => {
    const wrapper = await render([rule("manual-paused", {
      source: "manual", enabled: false, status: "paused", impact: "paused",
      effectiveAction: null, impactReason: "user_paused",
    })]);
    expect(wrapper.text()).not.toContain("automatic reactivation");
    expect(wrapper.text()).toContain("This rule is currently disabled");
  });

  it("shows related-tag participation without claiming a direct preference", async () => {
    const wrapper = await render([rule("related", {
      status: "observing", impact: "related", effectiveAction: null,
      impactReason: "related_seed", enabled: false,
    })]);
    const group = wrapper.get('[data-rule-impact="related"]');
    expect(group.find("h3").text()).toBe("Used for related recommendations 1");
    expect(group.text()).toContain("not a direct like or dislike judgment");
    expect(group.findAll("button")).toHaveLength(0);
    expect(group.text()).not.toContain("Recommend more");
    expect(group.text()).not.toContain("Confidence threshold");
  });

  it.each(["en-US", "zh-CN"])(
    "never shows historical learned action or confidence for unused rows (%s)",
    async (locale) => {
      const wrapper = await render(
        [
          rule("unused", {
            status: "observing",
            impact: "none",
            effectiveAction: null,
            impactReason: "insufficient_evidence",
            action: "auto_delete",
            confidenceThreshold: 0.99,
          }),
          rule("soft", {
            status: "observing",
            impact: "soft",
            effectiveAction: "downrank",
            impactReason: "limited_evidence",
            action: "keep",
            confidenceThreshold: 1,
            softLift: -0.12,
          }),
        ],
        locale,
      );
      const unused = wrapper.find(
        "[data-rule-impact='none'] [data-preference-rule]",
      );
      const soft = wrapper.find(
        "[data-rule-impact='soft'] [data-preference-rule]",
      );
      const messages =
        locale === "zh-CN"
          ? zhCN.recommendationInsights
          : enUS.recommendationInsights;
      expect(unused.text()).not.toContain(messages.actions.autoDelete);
      expect(unused.text()).not.toContain("99%");
      expect(soft.text()).toContain(messages.actions.downrank);
      expect(soft.text()).not.toContain(messages.actions.keep);
      expect(soft.text()).not.toContain("100%");
    },
  );

  it.each(["en-US", "zh-CN"])(
    "retains namespace and colon names once without duplicate conditions (%s)",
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
        expect(rows[index]!.find("p").text()).not.toContain(label);
      }
      expect(wrapper.findAll("[data-rule-impact]")).toHaveLength(1);
    },
  );

  it("keeps system, auto-paused and other-user rules read-only", async () => {
    const wrapper = await render([
      rule("system", { ownerRole: "system" }),
      rule("auto", {
        status: "inactive",
        impact: "paused",
        effectiveAction: null,
        impactReason: "auto_paused",
        autoPaused: true,
        enabled: false,
      }),
      rule("other", { userId: "user-2" }),
      rule("manual", {
        source: "manual",
        impactReason: "manual_rule",
        confidenceThreshold: 0.85,
      }),
    ]);
    expect(wrapper.findAll("[data-preference-rule] button")).toHaveLength(1);
    expect(wrapper.text()).toContain(
      "This rule was paused after correction feedback.",
    );
    expect(wrapper.text()).toContain("Confidence threshold 85%");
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
      rule("eligible-paused", {
        enabled: false,
        status: "paused",
        impact: "paused",
        effectiveAction: null,
        impactReason: "user_paused",
      }),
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

  it("keeps loading preferences distinct from an empty result", async () => {
    const wrapper = await render([], "en-US", true);
    expect(wrapper.findAll("[data-rule-impact]")).toHaveLength(0);
    expect(wrapper.text()).not.toContain(
      enUS.recommendationInsights.empty.rules,
    );
    expect(wrapper.find(".animate-pulse").exists()).toBe(true);
  });

  it("preserves empty, fetch error and reload behavior", async () => {
    const wrapper = await render([]);
    expect(wrapper.findAll("[data-rule-impact]")).toHaveLength(0);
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

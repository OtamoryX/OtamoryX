// @vitest-environment jsdom
import { flushPromises, mount } from '@vue/test-utils';
import { defineComponent, h, KeepAlive, ref } from 'vue';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import ArchiveTagOverflow from './ArchiveTagOverflow.vue';

const tags = Array.from({ length: 5 }, (_, index) => ({ id: `sample-${index}`, namespace: 'genre', name: `标签${index}` }));
let wrapper: ReturnType<typeof mount> | undefined;
const trigger = () => wrapper!.get('.archive-tag-overflow-trigger');
const panel = () => document.querySelector<HTMLElement>('.archive-tag-popover');
const render = () => { wrapper = mount(ArchiveTagOverflow, { props: { tags }, attachTo: document.body }); return wrapper; };
const rect = (left: number, top: number, width: number, height: number) => ({ left, top, width, height, right: left + width, bottom: top + height, x: left, y: top, toJSON: () => ({}) });

beforeEach(() => {
  vi.spyOn(HTMLElement.prototype, 'getBoundingClientRect').mockImplementation(function (this: HTMLElement) {
    return this.classList.contains('archive-tag-popover') ? rect(0, 0, 300, 120) : rect(960, 720, 40, 24);
  });
});
afterEach(() => { wrapper?.unmount(); wrapper = undefined; vi.restoreAllMocks(); vi.unstubAllGlobals(); vi.useRealTimers(); });

describe('archive remaining tag popover', () => {
  it('opens on desktop hover and stays hoverable across the gap', async () => {
    vi.useFakeTimers();
    render();
    await trigger().trigger('pointerenter', { pointerType: 'mouse' });
    await flushPromises();
    expect(panel()).not.toBeNull();
    await trigger().trigger('pointerleave');
    panel()!.dispatchEvent(new Event('pointerenter'));
    vi.advanceTimersByTime(200);
    expect(panel()).not.toBeNull();
    panel()!.dispatchEvent(new Event('pointerleave'));
    vi.advanceTimersByTime(200);
    await flushPromises();
    expect(panel()).toBeNull();
  });

  it('exposes expanded state and the actual remaining tags, with keyboard navigation and Escape restoration', async () => {
    render();
    (trigger().element as HTMLButtonElement).focus();
    await flushPromises();
    expect(trigger().attributes('aria-expanded')).toBe('true');
    expect(trigger().attributes('aria-controls')).toBe(panel()!.id);
    expect(Array.from(panel()!.querySelectorAll('button')).map(button => button.textContent)).toEqual(tags.map(tag => `题材:${tag.name}`));
    await trigger().trigger('keydown', { key: 'Tab' });
    expect(document.activeElement).toBe(panel()!.querySelector('button'));
    document.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true }));
    await flushPromises();
    expect(panel()).toBeNull();
    expect(document.activeElement).toBe(trigger().element);
    expect(trigger().attributes('aria-expanded')).toBe('false');
  });

  it('toggles with touch/click, closes outside, and does not bubble clicks or long-press touch to the card', async () => {
    render();
    const bubbled = vi.fn();
    wrapper!.element.parentElement!.addEventListener('click', bubbled);
    const touch = vi.fn();
    wrapper!.element.parentElement!.addEventListener('touchstart', touch);
    await trigger().trigger('touchstart', { touches: [{ clientX: 10, clientY: 10 }] });
    await trigger().trigger('click');
    await flushPromises();
    expect(panel()).not.toBeNull();
    expect(bubbled).not.toHaveBeenCalled();
    expect(touch).not.toHaveBeenCalled();
    await trigger().trigger('click');
    expect(panel()).toBeNull();
    await trigger().trigger('click');
    await flushPromises();
    document.body.dispatchEvent(new Event('pointerdown', { bubbles: true }));
    await flushPromises();
    expect(panel()).toBeNull();
  });

  it('filters by an overflow tag without opening the card', async () => {
    render();
    await trigger().trigger('click');
    await flushPromises();
    panel()!.querySelector<HTMLButtonElement>('button')!.click();
    await flushPromises();
    expect(wrapper!.emitted('tag-click')?.[0]).toEqual([tags[0]]);
    expect(panel()).toBeNull();
  });

  it('teleports out of clipping containers and flips/clamps at viewport edges', async () => {
    render();
    await trigger().trigger('click');
    await flushPromises();
    expect(panel()!.parentElement).toBe(document.body);
    expect(Number.parseFloat(panel()!.style.left)).toBeLessThanOrEqual(window.innerWidth - 300 - 8);
    expect(Number.parseFloat(panel()!.style.top)).toBeLessThan(720);
    expect(panel()!.style.maxHeight).toBe('320px');
  });

  it('closes teleported content and cancels positioning on KeepAlive deactivation, then reopens cleanly', async () => {
    const shown = ref(true);
    const cancelFrame = vi.fn();
    vi.stubGlobal('requestAnimationFrame', vi.fn(() => 7));
    vi.stubGlobal('cancelAnimationFrame', cancelFrame);
    const removeListener = vi.spyOn(document, 'removeEventListener');
    const host = defineComponent({ setup: () => () => h(KeepAlive, null, { default: () => shown.value ? h(ArchiveTagOverflow, { tags }) : null }) });
    wrapper = mount(host, { attachTo: document.body });
    await trigger().trigger('click');
    await flushPromises();
    expect(panel()).not.toBeNull();
    window.dispatchEvent(new Event('scroll'));
    shown.value = false;
    await flushPromises();
    expect(panel()).toBeNull();
    expect(cancelFrame).toHaveBeenCalledWith(7);
    expect(removeListener).toHaveBeenCalledWith('pointerdown', expect.any(Function), true);
    expect(removeListener).toHaveBeenCalledWith('keydown', expect.any(Function), true);
    shown.value = true;
    await flushPromises();
    expect(trigger().attributes('aria-expanded')).toBe('false');
    await trigger().trigger('click');
    await flushPromises();
    expect(panel()).not.toBeNull();
  });

  it.each([
    { anchorTop: 180, expectedTop: 210, expectedMax: 182 },
    { anchorTop: 200, expectedTop: 8, expectedMax: 186 },
  ])('uses the larger available side in a 400px viewport without covering an anchor at $anchorTop', async ({ anchorTop, expectedTop, expectedMax }) => {
    vi.stubGlobal('innerHeight', 400);
    vi.spyOn(HTMLElement.prototype, 'getBoundingClientRect').mockImplementation(function (this: HTMLElement) {
      return this.classList.contains('archive-tag-popover') ? rect(0, 0, 320, 320) : rect(20, anchorTop, 40, 24);
    });
    render();
    await trigger().trigger('click');
    await flushPromises();
    expect(panel()!.style.top).toBe(`${expectedTop}px`);
    expect(panel()!.style.maxHeight).toBe(`${expectedMax}px`);
    const panelTop = Number.parseFloat(panel()!.style.top);
    const panelBottom = panelTop + Number.parseFloat(panel()!.style.maxHeight);
    expect(panelTop >= anchorTop + 24 || panelBottom <= anchorTop).toBe(true);
    expect(panelTop).toBeGreaterThanOrEqual(8);
    expect(panelBottom).toBeLessThanOrEqual(392);
  });

  it('keeps only one popover open when another card is hovered after pinning the first', async () => {
    const host = defineComponent({ setup: () => () => h('div', [h(ArchiveTagOverflow, { tags }), h(ArchiveTagOverflow, { tags })]) });
    wrapper = mount(host, { attachTo: document.body });
    const triggers = wrapper.findAll('.archive-tag-overflow-trigger');
    await triggers[0]!.trigger('click');
    await flushPromises();
    expect(triggers[0]!.attributes('aria-expanded')).toBe('true');
    await triggers[1]!.trigger('pointerenter', { pointerType: 'mouse' });
    await flushPromises();
    expect(document.querySelectorAll('.archive-tag-popover')).toHaveLength(1);
    expect(triggers[0]!.attributes('aria-expanded')).toBe('false');
    expect(triggers[1]!.attributes('aria-expanded')).toBe('true');
    await triggers[1]!.trigger('pointerleave');
    document.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true }));
    await flushPromises();
    await triggers[0]!.trigger('click');
    await flushPromises();
    expect(document.querySelectorAll('.archive-tag-popover')).toHaveLength(1);
    expect(triggers[0]!.attributes('aria-expanded')).toBe('true');
  });

  it('follows nested scrolls and closes when its anchor leaves the viewport; internal scrolling keeps it open', async () => {
    let frame: FrameRequestCallback | undefined;
    vi.stubGlobal('requestAnimationFrame', (callback: FrameRequestCallback) => { frame = callback; return 1; });
    vi.stubGlobal('cancelAnimationFrame', vi.fn());
    render();
    await trigger().trigger('click');
    await flushPromises();
    panel()!.dispatchEvent(new Event('scroll'));
    expect(frame).toBeUndefined();
    vi.spyOn(trigger().element, 'getBoundingClientRect').mockReturnValue(rect(20, -200, 40, 24));
    window.dispatchEvent(new Event('scroll'));
    frame!(0);
    await flushPromises();
    expect(panel()).toBeNull();
    vi.unstubAllGlobals();
  });
});

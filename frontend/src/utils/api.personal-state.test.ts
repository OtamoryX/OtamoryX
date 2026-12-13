// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { setArchiveLike } from './api';

const transport = vi.hoisted(() => ({ adapter: vi.fn() }));
vi.mock('axios', async (importOriginal) => {
  const actual = await importOriginal<typeof import('axios')>();
  return { ...actual, default: { ...actual.default, create: (config: object) => actual.default.create({ ...config, adapter: transport.adapter }) } };
});
let key: string | null;
beforeEach(() => {
  key = 'sample-account-a';
  vi.stubGlobal('localStorage', { getItem: () => key, removeItem: () => { key = null; } });
  transport.adapter.mockImplementation(async (config) => ({ data: { liked: true, version: 1 }, status: 200, statusText: 'OK', config, headers: {} }));
});
afterEach(() => { vi.clearAllMocks(); vi.unstubAllGlobals(); });

describe('like request account identity', () => {
  it('captures the initiating account synchronously instead of reading the switched account', async () => {
    const operation = setArchiveLike('sample-journal', true);
    key = 'sample-account-b';
    await operation;
    expect(transport.adapter).toHaveBeenCalledTimes(1);
    expect(transport.adapter.mock.calls[0]![0].headers.Authorization).toBe('Bearer sample-account-a');
  });

  it('does not log out the new account after a late unauthorized response for the old token', async () => {
    let fail!: (error: unknown) => void;
    transport.adapter.mockImplementation((config) => new Promise((_resolve, reject) => { fail = (error) => reject({ ...error as object, config }); }));
    const operation = setArchiveLike('sample-journal', true);
    key = 'sample-account-b';
    fail({ response: { status: 401 } });
    await expect(operation).rejects.toMatchObject({ response: { status: 401 } });
    expect(key).toBe('sample-account-b');
  });
});

import { afterEach, describe, expect, it, vi } from 'vitest';
import { CONTRACT_VERSION } from './bindings.ts';
import { copyLater, diagnosticsText } from './diagnostics.ts';
import { appInfo } from './testing.ts';

describe('diagnosticsText', () => {
  it('lists versions, the route and the error', () => {
    const text = diagnosticsText({ info: appInfo(), route: '/library', error: new Error('kaput') });
    expect(text).toContain('version: 0.1.0');
    expect(text).toContain(`contract: ${CONTRACT_VERSION}`);
    expect(text).toContain('route: /library');
    expect(text).toContain('error: Error: kaput');
  });

  it('works without app info and with an IPC error', () => {
    const text = diagnosticsText({
      info: null,
      route: '/x',
      ipcError: { kind: 'network', message: 'offline', detail: 'dns', space: null, notImplemented: false }
    });
    expect(text).toContain('the core did not answer');
    expect(text).toContain('kind: network');
    expect(text).toContain('detail: dns');
  });
});

describe('copyLater', () => {
  afterEach(() => vi.unstubAllGlobals());

  it('claims the pasteboard before the text arrives (WebKit keeps the click only that long)', async () => {
    const write = vi.fn((_items: unknown[]) => Promise.resolve());
    class Item {
      items: Record<string, Promise<Blob>>;
      constructor(items: Record<string, Promise<Blob>>) {
        this.items = items;
      }
    }
    vi.stubGlobal('ClipboardItem', Item);
    vi.stubGlobal('navigator', { ...navigator, clipboard: { write, writeText: vi.fn() } });
    let arrive: (t: string) => void = () => {};
    const text = new Promise<string>((r) => (arrive = r));
    const done = copyLater(text);
    expect(write).toHaveBeenCalledTimes(1);
    arrive('route: /library\ndetail: ~/Games');
    expect(await done).toBe(true);
    const item = (write.mock.calls[0]?.[0] as Item[] | undefined)?.[0];
    const blob = await item?.items['text/plain'];
    expect(await blob?.text()).toBe('route: /library\ndetail: ~/Games');
  });

  it('falls back to writeText with the awaited text when the ClipboardItem write is refused', async () => {
    const writeText = vi.fn(() => Promise.resolve());
    vi.stubGlobal('ClipboardItem', class {});
    vi.stubGlobal('navigator', { ...navigator, clipboard: { write: () => Promise.reject(new Error('NotAllowed')), writeText } });
    expect(await copyLater(Promise.resolve('hello'))).toBe(true);
    expect(writeText).toHaveBeenCalledWith('hello');
  });

  it('falls back to writeText when ClipboardItem is missing', async () => {
    const writeText = vi.fn(() => Promise.resolve());
    vi.stubGlobal('ClipboardItem', undefined);
    vi.stubGlobal('navigator', { ...navigator, clipboard: { writeText } });
    expect(await copyLater(Promise.resolve('hello'))).toBe(true);
    expect(writeText).toHaveBeenCalledWith('hello');
  });
});

// The catalog covers every ErrorKind and NoticeCode the core can send (read from the generated
// bindings, so a new kind in Rust fails here even before svelte-check runs).
import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { describe, expect, it } from 'vitest';
import en from './strings/en.json';
import { ERROR_KINDS, NOTICE_CODES, copyForError, errorNext, noticeNext } from './strings/index.ts';

function unionMembers(name: string): string[] {
  const ts = readFileSync(resolve(process.cwd(), 'src/lib/bindings.ts'), 'utf8').replace(/\/\*\*[\s\S]*?\*\//g, '');
  const start = ts.indexOf(`export type ${name} =`);
  expect(start, `${name} in bindings.ts`).toBeGreaterThanOrEqual(0);
  const decl = ts.slice(start, ts.indexOf(';', start));
  return [...decl.matchAll(/"([A-Za-z]+)"/g)].map((m) => m[1] as string);
}

describe('string catalog', () => {
  it('has copy and a next action for every ErrorKind', () => {
    const kinds = unionMembers('ErrorKind');
    expect(kinds).toHaveLength(11);
    expect(Object.keys(en.error).sort()).toEqual([...kinds].sort());
    expect([...ERROR_KINDS].sort()).toEqual([...kinds].sort());
    for (const k of kinds) {
      const c = (en.error as Record<string, { title: string; body: string; action: string }>)[k];
      expect(c?.title && c.body && c.action, k).toBeTruthy();
      expect(errorNext[k as keyof typeof errorNext], k).toBeTruthy();
    }
  });

  it('has copy and a next action for every NoticeCode', () => {
    const codes = unionMembers('NoticeCode');
    expect(codes).toHaveLength(14);
    expect(Object.keys(en.notice).sort()).toEqual([...codes].sort());
    expect([...NOTICE_CODES].sort()).toEqual([...codes].sort());
    for (const c of codes) {
      const copy = (en.notice as Record<string, { title: string; body: string; action: string }>)[c];
      expect(copy?.title && copy.body && copy.action, c).toBeTruthy();
      expect(noticeNext[c as keyof typeof noticeNext], c).toBeTruthy();
    }
  });

  it('uses no Wine vocabulary on primary surfaces (ARCHITECTURE §16.1)', () => {
    const text = JSON.stringify(en).toLowerCase();
    for (const word of ['prefix', 'wineserver', 'dll override', 'wine ']) expect(text).not.toContain(word);
  });

  it('names the app jmac, in lower case, and never by its old name (WP-4.5.10)', () => {
    expect(en.app.name).toBe('jmac');
    const text = JSON.stringify(en);
    expect(text.toLowerCase()).not.toContain('wintomac');
    expect(text).not.toMatch(/\bJmac\b|\bJMAC\b/);
    expect(en.recovery.terminal.title).toBe('Use jmac in Terminal');
  });

  it('shows "Coming soon" for a stubbed command', () => {
    const stub = { kind: 'unsupported' as const, message: 'x', detail: null, space: null, notImplemented: true };
    expect(copyForError(stub).title).toBe(en.notImplemented.title);
    expect(copyForError({ ...stub, notImplemented: false }).title).toBe(en.error.unsupported.title);
  });
});

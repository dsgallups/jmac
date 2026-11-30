import { randomFillSync } from 'node:crypto';

// jsdom lacks crypto.getRandomValues on some versions; Tauri's IPC mocks need it.
if (!globalThis.crypto?.getRandomValues) {
  Object.defineProperty(globalThis, 'crypto', {
    value: { getRandomValues: (b: Uint32Array) => randomFillSync(b) }
  });
}

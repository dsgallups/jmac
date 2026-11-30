import { afterEach, expect, it } from 'vitest';
import { render, screen } from '@testing-library/svelte';
import { clearMocks, mockIPC } from '@tauri-apps/api/mocks';
import Page from './+page.svelte';

afterEach(() => clearMocks());

it('renders versions from the typed app_info command', async () => {
  mockIPC((cmd) => {
    if (cmd === 'app_info') return { appVersion: '0.0.0', coreVersion: '0.0.0', tauriVersion: '2.12.5' };
  });
  render(Page);
  expect(await screen.findByTestId('info')).toHaveProperty('textContent', 'app 0.0.0 · core 0.0.0 · tauri 2.12.5');
});

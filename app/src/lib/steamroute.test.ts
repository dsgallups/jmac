// The game page's learned-route line (kickoff §11a decision 3, Core's M4 follow-up): the loop's
// `RerouteToSteam` records the route to the Steam prefix and does not relaunch, so GameFacts says
// "The next Play goes through Steam." beside the last-session line while the core reports a
// recorded route (`GameDetail.steamRoute`, absent while false), and nothing otherwise.
import { afterEach, describe, expect, it } from 'vitest';
import { cleanup, render, screen } from '@testing-library/svelte';
import type { GameDetail, LastSession } from './bindings.ts';
import GameFacts from './components/GameFacts.svelte';
import en from './strings/en.json';
import { game } from './testing.ts';

const needsSteam: LastSession = { outcome: { kind: 'steamNotReady' }, renderer: null, p50Milli: null, p99Milli: null };

function detail(over: Partial<GameDetail> = {}): GameDetail {
  return {
    summary: game('steam:967460', 'Red Eclipse 2'),
    builds: [{ platform: 'windows', arches: ['x86_64'], drm: { kind: 'none' } }],
    scan: null,
    prefix: 'steam-local-67e29fb3',
    chain: ['winemetalgl-3.9.0'],
    gameMode: null,
    cloud: null,
    steamLaunch: null,
    flags: [],
    lastSession: needsSteam,
    installDir: null,
    ...over
  };
}

afterEach(cleanup);

describe('GameFacts: the learned route to Steam', () => {
  it('says that the next Play goes through Steam, after the last session', () => {
    render(GameFacts, { props: { detail: detail({ steamRoute: true }) } });
    const last = screen.getByTestId('last-session');
    const route = screen.getByTestId('steam-route');
    expect(last.textContent).toBe('Last time it needed Steam.');
    expect(route.textContent).toBe('The next Play goes through Steam.');
    expect(route.textContent).toBe(en.game.steamRoute);
    expect(last.compareDocumentPosition(route) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
  });

  it('shows it without a last session too', () => {
    render(GameFacts, { props: { detail: detail({ steamRoute: true, lastSession: null }) } });
    expect(screen.queryByTestId('last-session')).toBeNull();
    expect(screen.getByTestId('steam-route').textContent).toBe(en.game.steamRoute);
  });

  it('says nothing about a route that is not recorded', () => {
    for (const over of [{}, { steamRoute: false }] satisfies Partial<GameDetail>[]) {
      render(GameFacts, { props: { detail: detail(over) } });
      expect(screen.getByTestId('last-session').textContent).toBe('Last time it needed Steam.');
      expect(screen.queryByTestId('steam-route')).toBeNull();
      cleanup();
    }
  });
});

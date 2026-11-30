<!-- Self-test page (not linked from the app): what FakeCore's script cannot produce, rendered with
     sample data so the `ui-slice` suite checks it inside the real WKWebView: a game that needs a
     redistributable jmac cannot install ("Needs: <redist>"), every Cloud note, an anti-cheat and
     a launcher line, the update notice, and every job failure path of /downloads with its one
     action (contract-changes CCR-3.5-5 asks for FakeCore scenarios instead). -->
<script lang="ts">
  import type { CloudPolicy, CoreError, GameDetail, JobId, ReleaseInfo } from '#lib/bindings.ts';
  import { jobFailurePath } from '#lib/downloads.ts';
  import type { JobUi } from '#lib/reduce.ts';
  import FailurePanel from '#lib/components/FailurePanel.svelte';
  import GameFacts from '#lib/components/GameFacts.svelte';
  import JobRow from '#lib/components/JobRow.svelte';
  import UpdateNotice from '#lib/components/UpdateNotice.svelte';

  const CLOUDS: CloudPolicy[] = ['via-api', 'via-applaunch', 'not-synced'];

  function detail(id: string, cloud: CloudPolicy, flags: string[]): GameDetail {
    return {
      summary: {
        id,
        title: `Sample ${cloud}`,
        state: 'installed',
        rating: 'gold',
        renderer: 'dxmt-0.80',
        needsSteamClient: cloud !== 'not-synced',
        macNative: false,
        linuxOnly: false
      },
      builds: [],
      scan: {
        game: id,
        api: 'd3d11',
        bitness: 'x64',
        engine: 'unity',
        drm: { kind: 'steamworks' },
        anticheat: cloud === 'via-api' ? 'eac' : null,
        launcher: null,
        redists: ['vcredist-2015-x64', 'directx-jun2010'],
        manifestOnly: false
      },
      prefix: 'g-sample-67e29fb3',
      chain: ['dxmt-0.80', 'dxvk-macos-1.10.3-20230507'],
      gameMode: 'on',
      cloud,
      steamLaunch: cloud === 'via-applaunch' ? 'applaunch' : 'direct',
      flags,
      lastSession: { outcome: { kind: 'cleanExit', code: 0 }, renderer: 'dxmt-0.80', p50Milli: 8330, p99Milli: 16_670 },
      installDir: null
    };
  }

  const samples: GameDetail[] = [
    detail('steam:9000001', 'via-api', ['needs-redist:XNA Framework 3.1', 'needs-redist:OpenAL']),
    detail('steam:9000002', 'via-applaunch', ['needs-launcher:ea-app', 'cutscenes-mf-missing']),
    detail('steam:9000003', 'not-synced', [])
  ];

  const release: ReleaseInfo = {
    version: '0.2.0',
    channel: 'stable',
    url: 'https://example.invalid/releases/0.2.0',
    notes: 'Sample notes.\nA second line.',
    published: '2026-11-20'
  };
  let opened = $state(0);

  function err(kind: CoreError['kind'], message: string, space: CoreError['space'] = null): CoreError {
    return { kind, message, detail: null, space };
  }
  function job(id: JobId, status: JobUi['status'], error: CoreError | null): JobUi {
    return {
      id,
      kind: 'steamInstall',
      game: null,
      label: `Installing Sample ${id}`,
      title: `Installing Sample ${id}`,
      status,
      step: 2,
      of: 3,
      stepLabel: 'download',
      stepTitle: 'Downloading',
      done: 40,
      total: 100,
      unit: 'items',
      phase: 'download',
      error,
      retryable: status === 'interrupted',
      elapsedMs: null,
      held: false
    };
  }
  const jobs: JobUi[] = [
    job(901, 'interrupted', err('noSpace', 'The disk is full', { required: 5_490_000_000, available: 1_200_000_000 })),
    job(902, 'interrupted', err('network', 'The connection dropped')),
    job(903, 'failed', err('network', 'No route to host')),
    job(904, 'failed', err('integrity', 'sha256 mismatch on every mirror')),
    job(905, 'interrupted', null)
  ];
  /** Job 903 is one this window could start again (its origin is known). */
  const paths = jobs.map((j) => ({ job: j, path: jobFailurePath(j, (id) => id === 903) }));
  let clicked = $state<string[]>([]);
</script>

<section class="page" data-testid="page-selftest-samples">
  {#each samples as d (d.summary.id)}
    <div class="card" data-testid="sample-game" data-cloud={d.cloud}>
      <GameFacts detail={d} />
    </div>
  {/each}
  <UpdateNotice {release} onopen={() => (opened += 1)} onlater={() => undefined} />
  <p data-testid="sample-opened">{opened}</p>
  <ul class="list">
    {#each paths as { job: j, path: p } (j.id)}
      <JobRow job={j} showError={!p} />
      {#if p}
        <li data-testid="job-failure" data-job={j.id} data-action={p.action}>
          <FailurePanel failure={p.failure} copy={p.copy} onaction={() => (clicked = [...clicked, `${j.id}:${p.action}`])} />
        </li>
      {/if}
    {/each}
  </ul>
  <p data-testid="samples-clicked">{clicked.join(',')}</p>
</section>

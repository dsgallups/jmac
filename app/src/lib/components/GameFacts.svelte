<!-- What `/game/[id]` says about a game besides Play (ARCHITECTURE §16.2): the renderer and Game
     Mode chips (on every edge: on, paused, ready), the Cloud note (§12.3), "Needs: <redist>" (§12.2
     step 6), what installs with it, the learned winner (§10.5), how it plays (our rating and its
     staleness, ProtonDB's summary, which jmac never applies, anti-cheat support, "Needs
     <launcher>", the known-issue flags with their severity, imported draft fixes that change
     nothing), the last session, and "The next Play goes through Steam" once the core recorded a
     learned route there (`detail.steamRoute`, kickoff §11a decision 3). Pure: everything comes from
     props, so the self-test can render sample data. -->
<script lang="ts">
  import type { AnticheatHintDto, GameDetail, GameModeState, ProtonDbHint } from '#lib/bindings.ts';
  import { neededRedists, otherFlags, redistName } from '#lib/explain.ts';
  import { gameLauncher, isDraftFlag, launcherName, learnedLine, listedFlags, protondbLines } from '#lib/gamefacts.ts';
  import { gameModeLabel, rendererLabel } from '#lib/renderer.ts';
  import type { SessionUi } from '#lib/reduce.ts';
  import { fmt, strings } from '#lib/strings/index.ts';

  let {
    detail,
    protondb = null,
    anticheat = null,
    session = null
  }: { detail: GameDetail; protondb?: ProtonDbHint | null; anticheat?: AnticheatHintDto | null; session?: SessionUi | null } = $props();

  const t = strings.game;
  let g = $derived(detail.summary);
  let installed = $derived(g.state !== 'notInstalled');
  /** The renderer of a live session, else the head of the chain. */
  let renderer = $derived(session?.fallback?.to ?? detail.chain[0] ?? g.renderer);
  let gameMode = $derived<GameModeState | null>(
    session && session.state.state === 'running' ? session.state.gameMode : detail.gameMode
  );
  let needs = $derived(neededRedists(detail.flags));
  let launcher = $derived(gameLauncher(g, detail));
  /** The flag views (D3) supersede the bare flags once the core sends them. */
  let views = $derived(listedFlags(detail.flagViews));
  let issues = $derived((detail.flagViews ?? []).length > 0 ? [] : otherFlags(detail.flags));
  let pdb = $derived(protondb ? protondbLines(protondb) : null);
  let learned = $derived(learnedLine(detail));
  let support = $derived(anticheat?.support ?? g.anticheatSupport ?? null);
  let installs = $derived((detail.scan?.redists ?? []).map(redistName));
  let frames = $derived(
    session && session.p50Milli !== null && session.p99Milli !== null
      ? { p50: session.p50Milli, p99: session.p99Milli }
      : detail.lastSession && detail.lastSession.p50Milli !== null && detail.lastSession.p99Milli !== null
        ? { p50: detail.lastSession.p50Milli, p99: detail.lastSession.p99Milli }
        : null
  );
  const ms = (milli: number) => (milli / 1000).toFixed(1);
</script>

<div class="facts" data-testid="game-facts">
  <ul class="chips">
    {#if installed && renderer}
      <li class="chip" data-testid="renderer-chip" data-renderer={renderer}>{rendererLabel(renderer)}</li>
    {/if}
    {#if gameMode}
      <li
        class="chip"
        class:ok={gameMode === 'on'}
        class:paused={gameMode === 'paused'}
        data-testid="gamemode-chip"
        data-gamemode={gameMode}
        title={strings.gameMode.hint}
      >
        {gameModeLabel(gameMode)}
      </li>
    {/if}
    <li class="chip" data-testid="rating-chip">{strings.library.rating[g.rating]}</li>
    {#if detail.staleness}
      <li class="chip warn" data-testid="staleness" data-badge={detail.staleness.badge} title={detail.staleness.testedOn ? fmt(t.testedOn, { on: detail.staleness.testedOn }) : undefined}>
        {detail.staleness.label}
      </li>
    {:else if g.stale}
      <li class="chip warn" data-testid="staleness">{strings.library.badges.stale}</li>
    {/if}
    {#if g.needsSteamClient}<li class="chip">{strings.library.steamClient}</li>{/if}
  </ul>

  {#if learned && detail.learned}
    <p class="hint" data-testid="learned" data-renderer={detail.learned.renderer}>
      {learned} <span class="sub">{fmt(t.learnedWins, { wins: detail.learned.wins })}</span>
    </p>
  {/if}

  {#if detail.cloud}
    <p class="note" class:warn={detail.cloud === 'not-synced'} data-testid="cloud-note" data-cloud={detail.cloud}>
      {t.cloud[detail.cloud]}
    </p>
  {/if}

  {#each needs as name (name)}
    <div class="needs" role="note" data-testid="needs" data-name={name}>
      <strong>{fmt(t.needs, { name })}</strong>
      <span>{fmt(t.needsBody, { name })}</span>
    </div>
  {/each}

  {#if installs.length > 0}
    <p class="hint" data-testid="installs-with">{fmt(t.installsWith, { names: installs.join(', ') })}</p>
  {/if}

  {#if session?.fallback}
    <p class="hint" data-testid="fallback">
      {fmt(t.fallback, { from: rendererLabel(session.fallback.from), to: rendererLabel(session.fallback.to) })}
    </p>
  {/if}

  <section class="compat" aria-label={t.compat}>
    {#if protondb && pdb}
      <div class="protondb" data-testid="protondb" data-source={protondb.source ?? 'sidecar'} data-pending={protondb.pending ?? false}>
        <p class="hint">{pdb.headline}</p>
        {#if pdb.details.length > 0}<p class="hint sub" data-testid="protondb-details">{pdb.details.join(' · ')}</p>{/if}
        <p class="hint sub" data-testid="protondb-source">{pdb.source} {t.protondbNotApplied}</p>
      </div>
    {/if}
    {#if anticheat?.label}
      <p class="warn" data-testid="anticheat">{anticheat.label}</p>
    {:else if detail.scan?.anticheat}
      <p class="warn" data-testid="anticheat">{fmt(t.anticheat, { name: detail.scan.anticheat })}</p>
    {/if}
    {#if support}
      <p class:warn={support === 'notSupported'} class:hint={support !== 'notSupported'} data-testid="anticheat-support" data-support={support}>
        {t.anticheatSupport[support]}
      </p>
    {/if}
    {#if launcher}
      <p class="warn" data-testid="launcher" data-launcher={launcher}>{fmt(t.launcher, { name: launcherName(launcher) })}</p>
    {/if}
    {#each views as v, i (i)}
      {#if isDraftFlag(v)}
        <!-- Whatever the flag's own text, a draft always says it changes nothing (U4). -->
        <p class="hint draft" data-testid="draft-fix" data-flag={v.flag}>
          <span class="chip">{t.draft}</span>
          {#if v.label}<strong>{v.label}.</strong>{/if}
          {t.draftBody}
        </p>
      {:else}
        <p class:warn={v.severity === 'warns'} class:hint={v.severity !== 'warns'} data-testid="flag-view" data-flag={v.flag} data-severity={v.severity}>
          <strong>{v.label}</strong>{#if v.explanation}: {v.explanation}{/if}
        </p>
      {/if}
    {/each}
    {#each issues as flag (flag)}
      <p class="hint" data-testid="issue">{fmt(t.flag, { flag })}</p>
    {/each}
  </section>

  {#if detail.lastSession}
    <p class="hint" data-testid="last-session">{fmt(t.lastSession, { outcome: t.outcome[detail.lastSession.outcome.kind] })}</p>
  {/if}
  {#if detail.steamRoute}
    <p class="hint" data-testid="steam-route">{t.steamRoute}</p>
  {/if}
  {#if frames}
    <p class="hint" data-testid="frames">{fmt(t.frames, { p50: ms(frames.p50), p99: ms(frames.p99) })}</p>
  {/if}
</div>

<style>
  .facts {
    display: grid;
    gap: 0.55rem;
  }
  .chips {
    display: flex;
    flex-wrap: wrap;
    gap: 0.35rem;
    list-style: none;
    margin: 0;
    padding: 0;
  }
  .chip {
    font-size: 0.8rem;
    padding: 0.1rem 0.55rem;
  }
  .note,
  .hint,
  .warn,
  .compat p {
    margin: 0;
  }
  .note {
    color: var(--text-2);
  }
  .note.warn,
  .warn {
    color: var(--warn);
  }
  .needs {
    display: flex;
    gap: 0.6rem;
    align-items: baseline;
    flex-wrap: wrap;
    padding: 0.55rem 0.8rem;
    border-radius: 8px;
    background: var(--warn-bg);
  }
  .needs span,
  .hint {
    color: var(--text-2);
  }
  .compat {
    display: grid;
    gap: 0.3rem;
  }
  .chip.paused {
    color: var(--warn);
  }
  .sub {
    font-size: 0.85em;
  }
  .protondb {
    display: grid;
    gap: 0.1rem;
  }
  .draft .chip {
    margin-right: 0.3rem;
  }
</style>

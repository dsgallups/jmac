<!-- `/game/[id]` (ARCHITECTURE §16.2): hero art and logo, the Play state machine (or the flag that
     blocks it), "Needs attention" with what was tried, "Open in steamac" / "Play in Steam" for a
     Linux-only or Mac-native title, "Why?", the renderer and Game Mode chips, the learned winner, the
     Cloud note, "Needs: <redist>", how it plays (ProtonDB, anti-cheat, launcher, flags), Verify
     files, the log tail, and under Advanced the game's own settings (Display, Input, Graphics,
     Launch Options, Compatibility), a diagnostics bundle for this game, and its saves: restore
     points, Restore Last Good, Reset (keep saves). Destructive actions confirm with a native alert
     (§16.1). Refetches on a library change and when a session ends. No Wine vocabulary outside
     Advanced (§16.1). Since M4.5 (WP-4.5.1): Remove from Library… for a game added here and
     Uninstall… for an installed Steam title, each after a native alert that says what goes and what
     stays (G19); "Sign In to Steam" (Valve's own window, `steam_client_show`) when the last session
     ended because Steam's Windows app waits for the user to sign in (G6); and, before a game's first
     Play, a line on macOS's Local Network question (G36). -->
<script lang="ts">
  import { untrack } from 'svelte';
  import {
    commands,
    type AnticheatHintDto,
    type AppInfo,
    type GameCopyView,
    type GameDetail,
    type GameId,
    type IpcError,
    type JobId,
    type ProtonDbHint,
    type SnapshotView,
    type SteamClientState
  } from '#lib/bindings.ts';
  import { core } from '#lib/core.svelte.ts';
  import { bytes, localDate, localDateTime } from '#lib/format.ts';
  import { call, normalizeError } from '#lib/ipc.ts';
  import { jobOrigins } from '#lib/joborigins.svelte.ts';
  import { playControl, steamAppid } from '#lib/playcontrol.svelte.ts';
  import { busy as phaseBusy } from '#lib/play.ts';
  import { isActive } from '#lib/reduce.ts';
  import { fmt, strings } from '#lib/strings/index.ts';
  import { warmer } from '#lib/warm.ts';
  import { blockingFlag } from '#lib/gamefacts.ts';
  import ArtImage from './ArtImage.svelte';
  import AttentionCard from './AttentionCard.svelte';
  import ErrorNotice from './ErrorNotice.svelte';
  import GameFacts from './GameFacts.svelte';
  import GameSettings from './GameSettings.svelte';
  import HandOff from './HandOff.svelte';
  import LogTail from './LogTail.svelte';
  import PlayButton from './PlayButton.svelte';
  import WhyPopover from './WhyPopover.svelte';

  let {
    id,
    route = '',
    info = null,
    onremoved
  }: {
    id: GameId;
    route?: string;
    info?: AppInfo | null;
    /** A game added here left the library (Remove): the route goes back to /library. */
    onremoved?: () => void;
  } = $props();

  const t = strings.game;
  const f = strings.firstRun.game;
  let detail = $state<GameDetail | null>(null);
  let error = $state<IpcError | null>(null);
  let actionError = $state<IpcError | null>(null);
  /**
   * Where an action's error and note show: beside Remove and Uninstall (`manage`, at the foot of
   * the page) for those two, else under the cards at the top (`main`).
   */
  let actionAt = $state<'main' | 'manage'>('main');
  let protondb = $state<ProtonDbHint | null>(null);
  let anticheat = $state<AnticheatHintDto | null>(null);
  let bundleJob = $state<JobId | null>(null);
  /** Advanced is open: its settings tabs are read only then (two core calls). */
  let advancedOpen = $state(false);
  let snapshots = $state<SnapshotView[] | null>(null);
  let verifyJob = $state<JobId | null>(null);
  let note = $state<string | null>(null);
  let seq = 0;

  let appid = $derived(steamAppid(id));
  let game = $derived(detail?.summary ?? null);
  let phase = $derived(game ? playControl.phase(game) : null);
  let session = $derived(playControl.session(id) ?? null);
  let installed = $derived(!!game && game.state !== 'notInstalled');
  let verify = $derived(verifyJob !== null ? core.ui.jobs[verifyJob] : undefined);
  let lastGood = $derived(snapshots?.find((s) => s.lastGood) ?? null);
  let bundle = $derived(bundleJob !== null ? core.ui.jobs[bundleJob] : undefined);
  /**
   * A `blocks` flag stands in for Play and Get only: while the game installs, starts or runs, its
   * own page keeps Cancel and Stop (Return on a library tile can still start it).
   */
  let blocked = $derived(phase && phaseBusy(phase) ? null : blockingFlag(detail?.flagViews));
  /**
   * The per-game source the user stored (Compatibility ▸ Version to play), read only for a
   * Mac-native title that is not installed: Get installs its Windows build only when it is
   * `windows` (WP-4.6 task 3: `steam install` of a Mac-native title refuses otherwise).
   */
  let storedSource = $state<string | null>(null);
  /**
   * A Mac-native title not installed here plays in Valve's Steam for Mac ("Play in Steam" is its
   * main action; DECISIONS "always prefer the native Mac build"), with no Get beside it unless the
   * user chose the Windows version.
   */
  let macFirst = $derived(!!game && game.macNative && !!game.handler && phase?.kind === 'get' && storedSource !== 'windows');
  /** The hand-off is the main action: a Linux-only title in steamac, or `macFirst`. */
  let handOffFirst = $derived(!!game && !!game.handler && (game.linuxOnly || macFirst));
  /**
   * Decision 28: the copy on a drive that isn't connected (the game reads as not installed; Install
   * puts it on a connected drive), and the extra copies beside the one that plays (the copy
   * installed last), each with a Delete that asks first.
   */
  let awayCopy = $derived(detail?.otherCopies?.find((c) => !c.connected) ?? null);
  let extraCopies = $derived(installed ? (detail?.otherCopies ?? []).filter((c) => c.connected) : []);
  /** "Try Again" starts the game, so only when Play would. */
  let canRetry = $derived(phase?.kind === 'play');
  /** The Remove or Uninstall job this page started (G19). */
  let removeJob = $state<JobId | null>(null);
  let removal = $derived(removeJob !== null ? core.ui.jobs[removeJob] : undefined);
  /** A game added here (not a Steam title) leaves the library with Remove. */
  let canRemove = $derived(!!game && appid === null);
  /** An installed Steam title (not on a drive that isn't connected) can be uninstalled. */
  let canUninstall = $derived(!!game && appid !== null && (game.state === 'installed' || game.state === 'needsAttention' || game.state === 'running'));
  let removed = $derived(appid === null && removal?.status === 'succeeded');
  /** Not while the game installs, starts or runs, nor while a removal runs. */
  let manageBusy = $derived((!!phase && phaseBusy(phase)) || (!!removal && isActive(removal)));
  /**
   * G6: Steam's Windows app waits at Valve's sign-in window (its first start for a Steamworks game
   * stops there), and this game needs it: its last session ended needing Steam, or it needs the
   * client. A client stopped since then may still need the sign-in, so a session that ended
   * needing Steam offers the window too.
   */
  let needSteam = $derived(detail?.lastSession?.outcome.kind === 'steamNotReady');
  let steamSignIn = $derived.by((): 'needsLogin' | 'stopped' | null => {
    const client = core.ui.steam?.clientState ?? null;
    if (!game || !detail) return null;
    if (client === 'needsLogin' && (needSteam || game.needsSteamClient || detail.steamRoute === true)) return 'needsLogin';
    if (client === 'stopped' && needSteam) return 'stopped';
    return null;
  });
  /**
   * The card's "Sign In to Steam" (G6): `opening` from the click until `steam_client_show` returns,
   * which for a stopped client is only once the user signed in (the client starts and waits at
   * Valve's window, up to ten minutes), `shown` after it returned while the window waits for the
   * user, and `done` once the client is ready after it (the "Press Play" line, `steamDone`).
   */
  let steamAsk = $state<'idle' | 'opening' | 'shown' | 'done'>('idle');
  let steamError = $state<IpcError | null>(null);
  let steamReady = $derived(core.ui.steam?.clientState === 'ready');
  /**
   * A failed open's error, until the client is ready (the user signed in some other way, e.g.
   * Show Steam Window on the Steam page): then it is moot, and the card goes.
   */
  let steamFailed = $derived(steamReady ? null : steamError);
  // Moot once the client is ready, so cleared then, not only hidden: a client that stops or asks
  // for the sign-in again later does not bring the old error back (M4.5 polish item 4).
  $effect(() => {
    if (steamReady) steamError = null;
  });
  /** Signed in from the card: a short "Press Play" line stays (the card would go) until Play. */
  let steamDone = $derived(steamAsk !== 'idle' && steamReady && phase?.kind === 'play');
  let steamCard = $derived(steamSignIn !== null || steamAsk === 'opening' || steamDone || steamFailed !== null);
  /**
   * G36: before a game's first start, macOS's Local Network question. A session that ended needing
   * Steam (`steamNotReady`, G6) usually stopped at the session gate with nothing started, so it
   * still counts as before the first start.
   */
  let notStarted = $derived(!!detail && (detail.lastSession === null || detail.lastSession.outcome.kind === 'steamNotReady'));
  let firstPlay = $derived(notStarted && installed && game?.state !== 'unavailable' && !blocked && !handOffFirst);

  async function load(gameId: GameId) {
    const mine = ++seq;
    try {
      const d = await call(commands.gameGet(gameId));
      if (mine !== seq) return;
      detail = d;
      error = null;
    } catch (e) {
      if (mine !== seq) return;
      error = normalizeError(e);
    }
  }

  async function loadSnapshots(gameId: GameId) {
    const r = await commands.snapshotsList(gameId).catch(() => null);
    snapshots = r && r.status === 'ok' ? r.data : null;
  }

  // The game, again after every library change (an install finished, a game was reset) and every
  // session end (its last-session line; an end with no verdict, e.g. `steam_not_ready`, changes
  // no library record).
  $effect(() => {
    void core.ui.libraryRev;
    void core.ui.sessionsEndedRev;
    void load(id);
  });

  // Facts that change rarely: once per game.
  $effect(() => {
    const gameId = id;
    const a = appid;
    protondb = null;
    anticheat = null;
    snapshots = null;
    verifyJob = null;
    bundleJob = null;
    note = null;
    actionError = null;
    removeJob = null;
    actionAt = 'main';
    steamAsk = 'idle';
    steamError = null;
    if (a !== null) {
      void commands
        .protondbHint(a)
        .then((r) => (protondb = r.status === 'ok' && gameId === id ? r.data : null))
        .catch(() => undefined);
      void commands
        .anticheatHint(a)
        .then((r) => (anticheat = r.status === 'ok' && gameId === id ? r.data : null))
        .catch(() => undefined);
    }
  });

  // The stored source of a Mac-native title that is not installed (see `storedSource`).
  let askSource = $derived(!!game && game.macNative && !!game.handler && game.state === 'notInstalled');
  $effect(() => {
    const gameId = id;
    storedSource = null;
    if (!askSource) return;
    void commands
      .gameOverridesGet(gameId)
      .then((r) => {
        if (gameId === id) storedSource = r.status === 'ok' ? (r.data.source ?? null) : null;
      })
      .catch(() => undefined);
  });

  // A session that ended starts the sign-in card afresh (a "window is open" line from an earlier
  // click would be stale); a click still waiting keeps its state.
  $effect(() => {
    void core.ui.sessionsEndedRev;
    untrack(() => {
      if (steamAsk === 'shown' || steamAsk === 'done') steamAsk = 'idle';
    });
  });

  // The client moved on from the window the card opened, and "The Windows Steam app's window is
  // open. Sign in there…" would be stale: signed in (ready), the card keeps its "Press Play" line
  // (`done`, `steamDone`) until the client is no longer ready; stopped (quit, or stopped from the
  // Steam page), it starts afresh. Only a change of the client's state does this: a click still
  // waiting keeps its state, and a window opened on a client the UI last saw stopped says so.
  let clientSeen: SteamClientState | null = null;
  $effect(() => {
    const client = core.ui.steam?.clientState ?? null;
    untrack(() => {
      if (client === clientSeen) return;
      clientSeen = client;
      if (client === 'ready') {
        if (steamAsk === 'shown') steamAsk = 'done';
      } else if (steamAsk === 'done' || (client === 'stopped' && steamAsk === 'shown')) steamAsk = 'idle';
    });
  });

  // Uninstall's "Started" note (G19) goes once its job ended (a failure shows its own error
  // instead) or once Uninstall is no longer offered (the game is no longer installed here).
  $effect(() => {
    const ended = !!removal && !isActive(removal);
    if ((ended || !canUninstall) && actionAt === 'manage' && note === t.started) note = null;
  });

  // Restore points exist once the game has its settings and saves.
  $effect(() => {
    if (installed) void loadSnapshots(id);
  });

  // Opening the page selects the game: a speculative warm may start (§11.5). The Windows Steam
  // app's state is read as it is now (`warm.ts` skips a game that needs it while it waits for the
  // sign-in) and not followed: a change of it alone warms nothing.
  $effect(() => {
    if (game && game.state === 'installed') void warmer.warm(game, untrack(() => core.ui.steam?.clientState ?? null));
  });

  async function act(f: () => Promise<void>, at: 'main' | 'manage' = 'main') {
    actionError = null;
    note = null;
    actionAt = at;
    try {
      await f();
    } catch (e) {
      actionError = normalizeError(e);
    }
  }

  const verifyFiles = () =>
    act(async () => {
      if (appid === null) return;
      const { job } = await call(commands.steamVerify(appid));
      jobOrigins.record(job, { kind: 'steamVerify', game: id, appid });
      verifyJob = job;
    });

  const restoreLastGood = () =>
    act(async () => {
      if (!game || !lastGood) return;
      const ok = await call(
        commands.confirmDestructive({
          title: fmt(t.restoreTitle, { title: game.title }),
          message: fmt(t.restoreBody, { title: game.title, date: localDate(lastGood.created) }),
          confirm: t.restoreConfirm
        })
      );
      if (!ok) return;
      const { job } = await call(commands.prefixRollback(id, lastGood.id));
      jobOrigins.record(job, { kind: 'prefixRollback', game: id, snapshot: lastGood.id });
      note = t.started;
    });

  const reset = () =>
    act(async () => {
      if (!game) return;
      const ok = await call(
        commands.confirmDestructive({
          title: fmt(t.resetTitle, { title: game.title }),
          message: t.resetBody,
          confirm: t.resetConfirm
        })
      );
      if (!ok) return;
      const { job } = await call(commands.prefixReset(id, true));
      jobOrigins.record(job, { kind: 'prefixReset', game: id, keepSaves: true });
      note = t.started;
    });

  const drive = (c: GameCopyView) => c.drive.toUpperCase();

  const deleteCopy = (c: GameCopyView) =>
    act(async () => {
      if (!game || appid === null) return;
      const size = c.bytes ? bytes(c.bytes) : null;
      const vars = { drive: drive(c), folder: c.folder, size: size ?? '' };
      const ok = await call(
        commands.confirmDestructive({
          title: fmt(t.copyDeleteTitle, { title: game.title }),
          message: fmt(size ? t.copyDeleteBodySize : t.copyDeleteBody, vars),
          confirm: t.copyDeleteConfirm
        })
      );
      if (!ok) return;
      await call(commands.steamUninstallCopy(appid, c.folder, true));
      note = t.started;
    });

  const reveal = () =>
    act(async () => {
      if (detail?.installDir) await call(commands.reveal(detail.installDir));
    });

  const diagBundle = () =>
    act(async () => {
      bundleJob = (await call(commands.diagBundle({ kind: 'game', game: id }))).job;
      note = t.started;
    });

  // A removed game is gone from the library: the route goes back to it.
  $effect(() => {
    if (removed) untrack(() => onremoved?.());
  });

  /** Remove from Library… (G19): a game added here; its files go too only if wintomac installed them. */
  const remove = () =>
    act(async () => {
      if (!game || !detail || appid !== null) return;
      const deleteFiles = detail.filesDeletable === true;
      const ok = await call(
        commands.confirmDestructive({
          title: fmt(f.removeTitle, { title: game.title }),
          message: fmt(deleteFiles ? f.removeBodyDelete : f.removeBodyKeep, { title: game.title }),
          confirm: f.removeConfirm
        })
      );
      if (!ok) return;
      removeJob = (await call(commands.gameRemove(id, deleteFiles))).job;
    }, 'manage');

  /** Uninstall… (G19): an installed Steam title's files; it stays in the library, with its saves. */
  const uninstall = () =>
    act(async () => {
      if (!game || appid === null) return;
      const extra = extraCopies[0];
      const ok = await call(
        commands.confirmDestructive({
          title: fmt(f.uninstallTitle, { title: game.title }),
          message: extra ? fmt(f.uninstallBodyExtra, { drive: drive(extra) }) : f.uninstallBody,
          confirm: f.uninstallConfirm
        })
      );
      if (!ok) return;
      removeJob = (await call(commands.steamUninstall(appid, true))).job;
      note = t.started;
    }, 'manage');

  /**
   * G6: Valve's own window, where the user signs in (wintomac never sees the password). The card
   * says at once that the window is coming and the button waits, since the call may not return
   * until the sign-in is done.
   */
  async function showSteam() {
    if (steamAsk === 'opening') return;
    const gameId = id;
    steamAsk = 'opening';
    steamError = null;
    try {
      await call(commands.steamClientShow());
      // The client may be ready by now (a stopped client's show returns once the user signed in).
      if (gameId === id) steamAsk = steamReady ? 'done' : 'shown';
    } catch (e) {
      if (gameId !== id) return;
      steamAsk = 'idle';
      steamError = normalizeError(e);
    }
  }

  // Only ever Play: while the game installs, starts or runs, the phase's main action would be
  // Cancel or Stop, and the card stays up until a run works (WP-4.1).
  const tryAgain = () =>
    act(async () => {
      if (game && phase?.kind === 'play') await playControl.play(game, { detail });
    });
</script>

<section class="game" data-testid="page-game" data-game={id}>
  <a class="back" href="/library" data-testid="game-back">‹ {t.back}</a>
  {#if removed}
    <p class="pad hint" role="status" data-testid="game-removed">{f.removed}</p>
  {:else if error}
    <div class="pad"><ErrorNotice {error} {info} {route} onretry={() => load(id)} /></div>
  {:else if !detail || !game || !phase}
    <p class="pad hint">{t.loading}</p>
  {:else}
    <header class="hero">
      <ArtImage game={id} title={game.title} kind="hero" rev={core.ui.artRev} decorative />
      <div class="logo"><ArtImage game={id} title={game.title} kind="logo" rev={core.ui.artRev} decorative /></div>
    </header>
    <div class="pad body">
      <div class="titlebar">
        <h1 data-testid="game-title">{game.title}</h1>
        <WhyPopover game={id} rev={core.ui.libraryRev} />
      </div>
      <div class="main">
        <div class="actions">
          {#if blocked}
            <div class="blocked card" role="note" data-testid="play-blocked" data-flag={blocked.flag}>
              <strong>{t.blocked}</strong>
              <p><strong>{blocked.label}</strong>{#if blocked.explanation}: {blocked.explanation}{/if}</p>
            </div>
          {:else if !handOffFirst}
            <PlayButton {game} {phase} {detail} {info} {route} />
          {/if}
          {#if firstPlay}
            <p class="hint small" role="note" data-testid="local-network-note">{f.localNetwork}</p>
          {/if}
          {#if game.handler}
            <HandOff game={id} handler={game.handler} primary={handOffFirst} {info} {route} />
          {/if}
        </div>
        <GameFacts {detail} {protondb} {anticheat} {session} />
      </div>

      {#if steamCard}
        <div class="card steam-signin" role="note" data-testid="steam-signin-needed" data-client={steamSignIn ?? core.ui.steam?.clientState ?? 'stopped'} data-ask={steamAsk}>
          {#if steamDone}
            <p class="grow ok" role="status" data-testid="steam-client-signed-in">{f.steamSignIn.signedIn}</p>
          {:else}
            <div class="row">
              <div class="grow">
                <strong>{f.steamSignIn.title}</strong>
                <p class="hint">{steamSignIn === 'stopped' ? f.steamSignIn.bodyStopped : f.steamSignIn.body}</p>
                {#if steamAsk === 'opening'}
                  <p class="hint" role="status" data-testid="steam-window-opening">{f.steamSignIn.opening}</p>
                {:else if steamAsk === 'shown'}
                  <p class="hint" role="status" data-testid="steam-window-opened">{f.steamSignIn.opened}</p>
                {/if}
              </div>
              <button class="primary" data-testid="game-steam-signin" disabled={steamAsk === 'opening'} aria-busy={steamAsk === 'opening'} onclick={showSteam}
                >{f.steamSignIn.action}</button
              >
            </div>
            {#if steamFailed}<ErrorNotice error={steamFailed} {info} {route} />{/if}
          {/if}
        </div>
      {/if}

      {#if awayCopy}
        <p class="hint copy-note" role="note" data-testid="copy-away" data-folder={awayCopy.folder}>{fmt(t.copyAway, { drive: drive(awayCopy) })}</p>
      {/if}
      {#each extraCopies as c (c.folder)}
        <div class="card row copy-extra" data-testid="copy-extra" data-folder={c.folder}>
          <p class="grow">{c.bytes ? fmt(t.copyExtraSize, { drive: drive(c), size: bytes(c.bytes) }) : fmt(t.copyExtra, { drive: drive(c) })}</p>
          <button data-testid="copy-delete" onclick={() => deleteCopy(c)}>{t.copyDelete}</button>
        </div>
      {/each}

      {#if detail.attention}
        <AttentionCard game={id} title={game.title} attention={detail.attention} {info} {route} {canRetry} onretry={tryAgain} onchange={() => load(id)} />
      {/if}

      {#if actionAt === 'main'}
        {#if actionError}<ErrorNotice error={actionError} {info} {route} />{/if}
        {#if note}<p class="hint" role="status" data-testid="game-note">{note}</p>{/if}
      {/if}

      {#if appid !== null && installed}
        <div class="card verify" class:offered={detail?.verifyOffered} data-testid="verify" data-status={verify?.status ?? 'idle'} data-offered={detail?.verifyOffered ?? false}>
          <div class="row">
            <div class="grow">
              <strong>{t.verify}</strong>
              <p class="hint">{detail?.verifyOffered ? t.verifyOffered : t.verifyBody}</p>
            </div>
            <button class:primary={detail?.verifyOffered} data-testid="verify-button" disabled={!!verify && isActive(verify)} onclick={verifyFiles}>{t.verify}</button>
          </div>
          {#if verify && isActive(verify)}
            <p class="hint" data-testid="verify-running">{t.verifying}</p>
          {:else if verify?.status === 'succeeded'}
            <p class="ok" data-testid="verify-done">{t.verified}</p>
          {:else if verify?.error}
            <ErrorNotice error={{ ...verify.error, notImplemented: false }} {info} {route} />
          {/if}
        </div>
      {/if}

      <LogTail session={session?.id ?? null} />

      {#if installed}
        <details class="advanced" data-testid="advanced" bind:open={advancedOpen}>
          <summary>{t.advanced}</summary>
          <dl>
            {#if detail.prefix}
              <dt>{t.dataId}</dt>
              <dd><code data-testid="advanced-data-id">{detail.prefix}</code></dd>
            {/if}
          </dl>
          {#if advancedOpen}<GameSettings {id} {detail} {info} {route} onchange={() => load(id)} />{/if}
          <h3>{t.bundle}</h3>
          <p class="hint">{t.bundleHint}</p>
          <div class="row">
            <button data-testid="game-bundle" disabled={!!bundle && isActive(bundle)} onclick={diagBundle}>{t.bundle}</button>
            {#if bundle?.status === 'succeeded'}<span class="ok" data-testid="game-bundle-done">{strings.downloads.status.succeeded}</span>{/if}
          </div>
          <h3>{t.restorePoints}</h3>
          <div class="row">
            {#if detail.installDir}<button data-testid="reveal-files" onclick={reveal}>{t.revealFiles}</button>{/if}
            <button data-testid="restore-last-good" disabled={!lastGood} onclick={restoreLastGood}>{t.restoreLastGood}</button>
            <!-- A game that plays in the Windows Steam app's own settings has no reset of its own: the
                 core refuses it, so it is not offered (M4.5 polish item 6). -->
            {#if !detail.steamPrefix}
              <button data-testid="reset-keep-saves" disabled={!detail.prefix} onclick={reset}>{t.reset}</button>
            {/if}
          </div>
          {#if detail.steamPrefix}<p class="hint" data-testid="reset-in-steam">{t.resetInSteam}</p>{/if}
          {#if !snapshots || snapshots.length === 0}
            <p class="hint">{t.noRestorePoints}</p>
          {:else}
            <ul class="snapshots" data-testid="restore-points">
              {#each snapshots as s (s.id)}
                <li data-testid="restore-point" data-id={s.id} data-last-good={s.lastGood}>
                  {s.lastGood ? fmt(t.lastGood, { date: localDate(s.created) }) : localDateTime(s.created)}
                </li>
              {/each}
            </ul>
          {/if}
        </details>
      {/if}

      {#if canRemove || canUninstall}
        <div class="row manage" data-testid="game-manage">
          {#if canUninstall}
            <button data-testid="game-uninstall" disabled={manageBusy} onclick={uninstall}>{f.uninstall}</button>
          {/if}
          {#if canRemove}
            <button data-testid="game-remove" disabled={manageBusy} onclick={remove}>{f.remove}</button>
          {/if}
        </div>
        {#if actionAt === 'manage'}
          {#if actionError}<ErrorNotice error={actionError} {info} {route} />{/if}
          {#if note}<p class="hint" role="status" data-testid="game-note">{note}</p>{/if}
        {/if}
        {#if removal && (removal.status === 'failed' || removal.status === 'interrupted') && removal.error}
          <ErrorNotice error={{ ...removal.error, notImplemented: false }} {info} {route} />
        {/if}
      {/if}
    </div>
  {/if}
</section>

<style>
  .game {
    position: relative;
    padding-bottom: 2rem;
  }
  .back {
    position: absolute;
    z-index: 5;
    top: 2.4rem;
    left: 1.5rem;
    padding: 0.1rem 0.6rem;
    border-radius: 999px;
    background: rgb(0 0 0 / 0.35);
    color: white;
    text-decoration: none;
    font-size: 0.85rem;
  }
  .pad {
    padding: 0 1.5rem;
  }
  .pad.hint {
    padding-top: 4.5rem;
  }
  .hero {
    position: relative;
    height: 15rem;
  }
  .hero :global(.art) {
    position: absolute;
    inset: 0;
  }
  .logo {
    position: absolute;
    left: 1.5rem;
    bottom: 1rem;
    width: 16rem;
    height: 7rem;
  }
  .logo :global(.art) {
    position: absolute;
    inset: 0;
  }
  .body {
    display: grid;
    gap: 1rem;
    margin-top: 1rem;
  }
  .titlebar {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 1rem;
  }
  h1 {
    font-size: 1.6rem;
    font-weight: 700;
    margin: 0;
  }
  .main {
    display: flex;
    gap: 1.5rem;
    align-items: flex-start;
    flex-wrap: wrap;
  }
  .main :global(.facts) {
    flex: 1;
    min-width: 16rem;
  }
  .actions {
    display: grid;
    gap: 0.75rem;
    min-width: 14rem;
    max-width: 22rem;
  }
  .blocked {
    display: grid;
    gap: 0.3rem;
    border-color: var(--warn);
  }
  .blocked p {
    margin: 0;
    color: var(--text-2);
  }
  .verify p {
    margin: 0.2rem 0 0;
  }
  .copy-note {
    margin: 0;
  }
  .small {
    font-size: 0.85em;
  }
  .steam-signin {
    border-color: var(--accent);
  }
  .steam-signin .row {
    align-items: center;
    gap: 1rem;
  }
  .steam-signin p {
    margin: 0.2rem 0 0;
  }
  .manage {
    margin-top: 0.25rem;
  }
  .copy-extra {
    align-items: center;
    gap: 1rem;
  }
  .copy-extra p {
    margin: 0;
  }
  .verify.offered {
    border-color: var(--accent);
  }
  .ok {
    color: var(--ok);
    margin: 0.4rem 0 0;
  }
  .hint {
    color: var(--text-2);
    margin: 0;
  }
  .advanced summary {
    font-weight: 600;
  }
  .advanced dl {
    display: grid;
    grid-template-columns: max-content 1fr;
    gap: 0.25rem 1rem;
    margin: 0.6rem 0;
  }
  .advanced dd {
    margin: 0;
  }
  .advanced h3 {
    font-size: 0.85rem;
    margin: 0.9rem 0 0.3rem;
  }
  .snapshots {
    margin: 0;
    padding-left: 1.2rem;
  }
  code {
    font-family: ui-monospace, Menlo, monospace;
    font-size: 0.8rem;
  }
</style>

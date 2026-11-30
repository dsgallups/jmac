// Runs inside the real WKWebView when WINTOMAC_SELFTEST is set; reports back over a typed command.
import { Channel } from '@tauri-apps/api/core';
import { commands, type CoreEvent, type SelftestConfig, type SelftestReport } from './bindings';

export async function runSelftest(cfg: SelftestConfig): Promise<SelftestReport> {
  const notes: string[] = [];
  let jobEvents = 0;
  let progressEvents = 0;
  let lastDone = 0;
  let firstEventMs = -1;
  let finalKind = '';
  const t0 = performance.now();
  const finished = new Promise<void>((resolve) => {
    const ch = new Channel<CoreEvent>();
    ch.onmessage = (ev) => {
      jobEvents++;
      if (firstEventMs < 0) firstEventMs = performance.now() - t0;
      if (ev.kind === 'progress') {
        progressEvents++;
        if (ev.done <= lastDone) notes.push(`non-monotonic progress ${ev.done} after ${lastDone}`);
        lastDone = ev.done;
      }
      if (ev.kind === 'finished' || ev.kind === 'failed' || ev.kind === 'cancelled') {
        finalKind = ev.kind;
        resolve();
      }
    };
    commands.startFakeJob({ label: 'selftest', steps: cfg.steps, stepMs: cfg.stepMs, failAt: null }, ch).then((r) => {
      if (r.status === 'error') {
        notes.push(`start failed: ${r.error.kind} ${r.error.message}`);
        resolve();
      }
    });
  });
  await finished;
  const jobTotalMs = performance.now() - t0;

  // Error path through the typed Result.
  const bad = await commands.startFakeJob({ label: 'bad', steps: 0, stepMs: 1, failAt: null }, new Channel<CoreEvent>());
  if (bad.status !== 'error' || bad.error.kind !== 'invalidInput') notes.push('typed error path broken');

  // Cancel path: start a long job, cancel it after its first progress event via the typed command.
  const cancelledAt = await new Promise<number>((resolve) => {
    const ch = new Channel<CoreEvent>();
    let id = -1;
    let asked = false;
    ch.onmessage = (ev) => {
      if (ev.kind === 'progress' && !asked && id >= 0) {
        asked = true;
        commands.cancelJob(id).then((r) => r.status === 'error' && notes.push(`cancel failed: ${r.error.message}`));
      }
      if (ev.kind === 'cancelled') resolve(ev.done);
      if (ev.kind === 'finished') resolve(-1);
    };
    commands.startFakeJob({ label: 'cancel-me', steps: 1000, stepMs: 10, failAt: null }, ch).then((r) => {
      if (r.status === 'ok') id = r.data;
      else resolve(-2);
    });
    setTimeout(() => resolve(-3), 15000);
  });
  if (cancelledAt < 0 || cancelledAt >= 1000) notes.push(`cancel path broken (${cancelledAt})`);
  else notes.length === 0 && console.log(`cancelled at step ${cancelledAt}`);
  const unknown = await commands.cancelJob(424242);
  if (unknown.status !== 'error' || unknown.error.kind !== 'notFound') notes.push('notFound error path broken');

  // Throughput probe.
  let burstReceived = 0;
  let burstJsMs = 0;
  let burstRustMs = 0;
  if (cfg.burst > 0) {
    const b0 = performance.now();
    let cmd: Promise<void> = Promise.resolve();
    const allReceived = new Promise<void>((resolve) => {
      const ch = new Channel<CoreEvent>();
      ch.onmessage = () => {
        burstReceived++;
        if (burstReceived === cfg.burst) resolve();
      };
      cmd = commands.channelBurst(cfg.burst, ch).then((r) => {
        if (r.status === 'ok') burstRustMs = r.data ?? -1;
        else {
          notes.push(`burst failed: ${r.error.message}`);
          resolve();
        }
      });
      setTimeout(resolve, 20000);
    });
    await allReceived;
    burstJsMs = performance.now() - b0;
    await cmd;
  }

  const ok =
    cancelledAt > 0 &&
    finalKind === 'finished' && lastDone === cfg.steps && burstReceived === cfg.burst && notes.length === 0;
  return {
    ok,
    jobEvents,
    progressEvents,
    finalKind,
    firstEventMs,
    jobTotalMs,
    burstReceived,
    burstJsMs,
    burstRustMs,
    cancelledAt,
    notes
  };
}

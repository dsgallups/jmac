<!-- The log tail of a game's session (ARCHITECTURE §16.2 `/game/[id]` "log tail", §7.7): the core
     streams the session's log over a Channel (`session_log_tail`, a 2,000-line ring) until the
     session ends; the lines stay after it ended. A gap in `seq` (lines the ring dropped) shows as
     "…". Collapsed by default: the log is for when something goes wrong. -->
<script lang="ts">
  import { Channel } from '@tauri-apps/api/core';
  import { commands, type LogLine, type SessionId } from '#lib/bindings.ts';
  import { strings } from '#lib/strings/index.ts';

  /** Lines kept (the core's ring is 2,000 per call). */
  const MAX_LINES = 2000;

  let { session, open = false }: { session: SessionId | null; open?: boolean } = $props();

  type Shown = { seq: number; stream: LogLine['stream']; text: string; gap: boolean };
  let lines = $state<Shown[]>([]);
  let tailing = $state<SessionId | null>(null);
  let box = $state<HTMLElement | null>(null);

  $effect(() => {
    const id = session;
    if (!id || id === tailing) return;
    tailing = id;
    lines = [];
    let last = 0;
    const ch = new Channel<LogLine>();
    ch.onmessage = (l) => {
      if (tailing !== id) return;
      const gap = last > 0 && l.seq > last + 1;
      last = Math.max(last, l.seq);
      lines.push({ seq: l.seq, stream: l.stream, text: l.text, gap });
      if (lines.length > MAX_LINES) lines.splice(0, lines.length - MAX_LINES);
    };
    void commands.sessionLogTail(id, ch).catch(() => undefined);
  });

  // Follow the newest line.
  $effect(() => {
    void lines.length;
    if (box) box.scrollTop = box.scrollHeight;
  });
</script>

<details class="log" {open} data-testid="log-tail" data-lines={lines.length}>
  <summary>{strings.game.log}</summary>
  {#if lines.length === 0}
    <p class="hint">{strings.game.logEmpty}</p>
  {:else}
    <ol class="lines" bind:this={box}>
      {#each lines as l (l.seq)}
        {#if l.gap}<li class="gap" aria-hidden="true">…</li>{/if}
        <li class="line s-{l.stream}" data-testid="log-line">{l.text}</li>
      {/each}
    </ol>
  {/if}
</details>

<style>
  .log summary {
    cursor: default;
    font-weight: 600;
  }
  .lines {
    list-style: none;
    margin: 0.5rem 0 0;
    padding: 0.5rem 0.7rem;
    max-height: 16rem;
    overflow: auto;
    border-radius: 8px;
    background: var(--chip-bg);
    font-family: ui-monospace, Menlo, monospace;
    font-size: 0.78rem;
    line-height: 1.45;
    white-space: pre-wrap;
    word-break: break-all;
  }
  .s-wintomac {
    color: var(--accent);
  }
  .s-wineserver {
    color: var(--text-2);
  }
  .gap {
    color: var(--text-2);
  }
  .hint {
    color: var(--text-2);
    margin: 0.4rem 0 0;
  }
</style>

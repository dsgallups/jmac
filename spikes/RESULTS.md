# Spike results

The raw result logs and captures of the spikes (`spikes/graphics/results`, `spikes/native-feel/results` and `spikes/runtime/results`) are kept out of the public tree for privacy: they recorded the builder's home paths and process environments. The spike reports in `docs/spikes/` still cite them by path.

Developers with access to the private history restore them from the repository root with:

```sh
git archive 229dd2d spikes/graphics/results spikes/native-feel/results spikes/runtime/results \
  ':(exclude)spikes/graphics/results/v2/summary.tsv' | tar -x
```

The restored files stay git-ignored (`.gitignore`, `spikes/*/results/**`).

One file stays tracked: `spikes/graphics/results/v2/summary.tsv`, because `cargo xtask expectations` and the `wtm-testkit` and `xtask` tests read it. Its home paths read `~`. The `:(exclude)` above keeps the restore from overwriting it.

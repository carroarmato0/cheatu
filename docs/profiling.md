# Profiling

Three tools, from coarse to fine.

## Scan benchmark

`bench_scan` fills 2 GiB of its own memory and scans it, so it runs without
root on Linux and macOS:

```sh
make bench-scan
# or one run, with a thread count and a size in MiB:
CHEATU_SCAN_THREADS=4 cargo run --release -p cheatu-core --example bench_scan -- 2048
```

`CHEATU_SCAN_THREADS` caps the scan's worker threads in every cheatu binary
(default: one per core, at most 16), so you can see how a scan scales on your
machine. It also prints how long reading the memory map took.

## Timeline (where the time goes, per thread)

Build with the `profiling` feature and set `CHEATU_TRACE`:

```sh
make profile-gui
# or by hand, for the GUI or the CLI:
cargo build --profile profiling -p cheatu-gui --features profiling
sudo CHEATU_TRACE=/tmp/cheatu-trace.json ./target/profiling/cheatu-gui
```

Use cheatu, quit it (the file is written on exit), then open the JSON file in
[Perfetto](https://ui.perfetto.dev) (open source, runs in your browser,
nothing is uploaded). Every scan, memory-map read, pointer scan, signature
search and GUI frame is a bar on its thread's row. One row per `scan worker`
shows how many threads a scan used and whether they finished together; a long
`frame` bar is a moment the window froze, and what sits under it is why.

Without the feature, or without `CHEATU_TRACE`, nothing is recorded and the
spans cost next to nothing.

## Sampling profiler (which functions are hot)

The `profiling` build profile is a release build that keeps symbols. Any
sampling profiler can read it; [samply](https://github.com/mstange/samply) is
open source and works on Linux and macOS:

```sh
cargo install samply
cargo build --profile profiling -p cheatu-gui
sudo samply record ./target/profiling/cheatu-gui
```

On Linux, `perf record -g ./target/profiling/cheatu-gui` works as well; on
macOS, so does Instruments' Time Profiler.

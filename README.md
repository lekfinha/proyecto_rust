# proyecto_rust: computing the digits of *e* in Rust

This project computes the decimal digits of *e* with exact big-integer
arithmetic, parallelized with Rayon. The goal is 1,000,000,000 digits. Today it
computes 100,000,000 digits in about 22 s on a 6-core laptop (Ryzen 5 4500U),
and its 1,000,000-digit output matches y-cruncher's byte for byte. The same
code also runs in the browser through WebAssembly.

It is also a set of experiments on what limits performance: the arithmetic
library, parallelism, heap allocations and the shape of the computation. The
results are in the [reports](#reports) listed below; the course report is
`main.tex`.

## How it works

*e* is the sum of the series 1/0! + 1/1! + 1/2! + …. Adding terms one by one as
fractions would be slow, so the program uses **binary splitting**: it splits
the term range in half recursively, computes each half as one exact fraction
P/Q, and combines the halves. Combining two halves (a **merge**) costs two
big-integer multiplications. Small ranges at the bottom of the tree (the
**leaves**, 32 terms by default) are summed directly. The two halves of large
ranges are computed in parallel with `rayon::join`.

The tree gives *e* ≈ 1 + P/Q. To get `d` decimals, the program then computes
⌊(P + Q) · 10^d / Q⌋ (the **final arithmetic**: `p + q`, `10^d`, one
multiplication and one division) and converts that integer to a decimal
string (**decimal conversion**). It sums enough terms to be accurate to 16
digits beyond those requested.

The big-integer arithmetic comes from [Malachite](https://www.malachite.rs/),
a pure-Rust library. GMP (through the `rug` crate) can be compiled in as an
alternative for comparison.

## Quick start

```sh
cargo build --release
target/release/e_computation 1000                # print 1,000 digits
target/release/e_computation 1000000 e.txt       # write 1,000,000 digits to a file
target/release/e_computation bench-e 1000000 5   # time serial vs. parallel
target/release/e_computation --help
```

## Commands

| Command | What it does |
|---|---|
| `[digits] [output-file]` | Computes *e* (default 100 digits) and prints it or writes it to a file |
| `bench <digits> <reps> <serial\|parallel>` | Times one configuration |
| `bench-e <digits> <reps>` | Times serial against parallel |
| `bench-phases <digits> <reps> <serial\|parallel> [malachite\|gmp]` | Times each phase and each level of the binary-splitting tree |
| `bench-backends <digits> <reps>` | Times Malachite against GMP, serial and parallel (needs `--features gmp`) |
| `bench-memory <digits> <reps> <serial\|parallel>` | Compares allocating leaf updates with in-place buffer reuse |
| `bench-alloc <digits> <serial\|parallel>` | One run with allocations broken down by operation (needs `--features allocation-stats`) |

Every command also accepts the [tuning flags](#tuning-parameters). Details
for each group follow.

## Computing *e*

```sh
target/release/e_computation [digits] [output-file]
```

`digits` is the number of digits after the decimal point. It must be a
positive integer, defaults to `100`, and is limited to 1,000,000,000 by the
CLI; available memory and runtime impose much lower practical limits (see the
peak-memory figures in the reports). With `output-file` the result is written
there; otherwise it goes to standard output. Output has no trailing newline.

## Benchmarks

All benchmark commands share one harness: one warm-up run, then the requested
number of timed repetitions, reporting the median. Every result is checked
against the first 50 known digits of *e*, and every configuration within a
command must produce the same full result (compared by length and hash, the
**fingerprint**). Timings cover the computation and decimal conversion, not
printing or validation. Each command prints its settings (tuning values,
Rayon thread count, whether allocation counting is on) in a leading `#` line.

### Serial and parallel timing

```sh
target/release/e_computation bench-e 50000 7          # serial and parallel
target/release/e_computation bench 50000 7 serial     # one configuration
```

`bench-e` reports both medians and the percent change against serial.
`RAYON_NUM_THREADS` sets the number of threads.

### Phase timing

```sh
target/release/e_computation bench-phases 10000000 3 parallel [malachite|gmp]
```

The first table gives the wall time of each phase (binary splitting, `p + q`,
`10^d`, the multiplication by `10^d`, the division, decimal conversion and
string assembly) with its share of the total.

The second table breaks binary splitting down by tree depth (depth 0 is the
final merge): the number of merges, their time summed over all nodes at that
depth (CPU time when Rayon is active), the slowest single merge, and the
largest `q` in bits. A merge can only start after both merges below it finish,
so even with unlimited threads the computation must wait for a chain of merges
from the bottom of the tree to the top. The longest such chain is the
**critical path**; the sum of the slowest merge per depth is a lower bound on
it, and it limits the parallel speedup.

Profiling adds one timer per tree node, so use `bench`, `bench-e` or
`bench-backends` for headline timings.

### Arithmetic backends: Malachite vs. GMP

The computation is generic over the big-integer library. Malachite is always
available; GMP (through `rug`) is behind the optional `gmp` feature:

```sh
cargo build --release --features gmp
target/release/e_computation bench-backends 10000000 3
```

Each backend runs the identical binary-splitting and final-arithmetic code in
serial and parallel modes, and all results must match. The summary reports
medians, the ratio against Malachite in the same mode, and the parallel
speedup. `rug` builds its own GMP (configured with `--enable-fat`, so it
selects CPU-specific code at runtime), which needs a C toolchain and `m4`.

### Multiplication microbenchmark

To time large-integer multiplication on its own, outside the *e* computation:

```sh
cargo bench --bench multiplication
cargo bench --bench multiplication -- 1000000 7
```

It multiplies identical deterministic operands with Malachite and
`num-bigint`. Operands are created before the timed interval, and results are
checked for equality after it; each timed multiplication includes allocating
and freeing its result. Default sizes range from 1,000 to 1,000,000 decimal
digits. This compares the two libraries' multiplication; neither library lets
you pick its internal multiplication algorithm.

### Tuning parameters

Two parameters control the shape of the binary-splitting tree. Every command
accepts them anywhere on the command line:

| Flag | Default | Meaning |
|---|---:|---|
| `--leaf-terms <n>` | 32 | Ranges of at most `n` terms are summed directly instead of split further |
| `--parallel-cutoff <n>` | 256 | Only ranges of at least `n` terms are split in parallel with `rayon::join` |

```sh
target/release/e_computation bench 10000000 3 parallel --leaf-terms 64 --parallel-cutoff 1024
```

Neither changes the result.

### Heap allocations

Build with the optional counting allocator, which replaces Rust's global
allocator and counts every allocation:

```sh
cargo build --release --features allocation-stats
target/release/e_computation bench-e 50000 7
target/release/e_computation bench-alloc 1000000 parallel
target/release/e_computation bench-memory 1000000 5 parallel
```

The counting allocator adds overhead, so use an ordinary release build for
timing and the instrumented build for allocation data. With it, `bench`,
`bench-e`, `bench-memory` and `bench-backends` add these columns to each
repetition:

| Column | Meaning |
|---|---|
| `alloc_events` | Fresh heap allocations |
| `realloc_events` | Resizes of an existing block |
| `requested_bytes` | New heap memory requested: fresh allocation sizes plus the growth of each reallocation (a shrink adds nothing) |
| `legacy_requested_bytes` | The definition used by the earlier reports, which added each reallocation's *full* new size; kept so older reports can be compared |
| `peak_live_bytes` | Most bytes live at once during the run |
| `peak_growth_bytes` | `peak_live_bytes` minus the live bytes when the run started |

`bench-alloc` runs one instrumented computation and splits allocations by the
operation that made them: leaf arithmetic, merge arithmetic, final arithmetic,
decimal conversion, and unscoped runtime allocations (such as starting Rayon).
There is no warm-up, so one-time setup appears as unscoped. The categories
record which operation was running when Malachite allocated; they are not
stack traces inside Malachite. Category events include reallocations, and
category bytes use the `requested_bytes` definition. Requested bytes are
cumulative traffic; peak live bytes are the most memory in use at once.

`bench-memory` compares the original leaf updates, which create a new number
at each step, with the current in-place updates (Malachite's in-place
multiply-by-small and add), checks that both give the same result, and reports
median timings plus, with `allocation-stats`, the columns above. The reuse
applies only to leaf arithmetic; Malachite still manages its own storage and
scratch buffers for large multiplications.

GMP allocates through the C allocator, so `allocation-stats` does not count its
allocations. For whole-process peak memory (RSS) of an ordinary build, use GNU
`time`. It is a separate package (`time` on most Linux distributions) and is
not installed on every system:

```sh
/usr/bin/time -v target/release/e_computation bench 50000 7 serial
```

## Verifying the digits

The benchmarks' known-prefix and fingerprint checks catch wrong or
inconsistent results, but they do not prove every digit. For that, compare the
full output with an independent program. y-cruncher writes its digits to a
file such as `e - Dec - exp(1).txt` (`2.` followed by the digits); for 1,000,000
digits:

```sh
target/release/e_computation 1000000 e-1M.txt
cmp "y-cruncher/e - Dec - exp(1).txt" e-1M.txt && echo identical
```

For a smaller precision, compare against the start of the reference file:

```sh
d=200000
target/release/e_computation $d e-$d.txt
cmp <(head -c $((d + 2)) "y-cruncher/e - Dec - exp(1).txt") e-$d.txt && echo identical
```

This check has passed for the 1,000,000-digit output and 19 smaller sizes.

## Browser (WebAssembly)

The library also compiles to WebAssembly with threads. It exports:

| Export | Purpose |
|---|---|
| `compute_e_browser(digits)` | Returns *e* to `digits` decimal places |
| `compute_e_profiled(digits)` | Same computation; the returned object has `take_result()` and `phase_ms` (milliseconds per phase) |
| `phase_names()` | Phase names, in the order of `phase_ms` |
| `max_browser_digits()` | Largest accepted precision (10,000,000) |
| `initThreadPool(n)` | Starts `n` Rayon threads; call once after loading the module and before computing |

Invalid precisions are reported as JavaScript errors. Timing in WebAssembly
uses `performance.now()` through the `web-time` crate, because
`std::time::Instant` is not available on `wasm32-unknown-unknown`.

The demo page computes in a Web Worker (`web/worker.js`) so the page stays
responsive. It lets you choose the number of Rayon threads, shows the
computation time without the one-time module and thread start-up, draws the
time of each phase, and previews the first 10,000 digits with buttons to
download or copy the full result. "Cancel" terminates the worker, which also
stops its Rayon threads, and starts a new one. Changing the thread count also
starts a new worker, because the thread pool can be created only once per
worker. Above about 1,000,000 digits a computation can take from seconds to
over a minute.

WebAssembly threads require nightly Rust with `rust-src`, the shared-memory
linker settings in `.cargo/config.toml`, and cross-origin isolation headers.
Install the toolchain and `wasm-pack` if needed, then build the package and
start the included server:

```sh
rustup toolchain install nightly --component rust-src --target wasm32-unknown-unknown
cargo install wasm-pack
rustup run nightly wasm-pack build --no-opt --target web --out-dir web/pkg . \
  -- -Z build-std=panic_abort,std
python3 web/serve.py
```

Then open <http://127.0.0.1:8000/>. `--no-opt` skips wasm-pack's `wasm-opt`
step, which is not configured here for WebAssembly threads; Rust's release
build is still optimized. If `wasm-pack` is not found after installation, add
`$HOME/.cargo/bin` to `PATH`. The server sets the COOP/COEP headers that
`SharedArrayBuffer` requires. The generated `web/pkg/` directory is ignored by
Git, so it must be rebuilt after cloning.

## Reports

All measurements are on an AMD Ryzen 5 4500U (6 cores, 7 GB RAM) running Linux.

| Report | Question it answers | Code measured |
|---|---|---|
| [`BENCHMARKS-E-CASCADE-COMPARISON.md`](BENCHMARKS-E-CASCADE-COMPARISON.md) | How fast is it from 1K to 100M digits, compared with y-cruncher? Where do allocations happen, does in-place leaf reuse help, and how does Malachite's multiplication compare with `num-bigint`? | `75bb6fb`, `b9886c7` |
| [`BENCHMARKS-E-MALACHITE-VS-NTT.md`](BENCHMARKS-E-MALACHITE-VS-NTT.md) | Is a hand-written NTT multiplication faster than Malachite? | `b352796` (side bookmark) |
| [`BENCHMARKS-E-PHASES-AND-BACKENDS.md`](BENCHMARKS-E-PHASES-AND-BACKENDS.md) | Which phases take the time, how far does parallelism help, and is GMP faster than Malachite? | `12ed703c` |
| [`BENCHMARKS-E-ALLOCATION-AND-TUNING.md`](BENCHMARKS-E-ALLOCATION-AND-TUNING.md) | Corrected allocation byte counts, and do the tree tuning parameters matter? | `d99fc078` |
| [`benchmark-data/fft-v1/README.md`](benchmark-data/fft-v1/README.md) | How did the first version (own floating-point FFT) compare in speed and correctness? | `aed91de` |

Raw benchmark output is in `benchmark-data/`.

## Code layout

| File | Contents |
|---|---|
| `src/compute.rs` | Binary splitting, final arithmetic, `ComputeOptions`, phase and tree profiling |
| `src/backend.rs` | The `Backend` trait with Malachite and optional GMP implementations |
| `src/bench.rs` | Benchmark commands and the shared harness (warm-up, timing, validation, medians) |
| `src/alloc_stats.rs` | Optional counting allocator and allocation scopes |
| `src/cli.rs` | Argument parsing, tuning flags, command dispatch |
| `src/lib.rs` | Module list and the WebAssembly exports |
| `src/main.rs` | Calls `run_cli` |
| `benches/multiplication.rs` | Isolated Malachite vs. `num-bigint` multiplication |
| `web/` | Browser demo: `index.html`, `worker.js`, `serve.py` |
| `main.tex` | Course progress report (Spanish) |

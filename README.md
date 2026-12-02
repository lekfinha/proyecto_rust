# proyecto_rust

## Code layout

| File | Contents |
|---|---|
| `src/compute.rs` | Binary splitting, final arithmetic, `ComputeOptions`, phase and tree profiling |
| `src/backend.rs` | The `Backend` trait with Malachite and optional GMP implementations |
| `src/bench.rs` | Benchmark commands and the shared harness (warm-up, timing, validation, medians) |
| `src/alloc_stats.rs` | Optional counting allocator and allocation scopes |
| `src/cli.rs` | Argument parsing, tuning flags, command dispatch |
| `src/lib.rs` | Module list and the WebAssembly export |
| `benches/multiplication.rs` | Isolated Malachite vs. `num-bigint` multiplication |
| `web/` | Browser demo |

## Computation and benchmarking

The binary-splitting computation uses Malachite's arbitrary-precision
`Natural` arithmetic. To build the optimized executable:

```sh
cargo build --release
```

### Command-line usage

The normal command computes `e` to the requested number of digits after the
decimal point:

```sh
target/release/e_computation [digits] [output-file]
```

`digits` must be a positive integer. It defaults to `100` and is limited to
`1,000,000,000` by the CLI; available memory and runtime may impose much lower
practical limits. If `output-file` is provided, the program writes the result
there; otherwise it writes to standard output. Output has no trailing newline.

Examples:

```sh
target/release/e_computation
target/release/e_computation 1000
target/release/e_computation 1000 e-1000.txt
```

Run the serial/parallel comparison on actual computations of `e`:

```sh
target/release/e_computation bench-e 50000 7
```

This runs serial and Rayon-parallel binary splitting at the requested decimal
precision. Each configuration gets one warm-up and the requested number of
timed repetitions. It checks the known prefix and compares the full output
fingerprint between configurations, then prints medians and percent change
against the serial run.

To run only one configuration:

```sh
target/release/e_computation bench 50000 7 serial
```

Arguments are decimal digits, repetitions, and `serial|parallel`. Timings
include binary splitting and decimal conversion, but exclude printing and
validation.

For allocation data, build with the optional counting allocator:

```sh
cargo build --release --features allocation-stats
target/release/e_computation bench-e 50000 7
```

The counting allocator adds overhead, so use an ordinary release build for
timing comparisons and the instrumented build for allocation data. With it,
`bench`, `bench-e`, `bench-memory` and `bench-backends` add these columns to
each repetition:

| Column | Meaning |
|---|---|
| `alloc_events` | Fresh heap allocations |
| `realloc_events` | Resizes of an existing block |
| `requested_bytes` | New heap memory requested: fresh allocation sizes plus the growth of each reallocation (a shrink adds nothing) |
| `legacy_requested_bytes` | The definition used by the earlier reports, which added each reallocation's *full* new size; kept so older reports can be compared |
| `peak_live_bytes` | Most bytes live at once during the run |
| `peak_growth_bytes` | `peak_live_bytes` minus the live bytes when the run started |

For allocation attribution by operation, run one instrumented computation:

```sh
target/release/e_computation bench-alloc 1000000 parallel
```

The report separates leaf arithmetic, recursive merge arithmetic, final
arithmetic, decimal formatting, and unscoped runtime allocations (including
Rayon). There is no warm-up, so one-time runtime setup appears as unscoped.
Arithmetic categories count allocations made while calling Malachite
operations at those sites; they do not provide stack traces inside Malachite.
Category events include reallocations, and category bytes use the
`requested_bytes` definition. Requested bytes are cumulative allocation
traffic, while peak live bytes are the maximum simultaneous process
allocations observed by the counting allocator.

To compare the original allocating binary-split leaf updates with in-place
buffer reuse, run:

```sh
target/release/e_computation bench-memory 1000000 5 parallel
```

The current implementation uses Malachite's in-place scalar multiplication and
addition in the binary-split leaves. `bench-memory` runs both the allocating
baseline and this buffer-reuse path, verifies that their results match, and
reports median release timings. With `allocation-stats` enabled, it also
reports the allocation columns above for each repetition. This reuse is limited to leaf arithmetic; Malachite still manages
the storage and scratch allocations for large multiplications.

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

Neither changes the result. Every benchmark prints the active values, the
Rayon thread count and whether allocation counting is on in a leading `#`
line. `RAYON_NUM_THREADS` sets the thread count. `--help` lists all commands.

### Phase timing

To see where the time goes, profile each phase of the computation:

```sh
target/release/e_computation bench-phases 10000000 3 parallel [malachite|gmp]
```

It reports the wall time of binary splitting, each step of the final
arithmetic (`p + q`, `10^d`, the scale multiplication, and the division),
decimal conversion, and string assembly, with each phase's share of the total.
A second table breaks binary splitting down by recursion depth: number of
merges, merge time summed over all nodes at that depth (CPU time when Rayon is
active), the slowest single merge, and the largest `q` size in bits. The sum of
the slowest merge per depth is a lower bound on the merge critical path, which
limits parallel speedup. Profiling adds one timer per tree node, so use `bench`
or `bench-backends` for headline timings. Set `RAYON_NUM_THREADS` to vary the
thread count.

### Arithmetic backend comparison

The computation is generic over the big-integer backend. Malachite is always
available; GMP (through `rug`) is behind the optional `gmp` feature:

```sh
cargo build --release --features gmp
target/release/e_computation bench-backends 10000000 3
```

Each backend runs the identical binary-splitting and final-arithmetic code in
serial and parallel modes. All results must match the same fingerprint. The
summary reports medians, the ratio against Malachite in the same mode, and the
parallel speedup. `rug` builds its own GMP (configured with `--enable-fat`, so
it selects CPU-specific code at runtime) and needs a C toolchain and `m4`.
GMP allocates through the C allocator, so `allocation-stats` does not count
its allocations.

To isolate large-integer multiplication from the `e` computation, run the
microbenchmark:

```sh
cargo bench --bench multiplication
cargo bench --bench multiplication -- 1000000 7
```

It multiplies identical deterministic operands using Malachite and `num-bigint`,
with operand parsing and result validation outside the timed interval. The
default sizes range from 1,000 to 1,000,000 decimal digits. This compares the
two library multiplication backends on the same inputs; it is not a comparison
of individual multiplication algorithms exposed within either library.

For total process peak RSS, wrap the ordinary build with GNU `time`:

```sh
/usr/bin/time -v target/release/e_computation bench 50000 7 serial
```

The known-prefix check and cross-configuration fingerprint check do not
independently prove every digit correct; compare full output against an
independent implementation when validating precision.

### Browser (WebAssembly)

The WebAssembly library exports:

| Export | Purpose |
|---|---|
| `compute_e_browser(digits)` | Returns e to `digits` decimal places |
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

WASM threads require nightly Rust with `rust-src`, shared-memory linker
settings from `.cargo/config.toml`, and cross-origin isolation headers. Install
the toolchain and `wasm-pack` if needed, then build the threaded package:

```sh
rustup toolchain install nightly --component rust-src --target wasm32-unknown-unknown
cargo install wasm-pack
rustup run nightly wasm-pack build --no-opt --target web --out-dir web/pkg . \
  -- -Z build-std=panic_abort,std
python3 web/serve.py
```

`--no-opt` skips wasm-pack's default `wasm-opt` step, which is not configured
here to enable WebAssembly threads; Rust's release build remains optimized.

If `wasm-pack` is not found after installation, add `$HOME/.cargo/bin` to
`PATH`. Open <http://127.0.0.1:8000/> and choose a precision. The included
server sets the COOP/COEP headers required by `SharedArrayBuffer`. The generated
`web/pkg/` directory is ignored by Git.

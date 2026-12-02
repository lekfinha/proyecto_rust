# proyecto_rust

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

For allocation event counts and requested bytes, build with the optional
counting allocator:

```sh
cargo build --release --features allocation-stats
target/release/e_computation bench-e 50000 7
```

The counting allocator adds overhead, so use an ordinary release build for
timing comparisons and the instrumented build for allocation data. The
single-configuration `bench` command also reports starting and peak live heap.

For allocation attribution by operation, run one instrumented computation:

```sh
target/release/e_computation bench-alloc 1000000 parallel
```

The report separates leaf arithmetic, recursive merge arithmetic, final
arithmetic, decimal formatting, and unscoped runtime allocations (including
Rayon). Arithmetic categories count allocations made while calling Malachite
operations at those sites; they do not provide stack traces inside Malachite.
Requested bytes are cumulative allocation traffic, while peak live bytes are
the maximum simultaneous process allocations observed by the counting
allocator.

To compare the original allocating binary-split leaf updates with in-place
buffer reuse, run:

```sh
target/release/e_computation bench-memory 1000000 5 parallel
```

The current implementation uses Malachite's in-place scalar multiplication and
addition in the binary-split leaves. `bench-memory` runs both the allocating
baseline and this buffer-reuse path, verifies that their results match, and
reports median release timings. With `allocation-stats` enabled, it also
reports allocation events, requested bytes, and peak heap growth for each
repetition. This reuse is limited to leaf arithmetic; Malachite still manages
the storage and scratch allocations for large multiplications.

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

The WebAssembly library exports `compute_e_browser(digits)`. It accepts a
precision from 1 to 1,000,000 digits and reports invalid values as JavaScript
errors. The demo initializes a Rayon thread pool and computes in a Web Worker
so the page remains responsive. Other callers must initialize the generated
`initThreadPool(numThreads)` export after loading the module and before
calling `compute_e_browser`.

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

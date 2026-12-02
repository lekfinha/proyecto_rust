# e Computation Cascade: Malachite vs. y-cruncher

## Summary

The current Rust implementation was benchmarked at six decimal precisions,
from 1,000 through 100,000,000 digits. Each Rust timing is the median of three
measured runs. y-cruncher was run three times at each same precision, and its
reported computation and start-to-end wall times are also shown as medians.

At 100 million digits, Rust's Rayon-parallel median was **22.301 seconds**.
y-cruncher's computation-time median was **2.715 seconds**, about **8.2x
faster**. Rust's parallel version was about **1.29x faster** than its serial
version at that size.

## Results

All values are seconds. y-cruncher's sub-millisecond results are below the
useful precision of its timer.

| Decimal digits | Rust serial median | Rust Rayon median | y-cruncher compute median | y-cruncher wall median |
|---:|---:|---:|---:|---:|
| 1,000 | 0.000039 | 0.000052 | <0.001 | 0.022 |
| 10,000 | 0.000658 | 0.000531 | 0.001 | 0.023 |
| 100,000 | 0.012141 | 0.009781 | 0.003 | 0.036 |
| 1,000,000 | 0.157643 | 0.118951 | 0.024 | 0.081 |
| 10,000,000 | 2.165094 | 1.650113 | 0.249 | 0.358 |
| 100,000,000 | 28.665201 | 22.301233 | 2.715 | 3.243 |

The `y-cruncher compute` values at 1,000 and 10,000 digits are especially
coarse: the three reported 1,000-digit runs rounded to 0.000 seconds, and the
10,000-digit runs reported 0.001, 0.000, and 0.001 seconds.

## Experiment setup

- **Code under test:** current repository revision `75bb6fb`
  (`Fix threaded browser build and output`), optimized native release build.
- **Rust backend:** Malachite 0.14 `Natural`, binary splitting, with either
  serial recursion or Rayon `join`; Rayon used the six available CPU threads.
- **Hardware:** AMD Ryzen 5 4500U, 6 physical/logical cores; Linux
  `7.3.5-arch1-1` x86_64.
- **Precision cascade:** 1K, 10K, 100K, 1M, 10M, and 100M decimal digits.

### Rust benchmark

The binary was built with `cargo build --release`. At each precision, the
following command was run:

```sh
target/release/e_computation bench-e <digits> 3
```

`bench-e` performs one warm-up per configuration, then three timed runs for
serial and Rayon-parallel computation. It checks the known prefix of *e* and
requires the two configurations to produce matching full-result fingerprints.
The timing covers binary splitting and decimal-string conversion; printing and
the post-run fingerprint checks are outside the timed interval. The build did
not enable the optional allocation-statistics feature.

### Rust heap allocation benchmark

The allocation profile used an optimized build with the optional counting
allocator, then ran one Rayon-parallel computation at each cascade precision:

```sh
cargo build --release --features allocation-stats
target/release/e_computation bench-alloc <digits> parallel
```

Each run passed the known-prefix check. Allocation counts and requested bytes
include allocations and reallocations; requested bytes are cumulative traffic,
not peak memory. Peak heap growth is peak live heap minus the starting live
heap. The instrumented elapsed times are single-run measurements and are not
directly comparable to the uninstrumented timing medians above.

| Decimal digits | Elapsed (ms) | Allocation events | Requested bytes | Peak heap growth (bytes) |
|---:|---:|---:|---:|---:|
| 1,000 | 0.788 | 802 | 73,132 | 42,555 |
| 10,000 | 1.839 | 6,086 | 663,060 | 123,512 |
| 100,000 | 15.162 | 52,993 | 9,932,252 | 777,296 |
| 1,000,000 | 161.709 | 466,402 | 234,243,684 | 13,033,216 |
| 10,000,000 | 2,007.791 | 4,182,917 | 3,476,277,292 | 125,693,480 |
| 100,000,000 | 24,303.014 | 39,681,861 | 45,020,863,036 | 1,189,381,472 |

Requested bytes by allocation scope:

| Decimal digits | Unscoped runtime | Binary-split leaf arithmetic | Recursive merge arithmetic | Final arithmetic | Decimal formatting |
|---:|---:|---:|---:|---:|---:|
| 1,000 | 40,536 | 15,144 | 4,824 | 4,640 | 7,988 |
| 10,000 | 48,184 | 144,272 | 166,120 | 153,560 | 150,924 |
| 100,000 | 48,184 | 1,477,232 | 3,405,312 | 2,533,384 | 2,468,140 |
| 1,000,000 | 48,184 | 15,751,416 | 80,467,304 | 74,037,176 | 63,939,604 |
| 10,000,000 | 48,184 | 174,659,456 | 1,293,009,000 | 785,719,600 | 1,222,841,052 |
| 100,000,000 | 48,184 | 1,986,103,840 | 17,291,506,432 | 7,530,522,936 | 18,212,681,644 |

Arithmetic scopes count allocations made during calls to Malachite at the
corresponding operation sites; they do not provide stack traces inside
Malachite. Unscoped runtime includes allocations such as Rayon/runtime setup.

### y-cruncher benchmark

y-cruncher v0.8.7 Build 9547-icx was run three times per precision using:

```sh
./y-cruncher/y-cruncher pause:-1 colors:0 skip-warnings custom e \
  -dec:<digits> -hex:0 -verify:1 -mode:ram -TD:6 -PF:pushpool \
  -od:0 -o /tmp/y-e-cascade/<digits>-<run>
```

This selects *e*, decimal-only computation, RAM mode, six Push Pool tasks, and
y-cruncher's decimal verification. `-od:0` disables writing the full digit
file. Each run's `Total Computation Time` and `Start-to-End Wall Time` were
recorded; the table uses the median of each set of three.

The **wall** figure is elapsed time for y-cruncher's operation from its start
marker to completion. It includes preparation and finishing work around the
computation, as well as scheduling/OS overhead; it is not just the arithmetic
timer. In these runs, full digit-file writing was disabled. The **compute**
figure is y-cruncher's internal computation timer and is the closer comparison
to the Rust `bench-e` interval, though their timing boundaries are not
identical.

y-cruncher's spot check reported success through the requested precision for
10K and larger runs. The 1K run reported “Good through 100”. Rust's benchmark
checked its known prefix and consistency between serial and parallel results;
this experiment did not compare every Rust digit directly against every
y-cruncher digit.

## Interpretation and caveats

- Rayon was slower at 1K because the task is too small to repay parallel
  overhead. From 10K through 100M, Rayon reduced Rust's median time by about
  19–25%; at 100M the improvement was 22.2%.
- At 100M, y-cruncher's fresh computation median was 2.715 s versus 22.301 s
  for Rust Rayon and 28.665 s for Rust serial. This is a comparison of these
  two implementations on this machine, not a general statement about the
  libraries.
- The algorithms differ: Rust uses binary splitting with Malachite; y-cruncher
  reports Taylor Series of `exp(1)` and uses its own highly optimized
  arithmetic and threading implementation.
- An existing y-cruncher validation file,
  `y-cruncher/e - 20261201-185422.txt`, reports 2.126 s computation and
  2.784 s wall time at 100M. That run also computed hexadecimal digits, unlike
  the fresh decimal-only runs in this table, so it is contextual historical
  data rather than a directly matched trial.

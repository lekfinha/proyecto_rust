# e Computation: Phase Breakdown and Malachite vs. GMP

## Summary

- **Decimal conversion dominates.** Turning the final binary integer into a
  decimal string takes **38–58%** of the total time at every size from 1M to
  100M digits, for both backends. At 100M digits with Rayon, it took 12.5 s of 21.6 s.
- **Most of the run is single-threaded.** Only binary splitting is
  parallelized. Everything after it (the final division, scale multiplication,
  and decimal conversion) ran on one thread and was **80%** of the parallel
  runtime at 100M digits. Even if binary splitting took zero time, the run
  could not finish faster than about 17.3 s, so the overall speedup is capped
  at about **1.57x**. The measured speedup was 1.28x.
- **Binary splitting itself scales poorly.** On 6 threads it was 2.4x faster
  at 100M digits and 2.6x at 10M. The top of the tree is sequential: the
  single depth-0 merge took about 1 s, and the slowest merges at depths 0–2
  add up to about 1.9 s of the 4.3 s split time. Summed CPU time in merges also
  grew by **47%** under parallelism (9.9 s serial against 14.5 s parallel),
  which points to memory-bandwidth or cache contention.
- **The arithmetic library matters, and here Malachite beat GMP.** Running the
  identical algorithm on GMP (through `rug`) was **1.07x** slower at 1M digits,
  **1.29x** at 10M, and **1.51x** at 100M (serial). GMP was slower in every
  phase: the top-level merge (two multiplications) took 2.0 s against 0.94 s, the
  division 4.8 s against 3.2 s, and decimal conversion 17.7 s against 12.1 s.
  Linking Arch's system GMP 6.3 instead of the copy `rug` builds gave the same
  result, so this is not a build-configuration artifact.

## Experiment setup

- **Code under test:** revision `12ed703c` (`Add phase profiling and GMP
  backend comparison`), which adds the `bench-phases` and `bench-backends`
  commands and an optional `gmp` backend on top of `b9886c7`. The Malachite computation performs
  the same operations as before; it is now generic over the backend.
- **Build:** `cargo build --release --features gmp`, without
  `allocation-stats`.
- **Backends:** Malachite 0.14 `Natural`; GMP 6.3 through `rug` 1.30, built by
  `gmp-mpfr-sys` with `--enable-fat` (CPU-specific code chosen at runtime).
  A cross-check linked the system `libgmp.so.10` (Arch GMP 6.3) instead.
- **Machine:** AMD Ryzen 5 4500U, 6 cores, 7 GB RAM; Linux `7.3.5-arch1-1`
  x86_64. Rayon used 6 threads unless stated.
- **Validation:** every run checked the known prefix of *e*, and every backend
  and mode had to produce the same full-result fingerprint.

Commands:

```sh
target/release/e_computation bench-backends <digits> <repetitions>
target/release/e_computation bench-phases <digits> <repetitions> <serial|parallel> <malachite|gmp>
RAYON_NUM_THREADS=<n> target/release/e_computation bench-phases 10000000 3 parallel malachite
```

Repetitions were 5 at 1M and 10M digits and 3 at 100M, after one warm-up per
configuration. Values are medians. Raw output is in
`benchmark-data/phases-and-backends/`.

`bench-backends` times the uninstrumented computation. `bench-phases` adds a
timer around each tree node, so its totals can differ slightly from
`bench-backends`. Phase times are wall time. Per-depth merge times are summed
over all nodes at that depth, so under Rayon they are CPU time, not wall time.

## Backend comparison

Median total time in milliseconds, including decimal conversion.

| Digits | Mode | Malachite | GMP | GMP / Malachite |
|---:|---|---:|---:|---:|
| 1,000,000 | serial | 144.0 | 153.4 | 1.07x |
| 1,000,000 | parallel | 125.1 | 137.7 | 1.10x |
| 10,000,000 | serial | 2,003.4 | 2,579.5 | 1.29x |
| 10,000,000 | parallel | 1,535.9 | 2,040.6 | 1.33x |
| 100,000,000 | serial | 27,544.6 | 41,582.0 | 1.51x |
| 100,000,000 | parallel | 21,574.1 | 34,663.2 | 1.61x |

Parallel speedup (serial ÷ parallel) was 1.15x, 1.30x, and 1.28x for
Malachite and 1.11x, 1.26x, and 1.20x for GMP.

With the system GMP at 10M digits, GMP was 1.33x slower serial and 1.40x
slower parallel, and the depth-0 multiplication took 156 ms against Malachite's
70–79 ms. This matches the bundled GMP.

## Phase breakdown

Median milliseconds and share of the total. "Final arithmetic" is
`p + q`, `10^d`, the scale multiplication, and the division.

### 100M digits

| Phase | Malachite serial | Malachite parallel | GMP serial | GMP parallel |
|---|---:|---:|---:|---:|
| Binary splitting | 10,418.8 (38.3%) | 4,289.1 (19.8%) | 15,935.4 (38.4%) | 6,727.5 (20.8%) |
| `10^d` | 440.1 (1.6%) | 460.5 (2.1%) | 794.3 (1.9%) | 787.8 (2.4%) |
| Scale multiplication | 985.0 (3.6%) | 1,022.5 (4.7%) | 2,266.5 (5.5%) | 2,307.5 (7.1%) |
| Division | 3,202.6 (11.8%) | 3,347.4 (15.5%) | 4,825.2 (11.6%) | 4,891.4 (15.1%) |
| Decimal conversion | 12,099.6 (44.5%) | 12,516.6 (57.8%) | 17,651.0 (42.5%) | 17,595.6 (54.4%) |
| Total | 27,172.5 | 21,636.6 | 41,493.4 | 32,362.9 |

`p + q` and string assembly each took under 25 ms (≤0.1%).

### Share of total by size (Malachite)

| Digits | Mode | Binary splitting | Final arithmetic | Decimal conversion |
|---:|---|---:|---:|---:|
| 1,000,000 | serial | 36.6% | 21.9% | 41.4% |
| 1,000,000 | parallel | 26.4% | 24.6% | 49.0% |
| 10,000,000 | serial | 37.2% | 19.0% | 43.6% |
| 10,000,000 | parallel | 18.5% | 24.7% | 56.8% |
| 100,000,000 | serial | 38.3% | 17.0% | 44.5% |
| 100,000,000 | parallel | 19.8% | 22.4% | 57.8% |

## Inside binary splitting (100M digits, Malachite)

The tree has 19 merge levels and 524,288 leaves of up to 32 terms. Depth 0 is
the final merge.

| Depth | Merges | Serial summed (ms) | Parallel summed (ms) | Parallel slowest merge (ms) | Largest `q` (bits) |
|---:|---:|---:|---:|---:|---:|
| 0 | 1 | 937.4 | 992.0 | 992.0 | 332,192,883 |
| 1 | 2 | 949.0 | 1,109.5 | 613.8 | 173,517,891 |
| 2 | 4 | 825.7 | 1,088.6 | 289.2 | 87,668,503 |
| 3 | 8 | 737.0 | 1,283.0 | 187.8 | 44,026,102 |
| 4 | 16 | 696.4 | 1,213.2 | 95.9 | 22,057,696 |
| 5–18 | 524,256 | 5,758.3 | 8,823.4 | — | — |
| Leaves | 524,288 | 445.6 | 667.2 | — | — |

Each level costs roughly the same total work, but the top levels have only 1,
2, or 4 merges, so at most that many threads can help, and each merge is one
single-threaded library multiplication. Summing the slowest merge per depth
gives 2.28 s, a lower bound on the merge critical path in the parallel run.
The critical path is the longest chain of merges that must run one after
another: a merge can only start after both merges below it finish, so no
number of threads can make binary splitting faster than that chain.

## Thread scaling (10M digits, Malachite)

| Rayon threads | Binary splitting (ms) | Everything else (ms) | Total (ms) | Speedup |
|---:|---:|---:|---:|---:|
| 1 | 730.3 | 1,246.1 | 1,976.4 | 1.00x |
| 2 | 442.3 | 1,246.3 | 1,688.6 | 1.17x |
| 4 | 329.4 | 1,243.1 | 1,572.5 | 1.26x |
| 6 | 287.3 | 1,232.5 | 1,519.8 | 1.30x |

The non-split phases stay at about 1.24 s regardless of thread count.

## Interpretation and caveats

- **Where to optimize:** decimal conversion and the final division are the
  biggest targets, and both are serial. A divide-and-conquer base conversion
  that splits the number by powers of 10 and converts the halves in parallel
  would attack the largest phase. Merging the division into the conversion
  (or replacing it with a Newton reciprocal) would attack the next one.
  Parallelizing the top-level multiplications themselves would help binary
  splitting.
- **Memory traffic:** the increase in summed merge CPU time under Rayon (47% at
  100M) suggests the cores compete for memory bandwidth and cache. This is
  consistent with the earlier allocation data, but it is an inference from
  timing, not a direct measurement.
- **GMP result:** this is one workload on one AMD Zen 2 laptop. It shows that,
  here, Malachite's multiplication, division, and conversion were faster than
  GMP's for these operand sizes. It should not be generalized to other CPUs or
  operations without measuring them.
- **Noise:** 100M results use 3 repetitions; serial spreads were under 0.5%,
  but one GMP parallel repetition was 7% faster than the other two. The
  machine had 7 GB RAM with swap in use by other processes.
- **Peak memory** was not measured in this experiment. GMP's allocations
  bypass the Rust counting allocator.

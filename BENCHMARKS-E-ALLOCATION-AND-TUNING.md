# e Computation: Corrected Allocation Counts and Tree Tuning

## Summary

- **The old "requested bytes" overstated heap traffic by up to 37%.** It
  added the full new size of every reallocation instead of how much the block
  grew. At 100M digits the corrected figure is **31.5 GB**, against **43.3 GB**
  under the old definition. Allocation event counts and peak heap growth were
  never affected.
- **Reallocations are common.** At 100M digits there were 4.67M fresh
  allocations and 3.68M reallocations, and reallocation growth was 36% of all
  requested bytes.
- **Tree-shape tuning makes no measurable difference.** At 10M digits, 20
  combinations of `--leaf-terms` (8–128) and `--parallel-cutoff` (64–4096)
  all finished within 1,538–1,570 ms, a spread of 2%, which is within run-to-run
  noise. Serial runs with leaf sizes 8–128 stayed within 2,003–2,026 ms. This
  fits the phase profile: binary splitting is only about 20% of the parallel
  run, and its cost is concentrated in the few top-level merges, which these
  parameters do not change.

## Setup

- **Code:** revision `d99fc078` (`Split lib.rs into modules, …`), which adds
  the `--leaf-terms` / `--parallel-cutoff` flags and the corrected allocation
  counters. The buffer-reuse rerun used the same code.
- **Machine:** AMD Ryzen 5 4500U, 6 cores, 7 GB RAM; Linux x86_64.
- **Allocation:** `cargo build --release --features allocation-stats`, then
  `bench-alloc <digits> parallel` once per size (one instrumented run, no
  warm-up). The run reports both definitions, so the comparison below comes
  from the same allocations.
- **Tuning:** uninstrumented `cargo build --release`, then
  `bench 10000000 3 <mode> --leaf-terms <n> --parallel-cutoff <n>`: one
  warm-up and three timed runs per combination; medians shown.
- Raw output: `benchmark-data/allocation-and-tuning/`.

## Why the old count was wrong

A reallocation resizes an existing block. When a buffer grows step by step,
say from 1 to 2 to 4 to 8 KiB, the program asks for 8 KiB of *new* memory in
total: the first 1 KiB plus growth of 1, 2 and 4 KiB. The old counter
recorded each resize as a fresh request of its full new size, so the same
buffer counted as 1 + 2 + 4 + 8 = 15 KiB. Code that builds large values
incrementally, such as decimal conversion appending to a string, was counted
several times over.

The corrected counter records:

- `alloc_bytes`: sizes of fresh allocations;
- `realloc_growth_bytes`: growth of each reallocation (shrinks add nothing);
- `requested_bytes = alloc_bytes + realloc_growth_bytes`;
- `legacy_requested_bytes`: the old definition, for comparison.

A reallocation that moves a block does copy its old contents, so the old
figure is closer to "bytes written by the allocator" in that case. The new
figure answers the question the reports asked: how much new heap memory the
computation requested.

## Allocation cascade (parallel)

| Digits | Fresh allocations | Reallocations | Requested bytes (corrected) | Old definition | Old / corrected | Peak heap growth |
|---:|---:|---:|---:|---:|---:|---:|
| 1,000 | 87 | 34 | 20,572 | 22,748 | 1.11x | 9,753 |
| 10,000 | 702 | 469 | 462,164 | 511,964 | 1.11x | 95,304 |
| 100,000 | 6,892 | 4,458 | 8,127,892 | 8,639,204 | 1.06x | 741,416 |
| 1,000,000 | 54,748 | 37,059 | 177,041,260 | 220,271,828 | 1.24x | 12,985,912 |
| 10,000,000 | 444,992 | 378,546 | 2,504,247,100 | 3,323,171,476 | 1.33x | 125,653,824 |
| 100,000,000 | 4,668,186 | 3,683,999 | 31,547,676,940 | 43,283,050,420 | 1.37x | 1,189,345,640 |

The old-definition values match the buffer-reuse figures in
`BENCHMARKS-E-CASCADE-COMPARISON.md` (for example 43,283,038,948 bytes at 100M),
which confirms the same allocations are being counted.

Corrected requested bytes by operation at 100M digits:

| Operation | Events | Requested bytes |
|---|---:|---:|
| Unscoped runtime | 6 | 11,472 |
| Binary-split leaves | 4,168,263 | 132,552,576 |
| Recursive merges | 1,904,153 | 12,663,584,728 |
| Final arithmetic | 3,349 | 5,268,416,720 |
| Decimal formatting | 2,276,414 | 13,483,111,444 |

## Buffer reuse with corrected bytes (parallel)

`bench-memory <digits> <repetitions> parallel` with `allocation-stats`
(1 repetition at 100K, 10M and 100M; 3 at 1M; allocation counts were identical
across repetitions). Events are allocations plus reallocations.

| Digits | Events, allocating | Events, reuse | Requested bytes, allocating | Requested bytes, reuse | Change | Old definition, allocating → reuse |
|---:|---:|---:|---:|---:|---:|---:|
| 100,000 | 52,913 | 11,344 | 9,275,668 | 8,116,420 | -12.5% | 9,884,068 → 8,627,732 |
| 1,000,000 | 466,322 | 91,807 | 189,359,228 | 177,041,260 | -6.5% | 234,195,500 → 220,271,828 |
| 10,000,000 | 4,182,837 | 823,534 | 2,636,178,012 | 2,504,239,452 | -5.0% | 3,476,229,108 → 3,323,163,828 |
| 100,000,000 | 39,681,781 | 8,352,179 | 33,011,542,860 | 31,547,665,468 | -4.4% | 45,020,814,852 → 43,283,038,948 |

The old-definition and event columns reproduce the earlier report exactly.
Peak heap growth was the same for both strategies at every size.

## Tree tuning at 10M digits (parallel, median ms)

| `--leaf-terms` \ `--parallel-cutoff` | 64 | 256 | 1024 | 4096 |
|---:|---:|---:|---:|---:|
| 8 | 1,561.1 | 1,563.6 | 1,553.6 | 1,555.3 |
| 16 | 1,557.1 | 1,542.6 | 1,538.2 | 1,551.3 |
| 32 (default) | 1,568.3 | 1,553.6 | 1,562.6 | 1,566.1 |
| 64 | 1,538.8 | 1,561.2 | 1,567.9 | 1,569.4 |
| 128 | 1,563.9 | 1,549.6 | 1,551.5 | 1,570.1 |

Serial, by `--leaf-terms`: 8 → 2,024.4 ms; 16 → 2,026.4; 32 → 2,003.4;
64 → 2,009.4; 128 → 2,006.2.

## Caveats

- Three repetitions per tuning cell; differences of 1–2% are within noise.
  The sweep shows that these parameters are not a significant factor at this
  size, not which combination is best.
- The allocation runs are single instrumented runs without a warm-up.
- GMP allocates through the C allocator and is not counted.

# e Computation Cascade: Malachite vs. NTT Multiplication

## Summary

The serial NTT backend was slower than the serial Malachite backend at every
tested precision through 1 million digits. At 1 million digits, NTT took
**5.258 seconds**, about **33.7x** the Malachite median of **0.156 seconds**.
The same was true with parallel binary splitting: at 1 million digits, NTT took
**2.588 seconds**, about **19.9x** Malachite's **0.130 seconds**.
The NTT implementation could not complete 10 million digits: its convolution
requires a transform longer than its configured maximum of 8,388,608 elements.
The same fixed limit makes 100 million digits unsupported, so no NTT timing is
reported for those sizes.

The NTT results are exact. A later check compared the NTT output of this
revision (`b352796`) and of the newer binary-limb revision (`07c5638`) with
y-cruncher's digit file at 1K, 100K, 400K and 1M digits, and every digit
matched. NTT arithmetic is modular integer arithmetic, so unlike the
project's first floating-point FFT (see `benchmark-data/fft-v1/README.md`) it
has no rounding error.

## Serial results

All values are median seconds from three timed runs. “Unsupported” means no
timing was collected because the NTT transform limit prevents that precision.

| Decimal digits | Malachite | NTT | NTT / Malachite |
|---:|---:|---:|---:|
| 1,000 | 0.000113 | 0.002892 | 25.6x slower |
| 10,000 | 0.001973 | 0.023019 | 11.7x slower |
| 100,000 | 0.010783 | 0.316526 | 29.4x slower |
| 1,000,000 | 0.155923 | 5.258158 | 33.7x slower |
| 10,000,000 | 2.115737 | Unsupported | Transform limit |
| 100,000,000 | 28.583403 | Unsupported | Transform limit |

## Parallel results

These runs enable Rayon parallelism for the binary-splitting recursion. The
individual NTT transforms remain single-threaded.

| Decimal digits | Malachite | NTT | NTT / Malachite |
|---:|---:|---:|---:|
| 1,000 | 0.000054 | 0.001546 | 28.6x slower |
| 10,000 | 0.000687 | 0.015438 | 22.5x slower |
| 100,000 | 0.009515 | 0.167910 | 17.6x slower |
| 1,000,000 | 0.129796 | 2.587723 | 19.9x slower |
| 10,000,000 | 1.651240 | Unsupported | Transform limit |
| 100,000,000 | 24.973303 | Unsupported | Transform limit |

## Experiment setup

- **Code under test:** the `ntt-multiplication-benchmark` revision
  `b352796` (`Add NTT multiplication benchmark and e backend`), exported to a
  temporary directory. This is not the current checkout revision. The
  `ntt-multiplication-benchmark` bookmark has since moved to `07c5638` (`Use
  binary limbs for NTT multiplication`), which replaces the decimal-digit
  conversion described below with binary limbs; that revision has not been
  benchmarked.
- **Comparison:** both backends use that same source revision and
  binary-splitting computation, measured with serial and Rayon-parallel
  recursion. This isolates the multiplication backend rather than comparing
  different code generations.
- **Build:** optimized native release build.
- **Precision cascade:** 1K, 10K, 100K, 1M, 10M, and 100M decimal digits.
- **Machine:** AMD Ryzen 5 4500U, 6 cores; Linux x86_64.

For 1K through 1M, a temporary-only `bench-backends <digits> 3 <mode>` harness
ran one warm-up and three timed computations for each backend in both serial
and parallel modes. Both used `compute_e_with_backend`; the mode controls
parallelism in the binary-splitting recursion. Each result was checked against
the known prefix of *e* and a full-result fingerprint shared by the two
backends. Timing includes binary splitting, multiplication, and decimal result
formatting; result validation and printing are outside the timed interval.

For 10M and 100M, the Malachite reference was measured with the revision's
`bench <digits> 3 <mode>` command, which uses the same computation and timing
boundaries. An NTT computation at 10M returned
`NTT supports transform lengths up to 8388608` in both serial and parallel
mode. The NTT convolution rounds its required result length up to a power of
two and rejects lengths above that limit. A 100M-digit computation necessarily
exceeds it as well, so it was not attempted.

## Interpretation and caveats

- This NTT implementation is a prototype, not a result about NTT multiplication
  in general. Its `multiply_natural` path converts Malachite naturals to
  decimal-digit vectors, performs the NTT convolution, then parses the product
  back into a Malachite natural for each multiplication. Those conversions
  and allocations are included in the measured NTT time.
- NTT is substantially slower for the measured full *e* computations, and the
  current transform-size cap prevents the 10M and 100M cases. The timings do
  not isolate the NTT kernel from the rest of the backend.
- The measurements use the NTT bookmark's code for both backends. They should
  not be interpreted as a direct timing comparison against the current
  checkout's Malachite implementation, nor as a general library comparison.

# First version (base 2^15 limbs, floating-point FFT) vs. Malachite

Revision `aed91de` (`main` bookmark): own `BigNat` with 15-bit limbs,
schoolbook multiplication below 96 limbs, `rustfft` f64 FFT above; final
division and decimal conversion through `num-bigint`.

Correctness against y-cruncher's 1,000,000-digit file:

- correct at 10,000 and 100,000 digits;
- bisection: correct up to about 405,859 digits, wrong from at most 409,375;
- at 1,000,000 digits the output first differs at byte 349,964
  (digit ~349,962).

Wall time of the full program (process start to file written), median of 3:

| Digits | FFT v1 (s) | Malachite (s) | Ratio |
|---:|---:|---:|---:|
| 10,000 | 0.005 | 0.002 | 2.5x |
| 100,000 | 0.105 | 0.012 | 8.8x |
| 400,000 | 1.293 | 0.050 | 25.9x |
| 1,000,000 | 6.881 (wrong digits) | 0.130 | 52.9x |

Malachite build: working copy after the module split (`d99fc078`), default
options (parallel). Machine: Ryzen 5 4500U, 6 cores.

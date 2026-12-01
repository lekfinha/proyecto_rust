# proyecto_rust

## Controlled experiments

Build an optimized executable for timing:

```sh
cargo build --release
```

### Multiplication algorithm

`bench-mul` forces schoolbook and FFT multiplication on the same deterministic
operands, validates each product against `num-bigint`, reports per-run timings,
and summarizes their median ratio:

```sh
target/release/e_computation bench-mul 7 32 64 96 128 256 512
```

The first argument is repetitions; the remaining arguments are operand sizes
in base-2^15 limbs. Test a range of sizes to find where FFT becomes beneficial.

### Full computation and heap allocation

The `bench` command measures end-to-end computation and decimal conversion.
Arguments are decimal digits, repetitions, schoolbook/FFT cutoff in limbs,
`serial|parallel`, and `fresh|reuse` FFT scratch buffers:

```sh
target/release/e_computation bench 100000 7 96 parallel fresh
```

Change one factor at a time: sweep the cutoff (for example 48, 96, 192),
compare serial with parallel, or compare fresh with reused FFT buffers. The
last comparison measures whether retaining these FFT work buffers reduces
runtime and allocation pressure; it does not represent every heap allocation
in the program.

For allocation event counts, requested bytes, and starting/peak live heap,
build with the optional counting allocator:

```sh
cargo build --release --features allocation-stats
target/release/e_computation bench 100000 7 96 parallel fresh
```

The counting allocator adds overhead, so use the ordinary release build for
runtime comparisons and the instrumented build for allocation metrics. For
process peak RSS, run the ordinary build under GNU `time`:

```sh
/usr/bin/time -v target/release/e_computation bench 100000 7 96 parallel fresh
```

GNU `time` may be packaged separately from the shell's built-in `time`.
Run configurations sequentially, keep precision and machine settings fixed,
and compare medians. Full-computation runs validate the known leading digits
and repeated-result consistency, not every digit; independently cross-check
full outputs before drawing conclusions at high precision.
use num_bigint::BigUint;
use num_complex::Complex;
use rayon::join;
use rustfft::FftPlanner;
#[cfg(feature = "allocation-stats")]
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::RefCell;
use std::collections::hash_map::DefaultHasher;
use std::env;
use std::fs::File;
use std::hash::{Hash, Hasher};
use std::io::{self, Write};
#[cfg(feature = "allocation-stats")]
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Instant;

const LIMB_BITS: u32 = 15;
const BASE: u64 = 1 << LIMB_BITS;
const LEAF_TERMS: u32 = 32;
const PARALLEL_CUTOFF: u32 = 256;
const DEFAULT_SCHOOLBOOK_LIMIT: usize = 96;
const KNOWN_E_PREFIX: &str = "2.71828182845904523536028747135266249775724709369995";

#[cfg(feature = "allocation-stats")]
struct CountingAllocator;

#[cfg(feature = "allocation-stats")]
#[global_allocator]
static ALLOCATOR: CountingAllocator = CountingAllocator;

#[cfg(feature = "allocation-stats")]
static ALLOCATION_EVENTS: AtomicUsize = AtomicUsize::new(0);
#[cfg(feature = "allocation-stats")]
static REQUESTED_BYTES: AtomicUsize = AtomicUsize::new(0);
#[cfg(feature = "allocation-stats")]
static LIVE_BYTES: AtomicUsize = AtomicUsize::new(0);
#[cfg(feature = "allocation-stats")]
static PEAK_LIVE_BYTES: AtomicUsize = AtomicUsize::new(0);

#[cfg(feature = "allocation-stats")]
unsafe impl GlobalAlloc for CountingAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let pointer = unsafe { System.alloc(layout) };
        if !pointer.is_null() {
            record_allocation(layout.size());
        }
        pointer
    }

    unsafe fn dealloc(&self, pointer: *mut u8, layout: Layout) {
        if !pointer.is_null() {
            LIVE_BYTES.fetch_sub(layout.size(), Ordering::Relaxed);
        }
        unsafe { System.dealloc(pointer, layout) };
    }

    unsafe fn realloc(&self, pointer: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        let new_pointer = unsafe { System.realloc(pointer, layout, new_size) };
        if !new_pointer.is_null() {
            ALLOCATION_EVENTS.fetch_add(1, Ordering::Relaxed);
            REQUESTED_BYTES.fetch_add(new_size, Ordering::Relaxed);
            if new_size >= layout.size() {
                update_peak(
                    LIVE_BYTES.fetch_add(new_size - layout.size(), Ordering::Relaxed) + new_size
                        - layout.size(),
                );
            } else {
                LIVE_BYTES.fetch_sub(layout.size() - new_size, Ordering::Relaxed);
            }
        }
        new_pointer
    }
}

#[cfg(feature = "allocation-stats")]
fn record_allocation(size: usize) {
    ALLOCATION_EVENTS.fetch_add(1, Ordering::Relaxed);
    REQUESTED_BYTES.fetch_add(size, Ordering::Relaxed);
    let live_bytes = LIVE_BYTES.fetch_add(size, Ordering::Relaxed) + size;
    update_peak(live_bytes);
}

#[cfg(feature = "allocation-stats")]
fn update_peak(live_bytes: usize) {
    let mut peak = PEAK_LIVE_BYTES.load(Ordering::Relaxed);
    while live_bytes > peak {
        match PEAK_LIVE_BYTES.compare_exchange_weak(
            peak,
            live_bytes,
            Ordering::Relaxed,
            Ordering::Relaxed,
        ) {
            Ok(_) => break,
            Err(current) => peak = current,
        }
    }
}

#[cfg(feature = "allocation-stats")]
#[derive(Clone, Copy)]
struct AllocationMetrics {
    events: usize,
    requested_bytes: usize,
    starting_live_bytes: usize,
    peak_live_bytes: usize,
}

#[cfg(feature = "allocation-stats")]
fn reset_allocation_metrics() -> usize {
    ALLOCATION_EVENTS.store(0, Ordering::Relaxed);
    REQUESTED_BYTES.store(0, Ordering::Relaxed);
    let current = LIVE_BYTES.load(Ordering::Relaxed);
    PEAK_LIVE_BYTES.store(current, Ordering::Relaxed);
    current
}

#[cfg(feature = "allocation-stats")]
fn read_allocation_metrics(baseline_live_bytes: usize) -> AllocationMetrics {
    AllocationMetrics {
        events: ALLOCATION_EVENTS.load(Ordering::Relaxed),
        requested_bytes: REQUESTED_BYTES.load(Ordering::Relaxed),
        starting_live_bytes: baseline_live_bytes,
        peak_live_bytes: PEAK_LIVE_BYTES.load(Ordering::Relaxed),
    }
}

#[derive(Clone, Copy)]
struct ComputeOptions {
    schoolbook_limit: usize,
    multiplication: Multiplication,
    parallel: bool,
    reuse_fft_buffers: bool,
}

#[derive(Clone, Copy)]
enum Multiplication {
    Automatic,
    Schoolbook,
    Fft,
}

const DEFAULT_OPTIONS: ComputeOptions = ComputeOptions {
    schoolbook_limit: DEFAULT_SCHOOLBOOK_LIMIT,
    multiplication: Multiplication::Automatic,
    parallel: true,
    reuse_fft_buffers: false,
};

#[derive(Default)]
struct FftWorkspace {
    left: Vec<Complex<f64>>,
    right: Vec<Complex<f64>>,
}

thread_local! {
    static FFT_WORKSPACE: RefCell<FftWorkspace> = RefCell::default();
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct BigNat {
    // Little-endian base-2^15 limbs.
    limbs: Vec<u32>,
}

impl BigNat {
    fn zero() -> Self {
        Self { limbs: Vec::new() }
    }

    fn one() -> Self {
        Self { limbs: vec![1] }
    }

    #[cfg(test)]
    fn from_u32(value: u32) -> Self {
        if value == 0 {
            return Self::zero();
        }
        let mut value = value;
        let mut limbs = Vec::new();
        while value != 0 {
            limbs.push(value & (BASE as u32 - 1));
            value >>= LIMB_BITS;
        }
        Self { limbs }
    }

    fn normalize(&mut self) {
        while self.limbs.last() == Some(&0) {
            self.limbs.pop();
        }
    }

    fn add_assign(&mut self, other: &Self) {
        let length = self.limbs.len().max(other.limbs.len());
        self.limbs.resize(length, 0);
        let mut carry = 0u64;
        for i in 0..length {
            let sum =
                self.limbs[i] as u64 + other.limbs.get(i).copied().unwrap_or(0) as u64 + carry;
            self.limbs[i] = (sum % BASE) as u32;
            carry = sum / BASE;
        }
        if carry != 0 {
            self.limbs.push(carry as u32);
        }
    }

    fn mul_small(&self, factor: u32) -> Self {
        if factor == 0 || self.limbs.is_empty() {
            return Self::zero();
        }
        let mut result = Vec::with_capacity(self.limbs.len() + 1);
        let mut carry = 0u64;
        for &limb in &self.limbs {
            let value = limb as u64 * factor as u64 + carry;
            result.push((value % BASE) as u32);
            carry = value / BASE;
        }
        if carry != 0 {
            result.push(carry as u32);
        }
        Self { limbs: result }
    }

    fn mul(&self, other: &Self, options: ComputeOptions) -> Self {
        if self.limbs.is_empty() || other.limbs.is_empty() {
            return Self::zero();
        }
        match options.multiplication {
            Multiplication::Schoolbook => self.mul_schoolbook(other),
            Multiplication::Fft => self.mul_fft(other, options.reuse_fft_buffers),
            Multiplication::Automatic => {
                if self.limbs.len().min(other.limbs.len()) < options.schoolbook_limit {
                    self.mul_schoolbook(other)
                } else {
                    self.mul_fft(other, options.reuse_fft_buffers)
                }
            }
        }
    }

    fn mul_schoolbook(&self, other: &Self) -> Self {
        let mut coefficients = vec![0u64; self.limbs.len() + other.limbs.len()];
        for (i, &left) in self.limbs.iter().enumerate() {
            for (j, &right) in other.limbs.iter().enumerate() {
                coefficients[i + j] += left as u64 * right as u64;
            }
        }
        Self::from_coefficients(coefficients)
    }

    fn mul_fft(&self, other: &Self, reuse_buffers: bool) -> Self {
        if reuse_buffers {
            return FFT_WORKSPACE
                .with(|workspace| workspace.borrow_mut().multiply(&self.limbs, &other.limbs));
        }

        FftWorkspace::default().multiply(&self.limbs, &other.limbs)
    }

    fn from_coefficients(coefficients: Vec<u64>) -> Self {
        let mut limbs = Vec::with_capacity(coefficients.len() + 1);
        let mut carry = 0u64;
        for coefficient in coefficients {
            let value = coefficient + carry;
            limbs.push((value % BASE) as u32);
            carry = value / BASE;
        }
        while carry != 0 {
            limbs.push((carry % BASE) as u32);
            carry /= BASE;
        }
        let mut result = Self { limbs };
        result.normalize();
        result
    }

    fn to_biguint(&self) -> BigUint {
        let mut result = BigUint::default();
        for &limb in self.limbs.iter().rev() {
            result <<= LIMB_BITS;
            result += limb;
        }
        result
    }
}

impl FftWorkspace {
    fn multiply(&mut self, left_limbs: &[u32], right_limbs: &[u32]) -> BigNat {
        let length = (left_limbs.len() + right_limbs.len()).next_power_of_two();
        self.left.resize(length, Complex::new(0.0, 0.0));
        self.right.resize(length, Complex::new(0.0, 0.0));
        self.left.fill(Complex::new(0.0, 0.0));
        self.right.fill(Complex::new(0.0, 0.0));
        for (i, &limb) in left_limbs.iter().enumerate() {
            self.left[i].re = limb as f64;
        }
        for (i, &limb) in right_limbs.iter().enumerate() {
            self.right[i].re = limb as f64;
        }

        let mut planner = FftPlanner::<f64>::new();
        let forward = planner.plan_fft_forward(length);
        let inverse = planner.plan_fft_inverse(length);
        forward.process(&mut self.left);
        forward.process(&mut self.right);
        for (left, right) in self.left.iter_mut().zip(&self.right) {
            *left *= *right;
        }
        inverse.process(&mut self.left);

        let coefficients = self
            .left
            .iter()
            .map(|value| (value.re / length as f64).round() as u64)
            .collect();
        let result = BigNat::from_coefficients(coefficients);
        self.left.clear();
        self.right.clear();
        result
    }
}

fn binary_split(a: u32, b: u32, options: ComputeOptions) -> (BigNat, BigNat) {
    if b - a <= LEAF_TERMS {
        let mut p = BigNat::zero();
        let mut q = BigNat::one();
        for k in (a + 1)..=b {
            p = p.mul_small(k);
            p.add_assign(&BigNat::one());
            q = q.mul_small(k);
        }
        return (p, q);
    }

    let middle = (a + b) / 2;
    let ((left_p, left_q), (right_p, right_q)) = if options.parallel && b - a >= PARALLEL_CUTOFF {
        join(
            || binary_split(a, middle, options),
            || binary_split(middle, b, options),
        )
    } else {
        (
            binary_split(a, middle, options),
            binary_split(middle, b, options),
        )
    };

    let mut p = left_p.mul(&right_q, options);
    p.add_assign(&right_p);
    let q = left_q.mul(&right_q, options);
    (p, q)
}

fn terms_needed(digits: usize) -> u32 {
    let target = digits as f64 * std::f64::consts::LN_10;
    let mut factorial_log = 0.0;
    let mut n = 1u32;
    while factorial_log < target {
        n += 1;
        factorial_log += (n as f64).ln();
    }
    n
}

fn compute_e(digits: usize) -> String {
    compute_e_with_options(digits, DEFAULT_OPTIONS)
}

fn compute_e_with_options(digits: usize, options: ComputeOptions) -> String {
    let n = terms_needed(digits + 16);
    let (p, q) = binary_split(0, n, options);
    let numerator = p.to_biguint() + q.to_biguint();
    let denominator = q.to_biguint();
    let scale = BigUint::from(10u32).pow(digits as u32);
    let scaled = numerator * scale / denominator;
    let mut text = scaled.to_str_radix(10);
    if text.len() <= digits {
        let zeros = "0".repeat(digits + 1 - text.len());
        text = zeros + &text;
    }
    let split = text.len() - digits;
    format!("{}.{}", &text[..split], &text[split..])
}

fn main() -> io::Result<()> {
    let mut args = env::args().skip(1);
    let first = args.next();
    if first.as_deref() == Some("bench") {
        return run_benchmark(args);
    }
    if first.as_deref() == Some("bench-e") {
        return run_e_experiment_matrix(args);
    }
    let digits = first
        .map(|value| value.parse::<usize>())
        .transpose()
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "digits must be an integer"))?
        .unwrap_or(100);
    let output_path = args.next();

    if digits == 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "digits must be greater than zero",
        ));
    }
    if digits > 1_000_000_000 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "the maximum supported precision is 1,000,000,000 digits",
        ));
    }

    let value = compute_e(digits);
    match output_path {
        Some(path) => File::create(path)?.write_all(value.as_bytes())?,
        None => println!("{value}"),
    }
    Ok(())
}

fn run_benchmark(mut args: impl Iterator<Item = String>) -> io::Result<()> {
    let digits = parse_benchmark_arg(args.next(), "digits")?;
    let repetitions = parse_benchmark_arg(args.next(), "repetitions")?;
    let schoolbook_limit = parse_benchmark_arg(args.next(), "schoolbook-limit")?;
    let parallel = match args.next().as_deref() {
        Some("serial") => false,
        Some("parallel") => true,
        _ => return Err(invalid_benchmark_args()),
    };
    let reuse_fft_buffers = match args.next().as_deref() {
        Some("fresh") => false,
        Some("reuse") => true,
        _ => return Err(invalid_benchmark_args()),
    };
    if args.next().is_some()
        || digits == 0
        || digits > 1_000_000_000
        || repetitions == 0
        || repetitions > 100
        || schoolbook_limit == 0
    {
        return Err(invalid_benchmark_args());
    }

    let options = ComputeOptions {
        schoolbook_limit,
        multiplication: Multiplication::Automatic,
        parallel,
        reuse_fft_buffers,
    };

    // Warm up the same configuration, then measure only computation and formatting.
    let expected = compute_e_with_options(digits, options);
    if !matches_known_prefix(&expected) {
        return Err(io::Error::other(
            "benchmark result does not match the known prefix of e",
        ));
    }
    drop(expected);

    #[cfg(feature = "allocation-stats")]
    println!(
        "digits,repetition,mul_cutoff,parallel,fft_buffers,elapsed_ms,alloc_events,requested_bytes,starting_live_bytes,peak_live_bytes"
    );
    #[cfg(not(feature = "allocation-stats"))]
    println!("digits,repetition,mul_cutoff,parallel,fft_buffers,elapsed_ms");
    let mut reference = None;
    let mut timings = Vec::with_capacity(repetitions);
    for repetition in 1..=repetitions {
        #[cfg(feature = "allocation-stats")]
        let allocation_baseline = reset_allocation_metrics();
        let start = Instant::now();
        let result = compute_e_with_options(digits, options);
        let elapsed_ms = start.elapsed().as_secs_f64() * 1_000.0;
        timings.push(elapsed_ms);
        #[cfg(feature = "allocation-stats")]
        let metrics = read_allocation_metrics(allocation_baseline);
        if !matches_known_prefix(&result) {
            return Err(io::Error::other(
                "benchmark result does not match the known prefix of e",
            ));
        }
        let mut hasher = DefaultHasher::new();
        result.hash(&mut hasher);
        let fingerprint = (result.len(), hasher.finish());
        if let Some(expected) = reference {
            if expected != fingerprint {
                return Err(io::Error::other(
                    "benchmark repetitions produced different results",
                ));
            }
        } else {
            reference = Some(fingerprint);
        }
        #[cfg(feature = "allocation-stats")]
        println!(
            "{digits},{repetition},{schoolbook_limit},{},{},{elapsed_ms:.3},{},{},{},{}",
            if parallel { "parallel" } else { "serial" },
            if reuse_fft_buffers { "reuse" } else { "fresh" },
            metrics.events,
            metrics.requested_bytes,
            metrics.starting_live_bytes,
            metrics.peak_live_bytes,
        );
        #[cfg(not(feature = "allocation-stats"))]
        println!(
            "{digits},{repetition},{schoolbook_limit},{},{},{elapsed_ms:.3}",
            if parallel { "parallel" } else { "serial" },
            if reuse_fft_buffers { "reuse" } else { "fresh" },
        );
    }
    println!(
        "# median compute time for {digits} digits: {:.3} ms",
        median(timings)
    );
    Ok(())
}

fn run_e_experiment_matrix(mut args: impl Iterator<Item = String>) -> io::Result<()> {
    let digits = parse_benchmark_arg(args.next(), "digits")?;
    let repetitions = parse_benchmark_arg(args.next(), "repetitions")?;
    if args.next().is_some()
        || digits == 0
        || digits > 1_000_000_000
        || repetitions == 0
        || repetitions > 100
    {
        return Err(invalid_e_matrix_args());
    }

    let baseline = ComputeOptions {
        parallel: false,
        ..DEFAULT_OPTIONS
    };
    let configurations = [
        ("auto-cutoff-96", baseline),
        (
            "auto-cutoff-256",
            ComputeOptions {
                schoolbook_limit: 256,
                ..baseline
            },
        ),
        (
            "auto-cutoff-512",
            ComputeOptions {
                schoolbook_limit: 512,
                ..baseline
            },
        ),
        (
            "auto-cutoff-1024",
            ComputeOptions {
                schoolbook_limit: 1024,
                ..baseline
            },
        ),
        (
            "auto-cutoff-96-reuse",
            ComputeOptions {
                reuse_fft_buffers: true,
                ..baseline
            },
        ),
        (
            "auto-cutoff-96-parallel",
            ComputeOptions {
                parallel: true,
                ..baseline
            },
        ),
        (
            "forced-schoolbook",
            ComputeOptions {
                multiplication: Multiplication::Schoolbook,
                ..baseline
            },
        ),
        (
            "forced-fft",
            ComputeOptions {
                multiplication: Multiplication::Fft,
                ..baseline
            },
        ),
    ];

    #[cfg(feature = "allocation-stats")]
    println!("digits,configuration,repetition,elapsed_ms,alloc_events,requested_bytes");
    #[cfg(not(feature = "allocation-stats"))]
    println!("digits,configuration,repetition,elapsed_ms");

    let mut baseline_fingerprint = None;
    let mut baseline_median = None;
    for (name, options) in configurations {
        let warmup = compute_e_with_options(digits, options);
        if !matches_known_prefix(&warmup) {
            return Err(io::Error::other(format!(
                "{name} did not match the known prefix of e"
            )));
        }
        let fingerprint = result_fingerprint(&warmup);
        if let Some(expected) = baseline_fingerprint {
            if expected != fingerprint {
                return Err(io::Error::other(format!(
                    "{name} produced a different result from the baseline configuration"
                )));
            }
        } else {
            baseline_fingerprint = Some(fingerprint);
        }
        drop(warmup);

        let mut timings = Vec::with_capacity(repetitions);
        for repetition in 1..=repetitions {
            #[cfg(feature = "allocation-stats")]
            let allocation_baseline = reset_allocation_metrics();
            let start = Instant::now();
            let result = compute_e_with_options(digits, options);
            let elapsed_ms = start.elapsed().as_secs_f64() * 1_000.0;
            #[cfg(feature = "allocation-stats")]
            let metrics = read_allocation_metrics(allocation_baseline);
            if !matches_known_prefix(&result)
                || result_fingerprint(&result) != baseline_fingerprint.expect("baseline warmed")
            {
                return Err(io::Error::other(format!(
                    "{name} produced an invalid or inconsistent result"
                )));
            }
            timings.push(elapsed_ms);
            #[cfg(feature = "allocation-stats")]
            println!(
                "{digits},{name},{repetition},{elapsed_ms:.3},{},{}",
                metrics.events, metrics.requested_bytes,
            );
            #[cfg(not(feature = "allocation-stats"))]
            println!("{digits},{name},{repetition},{elapsed_ms:.3}");
        }

        let median_ms = median(timings);
        let baseline_ms = *baseline_median.get_or_insert(median_ms);
        let _change_pct = (median_ms / baseline_ms - 1.0) * 100.0;
        #[cfg(feature = "allocation-stats")]
        println!(
            "# {name}: instrumented median {median_ms:.3} ms; use uninstrumented build for timing comparisons"
        );
        #[cfg(not(feature = "allocation-stats"))]
        println!(
            "# {name}: median {median_ms:.3} ms; change vs auto-cutoff-96 serial fresh {_change_pct:+.2}%"
        );
    }
    Ok(())
}

fn median(mut values: Vec<f64>) -> f64 {
    values.sort_by(f64::total_cmp);
    let middle = values.len() / 2;
    if values.len() % 2 == 0 {
        (values[middle - 1] + values[middle]) / 2.0
    } else {
        values[middle]
    }
}

fn result_fingerprint(result: &str) -> (usize, u64) {
    let mut hasher = DefaultHasher::new();
    result.hash(&mut hasher);
    (result.len(), hasher.finish())
}

fn matches_known_prefix(result: &str) -> bool {
    result.starts_with(&KNOWN_E_PREFIX[..KNOWN_E_PREFIX.len().min(result.len())])
}

fn parse_benchmark_arg(value: Option<String>, name: &str) -> io::Result<usize> {
    value
        .ok_or_else(invalid_benchmark_args)?
        .parse::<usize>()
        .map_err(|_| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("benchmark {name} must be a positive integer"),
            )
        })
}

fn invalid_benchmark_args() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidInput,
        "usage: e_computation bench <digits> <repetitions> <schoolbook-limit> <serial|parallel> <fresh|reuse>",
    )
}

fn invalid_e_matrix_args() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidInput,
        "usage: e_computation bench-e <digits> <repetitions>",
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn multiplication_matches_small_integer_arithmetic() {
        for left in 0..500u32 {
            for right in 0..500u32 {
                let actual = BigNat::from_u32(left).mul(&BigNat::from_u32(right), DEFAULT_OPTIONS);
                let expected = BigUint::from(left) * BigUint::from(right);
                assert_eq!(actual.to_biguint(), expected);
            }
        }
    }

    #[test]
    fn fft_multiplication_matches_exact_arithmetic() {
        let mut left = BigNat::one();
        let mut right = BigNat::one();
        for i in 1..=400 {
            left = left.mul_small(i);
            right = right.mul_small(401 - i);
        }
        let actual = left.mul(&right, DEFAULT_OPTIONS).to_biguint();
        let expected = left.to_biguint() * right.to_biguint();
        assert_eq!(actual, expected);
    }

    #[test]
    fn forced_multiplication_algorithms_match_exact_arithmetic() {
        let mut left = BigNat::one();
        let mut right = BigNat::one();
        for factor in 1..=300 {
            left = left.mul_small(factor);
            right = right.mul_small(301 - factor);
        }
        let expected = left.to_biguint() * right.to_biguint();
        for multiplication in [Multiplication::Schoolbook, Multiplication::Fft] {
            let options = ComputeOptions {
                multiplication,
                ..DEFAULT_OPTIONS
            };
            assert_eq!(left.mul(&right, options).to_biguint(), expected);
        }
    }

    #[test]
    fn binary_split_produces_digits_of_e() {
        assert_eq!(&compute_e(20), "2.71828182845904523536");
    }

    #[test]
    fn reused_fft_buffers_match_fresh_buffers() {
        let mut left = BigNat::one();
        let mut right = BigNat::one();
        for i in 1..=400 {
            left = left.mul_small(i);
            right = right.mul_small(401 - i);
        }
        let fresh = left.mul(&right, DEFAULT_OPTIONS).to_biguint();
        let reused = left
            .mul(
                &right,
                ComputeOptions {
                    reuse_fft_buffers: true,
                    ..DEFAULT_OPTIONS
                },
            )
            .to_biguint();
        assert_eq!(fresh, reused);
    }

    #[test]
    fn reused_fft_buffers_handle_different_sizes() {
        let options = ComputeOptions {
            schoolbook_limit: 1,
            reuse_fft_buffers: true,
            ..DEFAULT_OPTIONS
        };
        for factors in [120, 400, 180, 700] {
            let mut value = BigNat::one();
            for factor in 1..=factors {
                value = value.mul_small(factor);
            }
            let expected = value.to_biguint();
            assert_eq!(
                value.mul(&value, options).to_biguint(),
                &expected * &expected
            );
        }
    }
}

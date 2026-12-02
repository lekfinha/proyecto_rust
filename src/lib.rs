use malachite::Natural;
use malachite::base::num::arithmetic::traits::Pow;
#[cfg(test)]
use num_bigint::BigUint;
use rayon::join;
#[cfg(feature = "allocation-stats")]
use std::alloc::{GlobalAlloc, Layout, System};
#[cfg(feature = "allocation-stats")]
use std::cell::Cell;
use std::collections::hash_map::DefaultHasher;
use std::env;
use std::fs::File;
use std::hash::{Hash, Hasher};
use std::io::{self, Write};
#[cfg(feature = "allocation-stats")]
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Instant;
#[cfg(target_arch = "wasm32")]
use wasm_bindgen::prelude::*;
#[cfg(target_arch = "wasm32")]
pub use wasm_bindgen_rayon::init_thread_pool;

const LEAF_TERMS: u32 = 32;
const PARALLEL_CUTOFF: u32 = 256;
const KNOWN_E_PREFIX: &str = "2.71828182845904523536028747135266249775724709369995";
#[cfg(feature = "allocation-stats")]
const ALLOCATION_CATEGORIES: [AllocationCategory; 5] = [
    AllocationCategory::Unscoped,
    AllocationCategory::BinarySplitLeaf,
    AllocationCategory::BinarySplitMerge,
    AllocationCategory::FinalArithmetic,
    AllocationCategory::Formatting,
];

#[derive(Clone, Copy)]
#[repr(usize)]
enum AllocationCategory {
    #[cfg(feature = "allocation-stats")]
    Unscoped,
    BinarySplitLeaf,
    BinarySplitMerge,
    FinalArithmetic,
    Formatting,
}

impl AllocationCategory {
    #[cfg(feature = "allocation-stats")]
    fn name(self) -> &'static str {
        match self {
            #[cfg(feature = "allocation-stats")]
            Self::Unscoped => "unscoped_runtime",
            Self::BinarySplitLeaf => "binary_split_leaf_arithmetic",
            Self::BinarySplitMerge => "recursive_merge_arithmetic",
            Self::FinalArithmetic => "final_arithmetic",
            Self::Formatting => "decimal_formatting",
        }
    }
}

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
static CATEGORY_ALLOCATION_EVENTS: [AtomicUsize; ALLOCATION_CATEGORIES.len()] =
    [const { AtomicUsize::new(0) }; ALLOCATION_CATEGORIES.len()];
#[cfg(feature = "allocation-stats")]
static CATEGORY_REQUESTED_BYTES: [AtomicUsize; ALLOCATION_CATEGORIES.len()] =
    [const { AtomicUsize::new(0) }; ALLOCATION_CATEGORIES.len()];

#[cfg(feature = "allocation-stats")]
thread_local! {
    static CURRENT_ALLOCATION_CATEGORY: Cell<AllocationCategory> =
        const { Cell::new(AllocationCategory::Unscoped) };
}

#[cfg(feature = "allocation-stats")]
struct AllocationScope(AllocationCategory);

#[cfg(not(feature = "allocation-stats"))]
struct AllocationScope;

#[cfg(feature = "allocation-stats")]
impl AllocationScope {
    fn new(category: AllocationCategory) -> Self {
        let previous = CURRENT_ALLOCATION_CATEGORY.with(|current| current.replace(category));
        Self(previous)
    }
}

#[cfg(not(feature = "allocation-stats"))]
impl AllocationScope {
    fn new(_category: AllocationCategory) -> Self {
        Self
    }
}

#[cfg(feature = "allocation-stats")]
impl Drop for AllocationScope {
    fn drop(&mut self) {
        let _ = CURRENT_ALLOCATION_CATEGORY.try_with(|current| current.set(self.0));
    }
}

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
            record_reallocation(new_size);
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
    record_category_allocation(size);
    let live_bytes = LIVE_BYTES.fetch_add(size, Ordering::Relaxed) + size;
    update_peak(live_bytes);
}

#[cfg(feature = "allocation-stats")]
fn record_reallocation(size: usize) {
    ALLOCATION_EVENTS.fetch_add(1, Ordering::Relaxed);
    REQUESTED_BYTES.fetch_add(size, Ordering::Relaxed);
    record_category_allocation(size);
}

#[cfg(feature = "allocation-stats")]
fn record_category_allocation(size: usize) {
    let category = CURRENT_ALLOCATION_CATEGORY
        .try_with(|current| current.get() as usize)
        .unwrap_or(AllocationCategory::Unscoped as usize);
    CATEGORY_ALLOCATION_EVENTS[category].fetch_add(1, Ordering::Relaxed);
    CATEGORY_REQUESTED_BYTES[category].fetch_add(size, Ordering::Relaxed);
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
    category_events: [usize; ALLOCATION_CATEGORIES.len()],
    category_requested_bytes: [usize; ALLOCATION_CATEGORIES.len()],
}

#[cfg(feature = "allocation-stats")]
fn reset_allocation_metrics() -> usize {
    ALLOCATION_EVENTS.store(0, Ordering::Relaxed);
    REQUESTED_BYTES.store(0, Ordering::Relaxed);
    for counter in &CATEGORY_ALLOCATION_EVENTS {
        counter.store(0, Ordering::Relaxed);
    }
    for counter in &CATEGORY_REQUESTED_BYTES {
        counter.store(0, Ordering::Relaxed);
    }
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
        category_events: std::array::from_fn(|index| {
            CATEGORY_ALLOCATION_EVENTS[index].load(Ordering::Relaxed)
        }),
        category_requested_bytes: std::array::from_fn(|index| {
            CATEGORY_REQUESTED_BYTES[index].load(Ordering::Relaxed)
        }),
    }
}

#[derive(Clone, Copy)]
struct ComputeOptions {
    parallel: bool,
    reuse_leaf_buffers: bool,
}

const DEFAULT_OPTIONS: ComputeOptions = ComputeOptions {
    parallel: true,
    reuse_leaf_buffers: true,
};

#[derive(Clone, Debug, Eq, PartialEq)]
struct BigNat(Natural);

impl BigNat {
    fn zero() -> Self {
        Self(Natural::from(0u32))
    }

    fn one() -> Self {
        Self(Natural::from(1u32))
    }

    #[cfg(test)]
    fn from_u32(value: u32) -> Self {
        Self(Natural::from(value))
    }

    fn add_assign(&mut self, other: &Self) {
        self.0 += &other.0;
    }

    fn mul_small(&self, factor: u32) -> Self {
        Self(&self.0 * Natural::from(factor))
    }

    fn mul_small_assign(&mut self, factor: u32) {
        self.0 *= Natural::from(factor);
    }

    fn add_one_assign(&mut self) {
        self.0 += Natural::from(1u32);
    }

    fn mul(&self, other: &Self) -> Self {
        Self(&self.0 * &other.0)
    }

    #[cfg(test)]
    fn to_biguint(&self) -> BigUint {
        self.0
            .to_string()
            .parse()
            .expect("Natural decimal conversion")
    }
}

fn binary_split(a: u32, b: u32, options: ComputeOptions) -> (BigNat, BigNat) {
    if b - a <= LEAF_TERMS {
        let _allocation_scope = AllocationScope::new(AllocationCategory::BinarySplitLeaf);
        let mut p = BigNat::zero();
        let mut q = BigNat::one();
        for k in (a + 1)..=b {
            if options.reuse_leaf_buffers {
                p.mul_small_assign(k);
                p.add_one_assign();
                q.mul_small_assign(k);
            } else {
                p = p.mul_small(k);
                p.add_assign(&BigNat::one());
                q = q.mul_small(k);
            }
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

    let _allocation_scope = AllocationScope::new(AllocationCategory::BinarySplitMerge);
    let mut p = left_p.mul(&right_q);
    p.add_assign(&right_p);
    let q = left_q.mul(&right_q);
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

#[cfg(target_arch = "wasm32")]
const MAX_BROWSER_DIGITS: u32 = 1_000_000;

#[cfg(target_arch = "wasm32")]
#[wasm_bindgen]
pub fn compute_e_browser(digits: u32) -> Result<String, JsValue> {
    if !(1..=MAX_BROWSER_DIGITS).contains(&digits) {
        return Err(JsValue::from_str("digits must be between 1 and 1,000,000"));
    }

    Ok(compute_e_with_options(digits as usize, DEFAULT_OPTIONS))
}

fn compute_e_with_options(digits: usize, options: ComputeOptions) -> String {
    let n = terms_needed(digits + 16);
    let (p, q) = binary_split(0, n, options);
    let scaled = {
        let _allocation_scope = AllocationScope::new(AllocationCategory::FinalArithmetic);
        let numerator = &p.0 + &q.0;
        let denominator = q.0;
        let scale = Natural::from(10u32).pow(digits as u64);
        numerator * scale / denominator
    };
    let _allocation_scope = AllocationScope::new(AllocationCategory::Formatting);
    let mut text = scaled.to_string();
    if text.len() <= digits {
        let zeros = "0".repeat(digits + 1 - text.len());
        text = zeros + &text;
    }
    let split = text.len() - digits;
    format!("{}.{}", &text[..split], &text[split..])
}

pub fn run_cli() -> io::Result<()> {
    let mut args = env::args().skip(1);
    let first = args.next();
    if first.as_deref() == Some("bench") {
        return run_benchmark(args);
    }
    if first.as_deref() == Some("bench-e") {
        return run_e_experiment_matrix(args);
    }
    if first.as_deref() == Some("bench-alloc") {
        return run_allocation_profile(args);
    }
    if first.as_deref() == Some("bench-memory") {
        return run_memory_benchmark(args);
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
        None => print!("{value}"),
    }
    Ok(())
}

fn run_benchmark(mut args: impl Iterator<Item = String>) -> io::Result<()> {
    let digits = parse_benchmark_arg(args.next(), "digits")?;
    let repetitions = parse_benchmark_arg(args.next(), "repetitions")?;
    let parallel = match args.next().as_deref() {
        Some("serial") => false,
        Some("parallel") => true,
        _ => return Err(invalid_benchmark_args()),
    };
    if args.next().is_some()
        || digits == 0
        || digits > 1_000_000_000
        || repetitions == 0
        || repetitions > 100
    {
        return Err(invalid_benchmark_args());
    }

    let options = ComputeOptions {
        parallel,
        reuse_leaf_buffers: DEFAULT_OPTIONS.reuse_leaf_buffers,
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
        "digits,repetition,parallel,elapsed_ms,alloc_events,requested_bytes,starting_live_bytes,peak_live_bytes"
    );
    #[cfg(not(feature = "allocation-stats"))]
    println!("digits,repetition,parallel,elapsed_ms");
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
            "{digits},{repetition},{},{elapsed_ms:.3},{},{},{},{}",
            if parallel { "parallel" } else { "serial" },
            metrics.events,
            metrics.requested_bytes,
            metrics.starting_live_bytes,
            metrics.peak_live_bytes,
        );
        #[cfg(not(feature = "allocation-stats"))]
        println!(
            "{digits},{repetition},{},{elapsed_ms:.3}",
            if parallel { "parallel" } else { "serial" },
        );
    }
    println!(
        "# median compute time for {digits} digits: {:.3} ms",
        median(timings)
    );
    Ok(())
}

fn run_allocation_profile(args: impl Iterator<Item = String>) -> io::Result<()> {
    #[cfg(not(feature = "allocation-stats"))]
    {
        let _ = args;
        return Err(io::Error::other(
            "bench-alloc requires a build with --features allocation-stats",
        ));
    }

    #[cfg(feature = "allocation-stats")]
    {
        let mut args = args;
        let digits = parse_benchmark_arg(args.next(), "digits")?;
        let parallel = match args.next().as_deref() {
            Some("serial") => false,
            Some("parallel") => true,
            _ => return Err(invalid_allocation_profile_args()),
        };
        if args.next().is_some() || digits == 0 || digits > 1_000_000_000 {
            return Err(invalid_allocation_profile_args());
        }

        let options = ComputeOptions {
            parallel,
            reuse_leaf_buffers: DEFAULT_OPTIONS.reuse_leaf_buffers,
        };
        let allocation_baseline = reset_allocation_metrics();
        let start = Instant::now();
        let result = compute_e_with_options(digits, options);
        let elapsed_ms = start.elapsed().as_secs_f64() * 1_000.0;
        let metrics = read_allocation_metrics(allocation_baseline);
        if !matches_known_prefix(&result) {
            return Err(io::Error::other(
                "allocation profile result does not match the known prefix of e",
            ));
        }

        let mode = if parallel { "parallel" } else { "serial" };
        println!(
            "digits={digits},mode={mode},elapsed_ms={elapsed_ms:.3},total_alloc_events={},total_requested_bytes={},starting_live_bytes={},peak_live_bytes={},peak_growth_bytes={}",
            metrics.events,
            metrics.requested_bytes,
            metrics.starting_live_bytes,
            metrics.peak_live_bytes,
            metrics
                .peak_live_bytes
                .saturating_sub(metrics.starting_live_bytes),
        );
        println!("category,alloc_events,requested_bytes");
        for (index, category) in ALLOCATION_CATEGORIES.iter().enumerate() {
            println!(
                "{},{},{}",
                category.name(),
                metrics.category_events[index],
                metrics.category_requested_bytes[index],
            );
        }
        println!(
            "# Malachite arithmetic is scoped by operation; unscoped_runtime includes Rayon/runtime allocations"
        );
        Ok(())
    }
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
        reuse_leaf_buffers: DEFAULT_OPTIONS.reuse_leaf_buffers,
    };
    let configurations = [
        ("malachite-serial", baseline),
        (
            "malachite-parallel",
            ComputeOptions {
                parallel: true,
                reuse_leaf_buffers: DEFAULT_OPTIONS.reuse_leaf_buffers,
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
            "# {name}: median {median_ms:.3} ms; change vs malachite-serial {_change_pct:+.2}%"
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

fn run_memory_benchmark(mut args: impl Iterator<Item = String>) -> io::Result<()> {
    let digits = parse_benchmark_arg(args.next(), "digits")?;
    let repetitions = parse_benchmark_arg(args.next(), "repetitions")?;
    let parallel = match args.next().as_deref() {
        Some("serial") => false,
        Some("parallel") => true,
        _ => return Err(invalid_memory_benchmark_args()),
    };
    if args.next().is_some()
        || digits == 0
        || digits > 1_000_000_000
        || repetitions == 0
        || repetitions > 100
    {
        return Err(invalid_memory_benchmark_args());
    }

    #[cfg(feature = "allocation-stats")]
    println!(
        "digits,strategy,repetition,elapsed_ms,alloc_events,requested_bytes,peak_growth_bytes"
    );
    #[cfg(not(feature = "allocation-stats"))]
    println!("digits,strategy,repetition,elapsed_ms");

    let mut expected_fingerprint = None;
    let mut medians = Vec::with_capacity(2);
    for (name, reuse_leaf_buffers) in [("allocating", false), ("buffer-reuse", true)] {
        let options = ComputeOptions {
            parallel,
            reuse_leaf_buffers,
        };
        let warmup = compute_e_with_options(digits, options);
        if !matches_known_prefix(&warmup) {
            return Err(io::Error::other(format!(
                "{name} strategy did not match the known prefix of e"
            )));
        }
        let fingerprint = result_fingerprint(&warmup);
        if let Some(expected) = expected_fingerprint {
            if expected != fingerprint {
                return Err(io::Error::other(
                    "memory strategies produced different results",
                ));
            }
        } else {
            expected_fingerprint = Some(fingerprint);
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
                || result_fingerprint(&result) != expected_fingerprint.expect("warm-up ran")
            {
                return Err(io::Error::other(format!(
                    "{name} strategy produced an invalid or inconsistent result"
                )));
            }
            timings.push(elapsed_ms);
            #[cfg(feature = "allocation-stats")]
            println!(
                "{digits},{name},{repetition},{elapsed_ms:.3},{},{},{}",
                metrics.events,
                metrics.requested_bytes,
                metrics
                    .peak_live_bytes
                    .saturating_sub(metrics.starting_live_bytes),
            );
            #[cfg(not(feature = "allocation-stats"))]
            println!("{digits},{name},{repetition},{elapsed_ms:.3}");
        }
        let median_ms = median(timings);
        medians.push((name, median_ms));
        println!("# {name} median: {median_ms:.3} ms");
    }
    let change_pct = (medians[1].1 / medians[0].1 - 1.0) * 100.0;
    println!("# buffer-reuse change vs allocating: {change_pct:+.2}%");
    Ok(())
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
        "usage: e_computation bench <digits> <repetitions> <serial|parallel>",
    )
}

#[cfg(feature = "allocation-stats")]
fn invalid_allocation_profile_args() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidInput,
        "usage: e_computation bench-alloc <digits> <serial|parallel>",
    )
}

fn invalid_memory_benchmark_args() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidInput,
        "usage: e_computation bench-memory <digits> <repetitions> <serial|parallel>",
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
                let actual = BigNat::from_u32(left)
                    .mul(&BigNat::from_u32(right))
                    .to_biguint();
                let expected = BigUint::from(left) * BigUint::from(right);
                assert_eq!(actual, expected);
            }
        }
    }

    #[test]
    fn malachite_multiplication_matches_num_bigint_for_large_values() {
        let mut left = BigNat::one();
        let mut right = BigNat::one();
        for i in 1..=400 {
            left = left.mul_small(i);
            right = right.mul_small(401 - i);
        }
        let actual = left.mul(&right).to_biguint();
        let expected = left.to_biguint() * right.to_biguint();
        assert_eq!(actual, expected);
    }

    #[test]
    fn binary_split_produces_digits_of_e() {
        assert_eq!(&compute_e(20), "2.71828182845904523536");
    }

    #[test]
    fn leaf_buffer_reuse_preserves_the_computed_result() {
        for digits in [100, 1_000] {
            let allocating = compute_e_with_options(
                digits,
                ComputeOptions {
                    parallel: false,
                    reuse_leaf_buffers: false,
                },
            );
            let reused = compute_e_with_options(
                digits,
                ComputeOptions {
                    parallel: false,
                    reuse_leaf_buffers: true,
                },
            );
            assert_eq!(reused, allocating);
        }
    }

    #[test]
    fn serial_and_parallel_binary_splitting_match() {
        let serial = compute_e_with_options(
            100,
            ComputeOptions {
                parallel: false,
                reuse_leaf_buffers: DEFAULT_OPTIONS.reuse_leaf_buffers,
            },
        );
        let parallel = compute_e_with_options(
            100,
            ComputeOptions {
                parallel: true,
                reuse_leaf_buffers: DEFAULT_OPTIONS.reuse_leaf_buffers,
            },
        );
        assert_eq!(serial, parallel);
    }
}

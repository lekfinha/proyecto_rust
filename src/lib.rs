use malachite::Natural;
use malachite::base::num::arithmetic::traits::Pow;
use malachite::base::num::logic::traits::SignificantBits;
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
use std::sync::atomic::{AtomicU64, Ordering as AtomicOrdering};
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

/// Arbitrary-precision natural-number operations used by the computation.
///
/// Every backend runs the same binary-splitting and final-arithmetic code, so a
/// timing difference between backends is a difference in the arithmetic
/// library (multiplication, division, and decimal conversion), not in the
/// algorithm that drives it.
trait Backend: Sized + Send {
    fn zero() -> Self;
    fn one() -> Self;
    fn add_assign(&mut self, other: &Self);
    fn mul_small(&self, factor: u32) -> Self;
    fn mul_small_assign(&mut self, factor: u32);
    fn add_one_assign(&mut self);
    fn mul(&self, other: &Self) -> Self;
    fn add(&self, other: &Self) -> Self;
    fn pow10(exponent: u64) -> Self;
    fn into_mul(self, other: Self) -> Self;
    fn into_div(self, other: Self) -> Self;
    fn to_decimal(&self) -> String;
    fn bits(&self) -> u64;
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum BackendKind {
    Malachite,
    #[cfg(feature = "gmp")]
    Gmp,
}

impl BackendKind {
    fn name(self) -> &'static str {
        match self {
            Self::Malachite => "malachite",
            #[cfg(feature = "gmp")]
            Self::Gmp => "gmp",
        }
    }

    fn available() -> &'static [BackendKind] {
        &[
            Self::Malachite,
            #[cfg(feature = "gmp")]
            Self::Gmp,
        ]
    }

    fn parse(value: &str) -> io::Result<Self> {
        match value {
            "malachite" => Ok(Self::Malachite),
            #[cfg(feature = "gmp")]
            "gmp" => Ok(Self::Gmp),
            #[cfg(not(feature = "gmp"))]
            "gmp" => Err(io::Error::other(
                "the gmp backend requires a build with --features gmp",
            )),
            _ => Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "backend must be malachite or gmp",
            )),
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct BigNat(Natural);

impl Backend for BigNat {
    fn zero() -> Self {
        Self(Natural::from(0u32))
    }

    fn one() -> Self {
        Self(Natural::from(1u32))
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

    fn add(&self, other: &Self) -> Self {
        Self(&self.0 + &other.0)
    }

    fn pow10(exponent: u64) -> Self {
        Self(Natural::from(10u32).pow(exponent))
    }

    fn into_mul(self, other: Self) -> Self {
        Self(self.0 * other.0)
    }

    fn into_div(self, other: Self) -> Self {
        Self(self.0 / other.0)
    }

    fn to_decimal(&self) -> String {
        self.0.to_string()
    }

    fn bits(&self) -> u64 {
        self.0.significant_bits()
    }
}

#[cfg(test)]
impl BigNat {
    fn from_u32(value: u32) -> Self {
        Self(Natural::from(value))
    }

    fn to_biguint(&self) -> BigUint {
        self.0
            .to_string()
            .parse()
            .expect("Natural decimal conversion")
    }
}

/// GMP through the `rug` bindings. Allocations made by GMP go through the C
/// allocator, so the Rust counting allocator does not see them.
#[cfg(feature = "gmp")]
#[derive(Clone, Debug, Eq, PartialEq)]
struct GmpNat(rug::Integer);

#[cfg(feature = "gmp")]
impl Backend for GmpNat {
    fn zero() -> Self {
        Self(rug::Integer::new())
    }

    fn one() -> Self {
        Self(rug::Integer::from(1u32))
    }

    fn add_assign(&mut self, other: &Self) {
        self.0 += &other.0;
    }

    fn mul_small(&self, factor: u32) -> Self {
        Self(rug::Integer::from(&self.0 * factor))
    }

    fn mul_small_assign(&mut self, factor: u32) {
        self.0 *= factor;
    }

    fn add_one_assign(&mut self) {
        self.0 += 1u32;
    }

    fn mul(&self, other: &Self) -> Self {
        Self(rug::Integer::from(&self.0 * &other.0))
    }

    fn add(&self, other: &Self) -> Self {
        Self(rug::Integer::from(&self.0 + &other.0))
    }

    fn pow10(exponent: u64) -> Self {
        let exponent = u32::try_from(exponent).expect("GMP power exponent fits in u32");
        Self(rug::Integer::from(rug::Integer::u_pow_u(10, exponent)))
    }

    fn into_mul(self, other: Self) -> Self {
        Self(self.0 * other.0)
    }

    fn into_div(self, other: Self) -> Self {
        // Both operands are positive, so truncating division equals floor division.
        Self(self.0 / other.0)
    }

    fn to_decimal(&self) -> String {
        self.0.to_string()
    }

    fn bits(&self) -> u64 {
        u64::from(self.0.significant_bits())
    }
}

/// Maximum recursion depth tracked by [`SplitProfile`]. The tree for 10^9
/// digits is about 22 levels deep.
const PROFILE_DEPTHS: usize = 64;

/// Per-depth timing of the binary-splitting tree. Times are summed over all
/// nodes at a depth, so with Rayon they are CPU time rather than wall time;
/// `max_ns` is the slowest single node at that depth.
struct SplitProfile {
    leaf_count: AtomicU64,
    leaf_ns: AtomicU64,
    merge_count: [AtomicU64; PROFILE_DEPTHS],
    merge_ns: [AtomicU64; PROFILE_DEPTHS],
    merge_max_ns: [AtomicU64; PROFILE_DEPTHS],
    merge_max_bits: [AtomicU64; PROFILE_DEPTHS],
}

impl SplitProfile {
    fn new() -> Self {
        Self {
            leaf_count: AtomicU64::new(0),
            leaf_ns: AtomicU64::new(0),
            merge_count: [const { AtomicU64::new(0) }; PROFILE_DEPTHS],
            merge_ns: [const { AtomicU64::new(0) }; PROFILE_DEPTHS],
            merge_max_ns: [const { AtomicU64::new(0) }; PROFILE_DEPTHS],
            merge_max_bits: [const { AtomicU64::new(0) }; PROFILE_DEPTHS],
        }
    }

    fn record_leaf(&self, elapsed_ns: u64) {
        self.leaf_count.fetch_add(1, AtomicOrdering::Relaxed);
        self.leaf_ns.fetch_add(elapsed_ns, AtomicOrdering::Relaxed);
    }

    fn record_merge(&self, depth: usize, elapsed_ns: u64, result_bits: u64) {
        let depth = depth.min(PROFILE_DEPTHS - 1);
        self.merge_count[depth].fetch_add(1, AtomicOrdering::Relaxed);
        self.merge_ns[depth].fetch_add(elapsed_ns, AtomicOrdering::Relaxed);
        self.merge_max_ns[depth].fetch_max(elapsed_ns, AtomicOrdering::Relaxed);
        self.merge_max_bits[depth].fetch_max(result_bits, AtomicOrdering::Relaxed);
    }

    fn depth_rows(&self) -> Vec<DepthRow> {
        (0..PROFILE_DEPTHS)
            .map(|depth| DepthRow {
                depth,
                merges: self.merge_count[depth].load(AtomicOrdering::Relaxed),
                total_ns: self.merge_ns[depth].load(AtomicOrdering::Relaxed),
                max_ns: self.merge_max_ns[depth].load(AtomicOrdering::Relaxed),
                max_bits: self.merge_max_bits[depth].load(AtomicOrdering::Relaxed),
            })
            .take_while(|row| row.merges > 0)
            .collect()
    }
}

struct DepthRow {
    depth: usize,
    merges: u64,
    total_ns: u64,
    max_ns: u64,
    max_bits: u64,
}

fn elapsed_ns(start: Instant) -> u64 {
    u64::try_from(start.elapsed().as_nanos()).unwrap_or(u64::MAX)
}

fn binary_split<N: Backend>(
    a: u32,
    b: u32,
    options: ComputeOptions,
    depth: usize,
    profile: Option<&SplitProfile>,
) -> (N, N) {
    if b - a <= LEAF_TERMS {
        let start = profile.map(|_| Instant::now());
        let _allocation_scope = AllocationScope::new(AllocationCategory::BinarySplitLeaf);
        let mut p = N::zero();
        let mut q = N::one();
        for k in (a + 1)..=b {
            if options.reuse_leaf_buffers {
                p.mul_small_assign(k);
                p.add_one_assign();
                q.mul_small_assign(k);
            } else {
                p = p.mul_small(k);
                p.add_assign(&N::one());
                q = q.mul_small(k);
            }
        }
        if let (Some(profile), Some(start)) = (profile, start) {
            profile.record_leaf(elapsed_ns(start));
        }
        return (p, q);
    }

    let middle = (a + b) / 2;
    let ((left_p, left_q), (right_p, right_q)) = if options.parallel && b - a >= PARALLEL_CUTOFF {
        join(
            || binary_split::<N>(a, middle, options, depth + 1, profile),
            || binary_split::<N>(middle, b, options, depth + 1, profile),
        )
    } else {
        (
            binary_split::<N>(a, middle, options, depth + 1, profile),
            binary_split::<N>(middle, b, options, depth + 1, profile),
        )
    };

    let start = profile.map(|_| Instant::now());
    let _allocation_scope = AllocationScope::new(AllocationCategory::BinarySplitMerge);
    let mut p = left_p.mul(&right_q);
    p.add_assign(&right_p);
    let q = left_q.mul(&right_q);
    if let (Some(profile), Some(start)) = (profile, start) {
        profile.record_merge(depth, elapsed_ns(start), q.bits());
    }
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
    compute_e_generic::<BigNat>(digits, options, None).0
}

fn compute_e_with_backend(
    digits: usize,
    options: ComputeOptions,
    backend: BackendKind,
    profile: Option<&SplitProfile>,
) -> (String, PhaseTimes) {
    match backend {
        BackendKind::Malachite => compute_e_generic::<BigNat>(digits, options, profile),
        #[cfg(feature = "gmp")]
        BackendKind::Gmp => compute_e_generic::<GmpNat>(digits, options, profile),
    }
}

/// Wall-clock time of each phase of one computation, in nanoseconds.
#[derive(Clone, Copy, Default)]
struct PhaseTimes {
    binary_split: u64,
    add: u64,
    pow10: u64,
    multiply_scale: u64,
    divide: u64,
    to_decimal: u64,
    assemble: u64,
}

const PHASE_NAMES: [&str; 7] = [
    "binary_split",
    "final_add",
    "final_pow10",
    "final_multiply_scale",
    "final_divide",
    "decimal_conversion",
    "string_assembly",
];

impl PhaseTimes {
    fn values(&self) -> [u64; 7] {
        [
            self.binary_split,
            self.add,
            self.pow10,
            self.multiply_scale,
            self.divide,
            self.to_decimal,
            self.assemble,
        ]
    }

    fn total(&self) -> u64 {
        self.values().iter().sum()
    }
}

fn compute_e_generic<N: Backend>(
    digits: usize,
    options: ComputeOptions,
    profile: Option<&SplitProfile>,
) -> (String, PhaseTimes) {
    let mut phases = PhaseTimes::default();
    let n = terms_needed(digits + 16);

    let start = Instant::now();
    let (p, q) = binary_split::<N>(0, n, options, 0, profile);
    phases.binary_split = elapsed_ns(start);

    let scaled = {
        let _allocation_scope = AllocationScope::new(AllocationCategory::FinalArithmetic);
        let start = Instant::now();
        let numerator = p.add(&q);
        phases.add = elapsed_ns(start);

        let start = Instant::now();
        let scale = N::pow10(digits as u64);
        phases.pow10 = elapsed_ns(start);

        let start = Instant::now();
        let scaled_numerator = numerator.into_mul(scale);
        phases.multiply_scale = elapsed_ns(start);

        let start = Instant::now();
        let quotient = scaled_numerator.into_div(q);
        phases.divide = elapsed_ns(start);
        quotient
    };

    let _allocation_scope = AllocationScope::new(AllocationCategory::Formatting);
    let start = Instant::now();
    let mut text = scaled.to_decimal();
    phases.to_decimal = elapsed_ns(start);

    let start = Instant::now();
    if text.len() <= digits {
        let zeros = "0".repeat(digits + 1 - text.len());
        text = zeros + &text;
    }
    let split = text.len() - digits;
    let result = format!("{}.{}", &text[..split], &text[split..]);
    phases.assemble = elapsed_ns(start);
    (result, phases)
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
    if first.as_deref() == Some("bench-phases") {
        return run_phase_profile(args);
    }
    if first.as_deref() == Some("bench-backends") {
        return run_backend_comparison(args);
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

fn parse_mode(value: Option<&str>) -> Option<bool> {
    match value {
        Some("serial") => Some(false),
        Some("parallel") => Some(true),
        _ => None,
    }
}

fn mode_name(parallel: bool) -> &'static str {
    if parallel { "parallel" } else { "serial" }
}

fn ns_to_ms(ns: u64) -> f64 {
    ns as f64 / 1_000_000.0
}

fn run_phase_profile(mut args: impl Iterator<Item = String>) -> io::Result<()> {
    let digits = parse_benchmark_arg(args.next(), "digits")?;
    let repetitions = parse_benchmark_arg(args.next(), "repetitions")?;
    let parallel = parse_mode(args.next().as_deref()).ok_or_else(invalid_phase_args)?;
    let backend = match args.next() {
        Some(value) => BackendKind::parse(&value)?,
        None => BackendKind::Malachite,
    };
    if args.next().is_some()
        || digits == 0
        || digits > 1_000_000_000
        || repetitions == 0
        || repetitions > 100
    {
        return Err(invalid_phase_args());
    }
    let options = ComputeOptions {
        parallel,
        reuse_leaf_buffers: DEFAULT_OPTIONS.reuse_leaf_buffers,
    };

    let (warmup, _) = compute_e_with_backend(digits, options, backend, None);
    if !matches_known_prefix(&warmup) {
        return Err(io::Error::other(
            "phase profile result does not match the known prefix of e",
        ));
    }
    let expected = result_fingerprint(&warmup);
    drop(warmup);

    let header = PHASE_NAMES
        .iter()
        .map(|name| format!("{name}_ms"))
        .collect::<Vec<_>>()
        .join(",");
    println!("digits,backend,mode,repetition,total_ms,{header}");
    let mut runs = Vec::with_capacity(repetitions);
    for repetition in 1..=repetitions {
        let profile = SplitProfile::new();
        let (result, phases) = compute_e_with_backend(digits, options, backend, Some(&profile));
        if !matches_known_prefix(&result) || result_fingerprint(&result) != expected {
            return Err(io::Error::other(
                "phase profile produced an invalid or inconsistent result",
            ));
        }
        drop(result);
        let values = phases
            .values()
            .iter()
            .map(|&ns| format!("{:.3}", ns_to_ms(ns)))
            .collect::<Vec<_>>()
            .join(",");
        println!(
            "{digits},{},{},{repetition},{:.3},{values}",
            backend.name(),
            mode_name(parallel),
            ns_to_ms(phases.total()),
        );
        runs.push((phases, profile));
    }

    let median_total = median(runs.iter().map(|(p, _)| ns_to_ms(p.total())).collect());
    println!();
    println!("phase,median_ms,share_of_median_total_pct");
    for (index, name) in PHASE_NAMES.iter().enumerate() {
        let phase_median = median(
            runs.iter()
                .map(|(p, _)| ns_to_ms(p.values()[index]))
                .collect(),
        );
        println!(
            "{name},{phase_median:.3},{:.1}",
            phase_median / median_total * 100.0
        );
    }
    println!("total,{median_total:.3},100.0");

    // Show the tree breakdown for the repetition whose total is closest to the median.
    let (_, profile) = runs
        .iter()
        .min_by(|(a, _), (b, _)| {
            (ns_to_ms(a.total()) - median_total)
                .abs()
                .total_cmp(&(ns_to_ms(b.total()) - median_total).abs())
        })
        .expect("at least one repetition");
    println!();
    println!("depth,merges,summed_merge_ms,slowest_merge_ms,largest_q_bits");
    let rows = profile.depth_rows();
    let mut critical_path_ns = 0;
    for row in &rows {
        critical_path_ns += row.max_ns;
        println!(
            "{},{},{:.3},{:.3},{}",
            row.depth,
            row.merges,
            ns_to_ms(row.total_ns),
            ns_to_ms(row.max_ns),
            row.max_bits,
        );
    }
    let leaf_count = profile.leaf_count.load(AtomicOrdering::Relaxed);
    let leaf_ns = profile.leaf_ns.load(AtomicOrdering::Relaxed);
    println!("leaves,{leaf_count},{:.3},,", ns_to_ms(leaf_ns));
    println!(
        "# summed times are CPU time across threads; slowest_merge_ms summed over depths = {:.3} ms is a lower bound on the merge critical path",
        ns_to_ms(critical_path_ns)
    );
    println!(
        "# threads available to Rayon: {}; set RAYON_NUM_THREADS to change",
        rayon::current_num_threads()
    );
    Ok(())
}

fn run_backend_comparison(mut args: impl Iterator<Item = String>) -> io::Result<()> {
    let digits = parse_benchmark_arg(args.next(), "digits")?;
    let repetitions = parse_benchmark_arg(args.next(), "repetitions")?;
    if args.next().is_some()
        || digits == 0
        || digits > 1_000_000_000
        || repetitions == 0
        || repetitions > 100
    {
        return Err(invalid_backend_args());
    }
    if BackendKind::available().len() < 2 {
        eprintln!("note: only malachite is compiled in; rebuild with --features gmp to compare");
    }

    println!("digits,backend,mode,repetition,elapsed_ms");
    let mut reference = None;
    let mut medians: Vec<(BackendKind, bool, f64)> = Vec::new();
    for &backend in BackendKind::available() {
        for parallel in [false, true] {
            let options = ComputeOptions {
                parallel,
                reuse_leaf_buffers: DEFAULT_OPTIONS.reuse_leaf_buffers,
            };
            let (warmup, _) = compute_e_with_backend(digits, options, backend, None);
            let fingerprint = result_fingerprint(&warmup);
            if !matches_known_prefix(&warmup)
                || *reference.get_or_insert(fingerprint) != fingerprint
            {
                return Err(io::Error::other(format!(
                    "{} {} produced an invalid or inconsistent result",
                    backend.name(),
                    mode_name(parallel)
                )));
            }
            drop(warmup);

            let mut timings = Vec::with_capacity(repetitions);
            for repetition in 1..=repetitions {
                let start = Instant::now();
                let (result, _) = compute_e_with_backend(digits, options, backend, None);
                let elapsed_ms = start.elapsed().as_secs_f64() * 1_000.0;
                if result_fingerprint(&result) != fingerprint {
                    return Err(io::Error::other(
                        "backend repetitions produced different results",
                    ));
                }
                timings.push(elapsed_ms);
                println!(
                    "{digits},{},{},{repetition},{elapsed_ms:.3}",
                    backend.name(),
                    mode_name(parallel)
                );
            }
            medians.push((backend, parallel, median(timings)));
        }
    }

    println!();
    println!("backend,mode,median_ms,vs_malachite_same_mode,parallel_speedup");
    for &(backend, parallel, median_ms) in &medians {
        let malachite = medians
            .iter()
            .find(|(b, p, _)| *b == BackendKind::Malachite && *p == parallel)
            .map(|(_, _, ms)| *ms)
            .expect("malachite always runs");
        let serial = medians
            .iter()
            .find(|(b, p, _)| *b == backend && !*p)
            .map(|(_, _, ms)| *ms)
            .expect("serial always runs");
        println!(
            "{},{},{median_ms:.3},{:.2}x,{:.2}x",
            backend.name(),
            mode_name(parallel),
            median_ms / malachite,
            serial / median_ms,
        );
    }
    Ok(())
}

fn invalid_phase_args() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidInput,
        "usage: e_computation bench-phases <digits> <repetitions> <serial|parallel> [malachite|gmp]",
    )
}

fn invalid_backend_args() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidInput,
        "usage: e_computation bench-backends <digits> <repetitions>",
    )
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
    fn profiled_computation_matches_and_counts_every_node() {
        let options = ComputeOptions {
            parallel: true,
            reuse_leaf_buffers: true,
        };
        let profile = SplitProfile::new();
        let (profiled, phases) =
            compute_e_with_backend(5_000, options, BackendKind::Malachite, Some(&profile));
        assert_eq!(profiled, compute_e(5_000));
        assert!(phases.total() > 0);
        let merges: u64 = profile.depth_rows().iter().map(|row| row.merges).sum();
        let leaves = profile.leaf_count.load(AtomicOrdering::Relaxed);
        assert_eq!(merges + 1, leaves);
        assert_eq!(profile.depth_rows()[0].merges, 1);
    }

    #[cfg(feature = "gmp")]
    #[test]
    fn gmp_backend_matches_malachite() {
        for digits in [1, 20, 1_000, 20_000] {
            for parallel in [false, true] {
                let options = ComputeOptions {
                    parallel,
                    reuse_leaf_buffers: true,
                };
                let (gmp, _) = compute_e_with_backend(digits, options, BackendKind::Gmp, None);
                assert_eq!(gmp, compute_e_with_options(digits, options));
            }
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

//! Computing e by binary splitting of the series sum 1/k!.

use crate::alloc_stats::{AllocationCategory, AllocationScope};
#[cfg(feature = "gmp")]
use crate::backend::GmpNat;
use crate::backend::{Backend, BackendKind, BigNat};
use rayon::join;
use std::sync::atomic::{AtomicU64, Ordering as AtomicOrdering};
#[cfg(not(target_arch = "wasm32"))]
use std::time::Instant;
#[cfg(target_arch = "wasm32")]
use web_time::Instant;

pub(crate) const DEFAULT_LEAF_TERMS: u32 = 32;
pub(crate) const DEFAULT_PARALLEL_CUTOFF: u32 = 256;

/// Settings that change how the computation runs but never its result.
#[derive(Clone, Copy, Debug)]
pub(crate) struct ComputeOptions {
    /// Split the two halves of large ranges with `rayon::join`.
    pub parallel: bool,
    /// Update leaf accumulators in place instead of allocating new values.
    pub reuse_leaf_buffers: bool,
    /// Ranges of at most this many terms are summed directly (leaves).
    pub leaf_terms: u32,
    /// Only ranges of at least this many terms are split in parallel.
    pub parallel_cutoff: u32,
}

pub(crate) const DEFAULT_OPTIONS: ComputeOptions = ComputeOptions {
    parallel: true,
    reuse_leaf_buffers: true,
    leaf_terms: DEFAULT_LEAF_TERMS,
    parallel_cutoff: DEFAULT_PARALLEL_CUTOFF,
};

impl ComputeOptions {
    pub(crate) fn with_parallel(self, parallel: bool) -> Self {
        Self { parallel, ..self }
    }

    pub(crate) fn with_reuse_leaf_buffers(self, reuse_leaf_buffers: bool) -> Self {
        Self {
            reuse_leaf_buffers,
            ..self
        }
    }
}

/// Maximum recursion depth tracked by [`SplitProfile`]. The tree for 10^9
/// digits is about 22 levels deep.
const PROFILE_DEPTHS: usize = 64;

/// Per-depth timing of the binary-splitting tree. Times are summed over all
/// nodes at a depth, so with Rayon they are CPU time rather than wall time;
/// `max_ns` is the slowest single node at that depth.
pub(crate) struct SplitProfile {
    pub(crate) leaf_count: AtomicU64,
    pub(crate) leaf_ns: AtomicU64,
    merge_count: [AtomicU64; PROFILE_DEPTHS],
    merge_ns: [AtomicU64; PROFILE_DEPTHS],
    merge_max_ns: [AtomicU64; PROFILE_DEPTHS],
    merge_max_bits: [AtomicU64; PROFILE_DEPTHS],
}

impl SplitProfile {
    pub(crate) fn new() -> Self {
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

    pub(crate) fn depth_rows(&self) -> Vec<DepthRow> {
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

pub(crate) struct DepthRow {
    pub depth: usize,
    pub merges: u64,
    pub total_ns: u64,
    pub max_ns: u64,
    pub max_bits: u64,
}

pub(crate) fn elapsed_ns(start: Instant) -> u64 {
    u64::try_from(start.elapsed().as_nanos()).unwrap_or(u64::MAX)
}

fn binary_split<N: Backend>(
    a: u32,
    b: u32,
    options: ComputeOptions,
    depth: usize,
    profile: Option<&SplitProfile>,
) -> (N, N) {
    if b - a <= options.leaf_terms {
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
    let ((left_p, left_q), (right_p, right_q)) =
        if options.parallel && b - a >= options.parallel_cutoff {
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

#[cfg(test)]
fn compute_e(digits: usize) -> String {
    compute_e_with_options(digits, DEFAULT_OPTIONS)
}

pub(crate) fn compute_e_with_options(digits: usize, options: ComputeOptions) -> String {
    compute_e_generic::<BigNat>(digits, options, None).0
}

pub(crate) fn compute_e_with_backend(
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
pub(crate) struct PhaseTimes {
    binary_split: u64,
    add: u64,
    pow10: u64,
    multiply_scale: u64,
    divide: u64,
    to_decimal: u64,
    assemble: u64,
}

pub(crate) const PHASE_NAMES: [&str; 7] = [
    "binary_split",
    "final_add",
    "final_pow10",
    "final_multiply_scale",
    "final_divide",
    "decimal_conversion",
    "string_assembly",
];

impl PhaseTimes {
    pub(crate) fn values(&self) -> [u64; 7] {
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

    pub(crate) fn total(&self) -> u64 {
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

#[cfg(test)]
mod tests {
    use super::*;

    const SERIAL: ComputeOptions = ComputeOptions {
        parallel: false,
        ..DEFAULT_OPTIONS
    };

    #[test]
    fn binary_split_produces_digits_of_e() {
        assert_eq!(&compute_e(20), "2.71828182845904523536");
    }

    #[test]
    fn leaf_buffer_reuse_preserves_the_computed_result() {
        for digits in [100, 1_000] {
            let allocating = compute_e_with_options(digits, SERIAL.with_reuse_leaf_buffers(false));
            let reused = compute_e_with_options(digits, SERIAL.with_reuse_leaf_buffers(true));
            assert_eq!(reused, allocating);
        }
    }

    #[test]
    fn serial_and_parallel_binary_splitting_match() {
        let serial = compute_e_with_options(100, SERIAL);
        let parallel = compute_e_with_options(100, DEFAULT_OPTIONS);
        assert_eq!(serial, parallel);
    }

    #[test]
    fn tuning_parameters_do_not_change_the_result() {
        let expected = compute_e(3_000);
        for leaf_terms in [1, 2, 7, 32, 500, 100_000] {
            for parallel_cutoff in [1, 3, 256, 100_000] {
                let options = ComputeOptions {
                    leaf_terms,
                    parallel_cutoff,
                    ..DEFAULT_OPTIONS
                };
                assert_eq!(
                    compute_e_with_options(3_000, options),
                    expected,
                    "leaf_terms={leaf_terms}, parallel_cutoff={parallel_cutoff}"
                );
            }
        }
    }

    #[test]
    fn profiled_computation_matches_and_counts_every_node() {
        let profile = SplitProfile::new();
        let (profiled, phases) = compute_e_with_backend(
            5_000,
            DEFAULT_OPTIONS,
            BackendKind::Malachite,
            Some(&profile),
        );
        assert_eq!(profiled, compute_e(5_000));
        assert!(phases.total() > 0);
        let rows = profile.depth_rows();
        let merges: u64 = rows.iter().map(|row| row.merges).sum();
        let leaves = profile.leaf_count.load(AtomicOrdering::Relaxed);
        assert_eq!(merges + 1, leaves);
        assert_eq!(rows[0].merges, 1);
    }

    #[cfg(feature = "gmp")]
    #[test]
    fn gmp_backend_matches_malachite() {
        for digits in [1, 20, 1_000, 20_000] {
            for parallel in [false, true] {
                let options = DEFAULT_OPTIONS.with_parallel(parallel);
                let (gmp, _) = compute_e_with_backend(digits, options, BackendKind::Gmp, None);
                assert_eq!(gmp, compute_e_with_options(digits, options));
            }
        }
    }
}

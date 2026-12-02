//! Benchmark commands. They share one measurement harness ([`measure`]): one
//! validated warm-up, then timed repetitions that are each validated against
//! the known prefix of e and against the first result's fingerprint.

#[cfg(feature = "allocation-stats")]
use crate::alloc_stats::{ALLOCATION_CATEGORIES, AllocationMetrics, AllocationTracker};
use crate::backend::BackendKind;
use crate::compute::{
    ComputeOptions, PHASE_NAMES, PhaseTimes, SplitProfile, compute_e_with_backend,
    compute_e_with_options,
};
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::io;
use std::sync::atomic::Ordering as AtomicOrdering;
use std::time::Instant;

pub(crate) const MAX_DIGITS: usize = 1_000_000_000;
const MAX_REPETITIONS: usize = 100;
const KNOWN_E_PREFIX: &str = "2.71828182845904523536028747135266249775724709369995";

// ---------------------------------------------------------------------------
// Argument parsing
// ---------------------------------------------------------------------------

/// Positional arguments of one benchmark command.
pub(crate) struct BenchArgs {
    args: std::vec::IntoIter<String>,
    usage: &'static str,
}

impl BenchArgs {
    pub(crate) fn new(args: Vec<String>, usage: &'static str) -> Self {
        Self {
            args: args.into_iter(),
            usage,
        }
    }

    fn usage_error(&self) -> io::Error {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("usage: e_computation {}", self.usage),
        )
    }

    fn number(&mut self, name: &str, max: usize) -> io::Result<usize> {
        let value = self.args.next().ok_or_else(|| self.usage_error())?;
        let parsed = value.parse::<usize>().map_err(|_| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("benchmark {name} must be a positive integer"),
            )
        })?;
        if parsed == 0 || parsed > max {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("benchmark {name} must be between 1 and {max}"),
            ));
        }
        Ok(parsed)
    }

    fn digits(&mut self) -> io::Result<usize> {
        self.number("digits", MAX_DIGITS)
    }

    fn repetitions(&mut self) -> io::Result<usize> {
        self.number("repetitions", MAX_REPETITIONS)
    }

    fn parallel(&mut self) -> io::Result<bool> {
        match self.args.next().as_deref() {
            Some("serial") => Ok(false),
            Some("parallel") => Ok(true),
            _ => Err(self.usage_error()),
        }
    }

    fn optional_backend(&mut self) -> io::Result<BackendKind> {
        match self.args.next() {
            Some(value) => BackendKind::parse(&value),
            None => Ok(BackendKind::Malachite),
        }
    }

    fn finish(mut self) -> io::Result<()> {
        match self.args.next() {
            Some(_) => Err(self.usage_error()),
            None => Ok(()),
        }
    }
}

// ---------------------------------------------------------------------------
// Shared measurement harness
// ---------------------------------------------------------------------------

type Fingerprint = (usize, u64);

fn result_fingerprint(result: &str) -> Fingerprint {
    let mut hasher = DefaultHasher::new();
    result.hash(&mut hasher);
    (result.len(), hasher.finish())
}

fn matches_known_prefix(result: &str) -> bool {
    result.starts_with(&KNOWN_E_PREFIX[..KNOWN_E_PREFIX.len().min(result.len())])
}

/// Checks every result against the known prefix of e and against the first
/// result it saw, so all configurations in one command must agree.
#[derive(Default)]
struct Validator {
    reference: Option<Fingerprint>,
}

impl Validator {
    fn check(&mut self, label: &str, result: &str) -> io::Result<()> {
        if !matches_known_prefix(result) {
            return Err(io::Error::other(format!(
                "{label} does not match the known prefix of e"
            )));
        }
        let fingerprint = result_fingerprint(result);
        match self.reference {
            Some(reference) if reference != fingerprint => Err(io::Error::other(format!(
                "{label} produced a different result from the first configuration"
            ))),
            Some(_) => Ok(()),
            None => {
                self.reference = Some(fingerprint);
                Ok(())
            }
        }
    }
}

/// One timed repetition.
struct Sample<T> {
    repetition: usize,
    elapsed_ms: f64,
    #[cfg(feature = "allocation-stats")]
    allocation: AllocationMetrics,
    extra: T,
}

impl<T> Sample<T> {
    /// Allocation columns matching [`allocation_header`]; empty without the
    /// `allocation-stats` feature.
    fn allocation_columns(&self) -> String {
        #[cfg(feature = "allocation-stats")]
        {
            let m = &self.allocation;
            format!(
                ",{},{},{},{},{},{}",
                m.alloc_events,
                m.realloc_events,
                m.requested_bytes(),
                m.legacy_requested_bytes(),
                m.peak_live_bytes,
                m.peak_growth_bytes(),
            )
        }
        #[cfg(not(feature = "allocation-stats"))]
        String::new()
    }
}

fn allocation_header() -> &'static str {
    if cfg!(feature = "allocation-stats") {
        ",alloc_events,realloc_events,requested_bytes,legacy_requested_bytes,peak_live_bytes,peak_growth_bytes"
    } else {
        ""
    }
}

/// Runs one validated warm-up, then `repetitions` timed runs of `run`, calling
/// `on_sample` after each. Timing covers only `run`; validation and reporting
/// are outside the timed interval. Returns the median elapsed time in ms.
fn measure<T>(
    label: &str,
    repetitions: usize,
    validator: &mut Validator,
    mut run: impl FnMut() -> (String, T),
    mut on_sample: impl FnMut(Sample<T>),
) -> io::Result<f64> {
    let (warmup, _) = run();
    validator.check(label, &warmup)?;
    drop(warmup);

    let mut timings = Vec::with_capacity(repetitions);
    for repetition in 1..=repetitions {
        #[cfg(feature = "allocation-stats")]
        let tracker = AllocationTracker::start();
        let start = Instant::now();
        let (result, extra) = run();
        let elapsed_ms = start.elapsed().as_secs_f64() * 1_000.0;
        #[cfg(feature = "allocation-stats")]
        let allocation = tracker.finish();
        validator.check(label, &result)?;
        drop(result);
        timings.push(elapsed_ms);
        on_sample(Sample {
            repetition,
            elapsed_ms,
            #[cfg(feature = "allocation-stats")]
            allocation,
            extra,
        });
    }
    Ok(median(timings))
}

fn median(mut values: Vec<f64>) -> f64 {
    values.sort_by(f64::total_cmp);
    let middle = values.len() / 2;
    if values.len().is_multiple_of(2) {
        (values[middle - 1] + values[middle]) / 2.0
    } else {
        values[middle]
    }
}

fn mode_name(parallel: bool) -> &'static str {
    if parallel { "parallel" } else { "serial" }
}

fn ns_to_ms(ns: u64) -> f64 {
    ns as f64 / 1_000_000.0
}

fn print_settings(options: ComputeOptions) {
    println!(
        "# leaf_terms={},parallel_cutoff={},rayon_threads={},allocation_stats={}",
        options.leaf_terms,
        options.parallel_cutoff,
        rayon::current_num_threads(),
        cfg!(feature = "allocation-stats"),
    );
}

fn print_instrumented_note() {
    if cfg!(feature = "allocation-stats") {
        println!(
            "# timings include counting-allocator overhead; use an uninstrumented build for timing comparisons"
        );
    }
}

// ---------------------------------------------------------------------------
// Commands
// ---------------------------------------------------------------------------

/// `bench <digits> <repetitions> <serial|parallel>`
pub(crate) fn run_single(args: Vec<String>, options: ComputeOptions) -> io::Result<()> {
    let mut args = BenchArgs::new(args, "bench <digits> <repetitions> <serial|parallel>");
    let digits = args.digits()?;
    let repetitions = args.repetitions()?;
    let options = options.with_parallel(args.parallel()?);
    args.finish()?;

    print_settings(options);
    println!("digits,repetition,mode,elapsed_ms{}", allocation_header());
    let mode = mode_name(options.parallel);
    let median_ms = measure(
        mode,
        repetitions,
        &mut Validator::default(),
        || (compute_e_with_options(digits, options), ()),
        |s| {
            println!(
                "{digits},{},{mode},{:.3}{}",
                s.repetition,
                s.elapsed_ms,
                s.allocation_columns()
            );
        },
    )?;
    println!("# median compute time for {digits} digits: {median_ms:.3} ms");
    print_instrumented_note();
    Ok(())
}

/// `bench-e <digits> <repetitions>`: serial against parallel.
pub(crate) fn run_serial_parallel(args: Vec<String>, options: ComputeOptions) -> io::Result<()> {
    let mut args = BenchArgs::new(args, "bench-e <digits> <repetitions>");
    let digits = args.digits()?;
    let repetitions = args.repetitions()?;
    args.finish()?;

    print_settings(options);
    println!(
        "digits,configuration,repetition,elapsed_ms{}",
        allocation_header()
    );
    let mut validator = Validator::default();
    let mut baseline_ms = None;
    for (name, parallel) in [("malachite-serial", false), ("malachite-parallel", true)] {
        let options = options.with_parallel(parallel);
        let median_ms = measure(
            name,
            repetitions,
            &mut validator,
            || (compute_e_with_options(digits, options), ()),
            |s| {
                println!(
                    "{digits},{name},{},{:.3}{}",
                    s.repetition,
                    s.elapsed_ms,
                    s.allocation_columns()
                );
            },
        )?;
        let baseline = *baseline_ms.get_or_insert(median_ms);
        println!(
            "# {name}: median {median_ms:.3} ms; change vs malachite-serial {:+.2}%",
            (median_ms / baseline - 1.0) * 100.0
        );
    }
    print_instrumented_note();
    Ok(())
}

/// `bench-memory <digits> <repetitions> <serial|parallel>`: allocating leaf
/// updates against in-place buffer reuse.
pub(crate) fn run_leaf_buffers(args: Vec<String>, options: ComputeOptions) -> io::Result<()> {
    let mut args = BenchArgs::new(
        args,
        "bench-memory <digits> <repetitions> <serial|parallel>",
    );
    let digits = args.digits()?;
    let repetitions = args.repetitions()?;
    let options = options.with_parallel(args.parallel()?);
    args.finish()?;

    print_settings(options);
    println!(
        "digits,strategy,repetition,elapsed_ms{}",
        allocation_header()
    );
    let mut validator = Validator::default();
    let mut medians = Vec::with_capacity(2);
    for (name, reuse) in [("allocating", false), ("buffer-reuse", true)] {
        let options = options.with_reuse_leaf_buffers(reuse);
        let median_ms = measure(
            name,
            repetitions,
            &mut validator,
            || (compute_e_with_options(digits, options), ()),
            |s| {
                println!(
                    "{digits},{name},{},{:.3}{}",
                    s.repetition,
                    s.elapsed_ms,
                    s.allocation_columns()
                );
            },
        )?;
        println!("# {name} median: {median_ms:.3} ms");
        medians.push(median_ms);
    }
    println!(
        "# buffer-reuse change vs allocating: {:+.2}%",
        (medians[1] / medians[0] - 1.0) * 100.0
    );
    print_instrumented_note();
    Ok(())
}

/// `bench-alloc <digits> <serial|parallel>`: one instrumented run with
/// allocations broken down by operation. There is no warm-up, so one-time
/// runtime setup (such as starting Rayon's pool) shows up as unscoped.
pub(crate) fn run_allocation_profile(args: Vec<String>, options: ComputeOptions) -> io::Result<()> {
    let mut args = BenchArgs::new(args, "bench-alloc <digits> <serial|parallel>");
    let digits = args.digits()?;
    let options = options.with_parallel(args.parallel()?);
    args.finish()?;

    #[cfg(not(feature = "allocation-stats"))]
    {
        let _ = (digits, options);
        Err(io::Error::other(
            "bench-alloc requires a build with --features allocation-stats",
        ))
    }

    #[cfg(feature = "allocation-stats")]
    {
        print_settings(options);
        let tracker = AllocationTracker::start();
        let start = Instant::now();
        let result = compute_e_with_options(digits, options);
        let elapsed_ms = start.elapsed().as_secs_f64() * 1_000.0;
        let m = tracker.finish();
        Validator::default().check("allocation profile", &result)?;

        println!(
            "digits={digits},mode={},elapsed_ms={elapsed_ms:.3},alloc_events={},realloc_events={},alloc_bytes={},realloc_growth_bytes={},requested_bytes={},legacy_requested_bytes={},starting_live_bytes={},peak_live_bytes={},peak_growth_bytes={}",
            mode_name(options.parallel),
            m.alloc_events,
            m.realloc_events,
            m.alloc_bytes,
            m.realloc_growth_bytes,
            m.requested_bytes(),
            m.legacy_requested_bytes(),
            m.starting_live_bytes,
            m.peak_live_bytes,
            m.peak_growth_bytes(),
        );
        println!("category,events,requested_bytes");
        for (index, category) in ALLOCATION_CATEGORIES.iter().enumerate() {
            println!(
                "{},{},{}",
                category.name(),
                m.category_events[index],
                m.category_requested_bytes[index],
            );
        }
        println!(
            "# Malachite arithmetic is scoped by operation; unscoped_runtime includes Rayon/runtime allocations"
        );
        Ok(())
    }
}

/// `bench-phases <digits> <repetitions> <serial|parallel> [malachite|gmp]`
pub(crate) fn run_phase_profile(args: Vec<String>, options: ComputeOptions) -> io::Result<()> {
    let mut args = BenchArgs::new(
        args,
        "bench-phases <digits> <repetitions> <serial|parallel> [malachite|gmp]",
    );
    let digits = args.digits()?;
    let repetitions = args.repetitions()?;
    let options = options.with_parallel(args.parallel()?);
    let backend = args.optional_backend()?;
    args.finish()?;

    print_settings(options);
    let header = PHASE_NAMES
        .iter()
        .map(|name| format!("{name}_ms"))
        .collect::<Vec<_>>()
        .join(",");
    println!("digits,backend,mode,repetition,total_ms,{header}");
    let mode = mode_name(options.parallel);
    let mut runs: Vec<(PhaseTimes, SplitProfile)> = Vec::with_capacity(repetitions);
    measure(
        backend.name(),
        repetitions,
        &mut Validator::default(),
        || {
            let profile = SplitProfile::new();
            let (result, phases) = compute_e_with_backend(digits, options, backend, Some(&profile));
            (result, (phases, profile))
        },
        |s| {
            let (phases, profile) = s.extra;
            let values = phases
                .values()
                .iter()
                .map(|&ns| format!("{:.3}", ns_to_ms(ns)))
                .collect::<Vec<_>>()
                .join(",");
            println!(
                "{digits},{},{mode},{},{:.3},{values}",
                backend.name(),
                s.repetition,
                ns_to_ms(phases.total()),
            );
            runs.push((phases, profile));
        },
    )?;

    let total_of = |phases: &PhaseTimes| ns_to_ms(phases.total());
    let median_total = median(runs.iter().map(|(p, _)| total_of(p)).collect());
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
            (total_of(a) - median_total)
                .abs()
                .total_cmp(&(total_of(b) - median_total).abs())
        })
        .expect("at least one repetition");
    println!();
    println!("depth,merges,summed_merge_ms,slowest_merge_ms,largest_q_bits");
    let mut critical_path_ns = 0;
    for row in profile.depth_rows() {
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
    println!(
        "leaves,{},{:.3},,",
        profile.leaf_count.load(AtomicOrdering::Relaxed),
        ns_to_ms(profile.leaf_ns.load(AtomicOrdering::Relaxed)),
    );
    println!(
        "# summed times are CPU time across threads; slowest_merge_ms summed over depths = {:.3} ms is a lower bound on the merge critical path",
        ns_to_ms(critical_path_ns)
    );
    print_instrumented_note();
    Ok(())
}

/// `bench-backends <digits> <repetitions>`: every compiled backend, serial and
/// parallel.
pub(crate) fn run_backend_comparison(args: Vec<String>, options: ComputeOptions) -> io::Result<()> {
    let mut args = BenchArgs::new(args, "bench-backends <digits> <repetitions>");
    let digits = args.digits()?;
    let repetitions = args.repetitions()?;
    args.finish()?;
    if BackendKind::available().len() < 2 {
        eprintln!("note: only malachite is compiled in; rebuild with --features gmp to compare");
    }

    print_settings(options);
    println!(
        "digits,backend,mode,repetition,elapsed_ms{}",
        allocation_header()
    );
    let mut validator = Validator::default();
    let mut medians: Vec<(BackendKind, bool, f64)> = Vec::new();
    for &backend in BackendKind::available() {
        for parallel in [false, true] {
            let options = options.with_parallel(parallel);
            let mode = mode_name(parallel);
            let median_ms = measure(
                &format!("{} {mode}", backend.name()),
                repetitions,
                &mut validator,
                || compute_e_with_backend(digits, options, backend, None),
                |s| {
                    println!(
                        "{digits},{},{mode},{},{:.3}{}",
                        backend.name(),
                        s.repetition,
                        s.elapsed_ms,
                        s.allocation_columns()
                    );
                },
            )?;
            medians.push((backend, parallel, median_ms));
        }
    }

    let lookup = |backend: BackendKind, parallel: bool| {
        medians
            .iter()
            .find(|(b, p, _)| *b == backend && *p == parallel)
            .map(|(_, _, ms)| *ms)
            .expect("every backend runs in both modes")
    };
    println!();
    println!("backend,mode,median_ms,vs_malachite_same_mode,parallel_speedup");
    for &(backend, parallel, median_ms) in &medians {
        println!(
            "{},{},{median_ms:.3},{:.2}x,{:.2}x",
            backend.name(),
            mode_name(parallel),
            median_ms / lookup(BackendKind::Malachite, parallel),
            lookup(backend, false) / median_ms,
        );
    }
    print_instrumented_note();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(values: &[&str]) -> BenchArgs {
        BenchArgs::new(values.iter().map(|v| v.to_string()).collect(), "test")
    }

    #[test]
    fn bench_args_validate_ranges_and_extras() {
        let mut parsed = args(&["1000", "3", "parallel"]);
        assert_eq!(parsed.digits().unwrap(), 1000);
        assert_eq!(parsed.repetitions().unwrap(), 3);
        assert!(parsed.parallel().unwrap());
        assert!(parsed.finish().is_ok());

        assert!(args(&["0"]).digits().is_err());
        assert!(args(&["abc"]).digits().is_err());
        assert!(args(&["1000000001"]).digits().is_err());
        assert!(args(&["101"]).repetitions().is_err());
        assert!(args(&["fast"]).parallel().is_err());
        assert!(args(&["extra"]).finish().is_err());
    }

    #[test]
    fn validator_rejects_wrong_or_inconsistent_results() {
        let mut validator = Validator::default();
        assert!(validator.check("a", "2.71828").is_ok());
        assert!(validator.check("b", "2.71828").is_ok());
        assert!(validator.check("c", "2.7182").is_err());
        assert!(Validator::default().check("d", "3.14159").is_err());
    }

    #[test]
    fn median_handles_odd_and_even_lengths() {
        assert_eq!(median(vec![3.0, 1.0, 2.0]), 2.0);
        assert_eq!(median(vec![4.0, 1.0, 3.0, 2.0]), 2.5);
    }
}

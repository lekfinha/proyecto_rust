//! Command-line entry point.

use crate::bench::{self, MAX_DIGITS};
use crate::compute::{ComputeOptions, DEFAULT_OPTIONS, compute_e_with_options};
use std::env;
use std::fs::File;
use std::io::{self, Write};

const USAGE: &str = "\
usage: e_computation [digits] [output-file] [tuning]
       e_computation bench <digits> <repetitions> <serial|parallel> [tuning]
       e_computation bench-e <digits> <repetitions> [tuning]
       e_computation bench-memory <digits> <repetitions> <serial|parallel> [tuning]
       e_computation bench-alloc <digits> <serial|parallel> [tuning]
       e_computation bench-phases <digits> <repetitions> <serial|parallel> [malachite|gmp] [tuning]
       e_computation bench-backends <digits> <repetitions> [tuning]
tuning: --leaf-terms <n> (default 32)  --parallel-cutoff <n> (default 256)";

pub fn run_cli() -> io::Result<()> {
    let mut args: Vec<String> = env::args().skip(1).collect();
    if args.iter().any(|arg| arg == "--help" || arg == "-h") {
        println!("{USAGE}");
        return Ok(());
    }
    let options = take_tuning_flags(&mut args, DEFAULT_OPTIONS)?;

    let command = args.first().map(String::as_str);
    let rest = || args[1..].to_vec();
    match command {
        Some("bench") => bench::run_single(rest(), options),
        Some("bench-e") => bench::run_serial_parallel(rest(), options),
        Some("bench-memory") => bench::run_leaf_buffers(rest(), options),
        Some("bench-alloc") => bench::run_allocation_profile(rest(), options),
        Some("bench-phases") => bench::run_phase_profile(rest(), options),
        Some("bench-backends") => bench::run_backend_comparison(rest(), options),
        _ => run_compute(args, options),
    }
}

/// `[digits] [output-file]`: compute e and print or save it.
fn run_compute(args: Vec<String>, options: ComputeOptions) -> io::Result<()> {
    let mut args = args.into_iter();
    let digits = args
        .next()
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
    if digits > MAX_DIGITS {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "the maximum supported precision is 1,000,000,000 digits",
        ));
    }

    let value = compute_e_with_options(digits, options);
    match output_path {
        Some(path) => File::create(path)?.write_all(value.as_bytes())?,
        None => print!("{value}"),
    }
    Ok(())
}

/// Removes `--leaf-terms <n>` / `--parallel-cutoff <n>` (or the `--flag=n`
/// form) from anywhere in `args` and applies them to `options`.
fn take_tuning_flags(
    args: &mut Vec<String>,
    mut options: ComputeOptions,
) -> io::Result<ComputeOptions> {
    let mut remaining = Vec::with_capacity(args.len());
    let mut iter = std::mem::take(args).into_iter();
    while let Some(arg) = iter.next() {
        let (flag, inline_value) = match arg.split_once('=') {
            Some((flag, value)) => (flag.to_string(), Some(value.to_string())),
            None => (arg.clone(), None),
        };
        let target = match flag.as_str() {
            "--leaf-terms" => &mut options.leaf_terms,
            "--parallel-cutoff" => &mut options.parallel_cutoff,
            _ => {
                remaining.push(arg);
                continue;
            }
        };
        let value = inline_value.or_else(|| iter.next()).ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidInput, format!("{flag} needs a value"))
        })?;
        *target = value
            .parse::<u32>()
            .ok()
            .filter(|&n| n > 0)
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidInput,
                    format!("{flag} must be a positive integer"),
                )
            })?;
    }
    *args = remaining;
    Ok(options)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strings(values: &[&str]) -> Vec<String> {
        values.iter().map(|v| v.to_string()).collect()
    }

    #[test]
    fn tuning_flags_are_removed_and_applied() {
        let mut args = strings(&[
            "bench",
            "--leaf-terms",
            "8",
            "1000",
            "--parallel-cutoff=64",
            "3",
            "serial",
        ]);
        let options = take_tuning_flags(&mut args, DEFAULT_OPTIONS).unwrap();
        assert_eq!(args, strings(&["bench", "1000", "3", "serial"]));
        assert_eq!(options.leaf_terms, 8);
        assert_eq!(options.parallel_cutoff, 64);
    }

    #[test]
    fn invalid_tuning_flags_are_rejected() {
        for bad in [
            &["--leaf-terms"][..],
            &["--leaf-terms", "0"],
            &["--parallel-cutoff=x"],
        ] {
            assert!(take_tuning_flags(&mut strings(bad), DEFAULT_OPTIONS).is_err());
        }
    }
}

mod bignat;
mod division;
mod ntt;

#[cfg(feature = "gmp")]
mod gmp_engine;

use bignat::BigNat;
use rayon::join;
use std::env;
use std::fs::File;
use std::io::{self, Write};
use std::time::Instant;

/// Below this term-count, computing P/Q sequentially beats the overhead of
/// spawning two rayon tasks.
const LEAF_TERMS: u32 = 32;
const PARALLEL_CUTOFF: u32 = 256;

fn binary_split(a: u32, b: u32) -> (BigNat, BigNat) {
    if b - a <= LEAF_TERMS {
        let mut p = BigNat::zero();
        let mut q = BigNat::one();
        for k in (a + 1)..=b {
            p = p.mul_small(k);
            p += &BigNat::one();
            q = q.mul_small(k);
        }
        return (p, q);
    }

    let middle = (a + b) / 2;
    let ((left_p, left_q), (right_p, right_q)) = if b - a >= PARALLEL_CUTOFF {
        join(|| binary_split(a, middle), || binary_split(middle, b))
    } else {
        (binary_split(a, middle), binary_split(middle, b))
    };

    let mut p = &left_p * &right_q;
    p += &right_p;
    let q = &left_q * &right_q;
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

struct Phases {
    binary_split: std::time::Duration,
    division: std::time::Duration,
    base_conversion: std::time::Duration,
}

fn compute_e(digits: usize, phases: Option<&mut Phases>) -> String {
    let n = terms_needed(digits + 16);

    let t0 = Instant::now();
    let (p, q) = binary_split(0, n);
    let split_time = t0.elapsed();

    let t1 = Instant::now();
    let mut numerator = p;
    numerator += &q;
    let scale = BigNat::pow10(digits);
    numerator = &numerator * &scale;
    let (quotient, _remainder) = numerator.div_rem(&q);
    let division_time = t1.elapsed();

    let t2 = Instant::now();
    let mut text = quotient.to_decimal_string();
    let conversion_time = t2.elapsed();

    if let Some(p) = phases {
        p.binary_split = split_time;
        p.division = division_time;
        p.base_conversion = conversion_time;
    }

    if text.len() <= digits {
        text = "0".repeat(digits + 1 - text.len()) + &text;
    }
    let split_at = text.len() - digits;
    format!("{}.{}", &text[..split_at], &text[split_at..])
}

fn peak_memory_kb() -> Option<u64> {
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    for line in status.lines() {
        if let Some(rest) = line.strip_prefix("VmHWM:") {
            return rest.trim().trim_end_matches("kB").trim().parse().ok();
        }
    }
    None
}

fn main() -> io::Result<()> {
    let mut digits: Option<usize> = None;
    let mut output_path: Option<String> = None;
    let mut benchmark = false;
    #[cfg(feature = "gmp")]
    let mut use_gmp = false;

    for arg in env::args().skip(1) {
        match arg.as_str() {
            "--benchmark" => benchmark = true,
            #[cfg(feature = "gmp")]
            "--engine=gmp" => use_gmp = true,
            _ if digits.is_none() => {
                digits = Some(arg.parse().map_err(|_| {
                    io::Error::new(io::ErrorKind::InvalidInput, "digits must be an integer")
                })?)
            }
            _ => output_path = Some(arg),
        }
    }
    let digits = digits.unwrap_or(100);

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

    #[cfg(feature = "gmp")]
    if use_gmp {
        let total_start = Instant::now();
        let value = gmp_engine::compute_e(digits);
        let total_time = total_start.elapsed();
        match output_path {
            Some(ref path) => File::create(path)?.write_all(value.as_bytes())?,
            None => println!("{value}"),
        }
        if benchmark {
            eprintln!("--- benchmark ({digits} digits, engine=gmp) ---");
            eprintln!("Tiempo total: {:?}", total_time);
            if let Some(kb) = peak_memory_kb() {
                eprintln!("Memoria pico: {kb} kB");
            }
        }
        return Ok(());
    }

    let total_start = Instant::now();
    let mut phases = Phases {
        binary_split: std::time::Duration::ZERO,
        division: std::time::Duration::ZERO,
        base_conversion: std::time::Duration::ZERO,
    };
    let value = compute_e(digits, benchmark.then_some(&mut phases));
    let total_time = total_start.elapsed();

    match output_path {
        Some(ref path) => File::create(path)?.write_all(value.as_bytes())?,
        None => println!("{value}"),
    }

    if benchmark {
        eprintln!("--- benchmark ({digits} digits) ---");
        eprintln!("Binary Splitting:   {:?}", phases.binary_split);
        eprintln!("División (Newton):  {:?}", phases.division);
        eprintln!("Conversión Base 10: {:?}", phases.base_conversion);
        eprintln!("Tiempo total:       {:?}", total_time);
        if let Some(kb) = peak_memory_kb() {
            eprintln!("Memoria pico:       {kb} kB");
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const KNOWN_E_100: &str = "2.7182818284590452353602874713526624977572470936999595749669676277240766303535475945713821785251664274";

    #[test]
    fn matches_known_digits_of_e_at_100() {
        assert_eq!(compute_e(100, None), KNOWN_E_100);
    }

    #[test]
    fn matches_known_digits_of_e_at_1000() {
        let reference = include_str!("../tests/fixtures/e_1000.txt");
        let computed = compute_e(1000, None);
        assert_eq!(computed, reference);
    }

    #[test]
    fn matches_known_digits_of_e_at_100_000() {
        let reference = include_str!("../tests/fixtures/e_100000.txt");
        let computed = compute_e(100_000, None);
        assert_eq!(computed, reference);
    }

    #[test]
    fn small_precision_round_trip() {
        assert_eq!(compute_e(1, None), "2.7");
        assert_eq!(compute_e(20, None), "2.71828182845904523536");
    }
}

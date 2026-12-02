use malachite::Natural;
use num_bigint::BigUint;
use std::hint::black_box;
use std::str::FromStr;
use std::time::Instant;

const DEFAULT_DIGITS: [usize; 4] = [1_000, 10_000, 100_000, 1_000_000];
const MAX_DIGITS: usize = 1_000_000;

fn main() {
    let args: Vec<String> = std::env::args()
        .skip(1)
        .filter(|argument| argument != "--bench")
        .collect();
    let (digit_sizes, repetitions) = match args.as_slice() {
        [] => (DEFAULT_DIGITS.to_vec(), 7),
        [digits] => (vec![parse_positive(digits, "digits")], 7),
        [digits, repetitions] => (
            vec![parse_positive(digits, "digits")],
            parse_positive(repetitions, "repetitions"),
        ),
        _ => usage(),
    };
    if repetitions > 100 {
        usage();
    }
    if digit_sizes.iter().any(|&digits| digits > MAX_DIGITS) {
        eprintln!("multiplication benchmark is limited to {MAX_DIGITS} digits");
        std::process::exit(2);
    }

    println!("digits,backend,iterations_per_repetition,repetition,ns_per_multiplication");
    for digits in digit_sizes {
        benchmark_size(digits, repetitions);
    }
}

fn benchmark_size(digits: usize, repetitions: usize) {
    let left_text = decimal_operand(digits, 0x4d59_5df4_d0f3_3173);
    let right_text = decimal_operand(digits, 0x1234_5678_9abc_def1);
    let malachite_left = Natural::from_str(&left_text).expect("valid decimal operand");
    let malachite_right = Natural::from_str(&right_text).expect("valid decimal operand");
    let bigint_left = BigUint::from_str(&left_text).expect("valid decimal operand");
    let bigint_right = BigUint::from_str(&right_text).expect("valid decimal operand");
    assert_eq!(malachite_left.to_string(), bigint_left.to_string());
    assert_eq!(malachite_right.to_string(), bigint_right.to_string());

    let iterations = (100_000 / digits).clamp(1, 100);
    let malachite_warmup = &malachite_left * &malachite_right;
    let bigint_warmup = &bigint_left * &bigint_right;
    assert_eq!(malachite_warmup.to_string(), bigint_warmup.to_string());
    drop((malachite_warmup, bigint_warmup));

    let mut malachite_times = Vec::with_capacity(repetitions);
    let mut bigint_times = Vec::with_capacity(repetitions);
    for repetition in 1..=repetitions {
        let malachite_elapsed = time_malachite(&malachite_left, &malachite_right, iterations);
        let bigint_elapsed = time_bigint(&bigint_left, &bigint_right, iterations);
        malachite_times.push(malachite_elapsed);
        bigint_times.push(bigint_elapsed);
        println!("{digits},malachite,{iterations},{repetition},{malachite_elapsed:.1}");
        println!("{digits},num-bigint,{iterations},{repetition},{bigint_elapsed:.1}");
    }
    println!(
        "# digits={digits},backend=malachite,median_ns_per_multiplication={:.1}",
        median(&mut malachite_times)
    );
    println!(
        "# digits={digits},backend=num-bigint,median_ns_per_multiplication={:.1}",
        median(&mut bigint_times)
    );
}

fn time_malachite(left: &Natural, right: &Natural, iterations: usize) -> f64 {
    let start = Instant::now();
    for _ in 0..iterations {
        let product = black_box(left) * black_box(right);
        drop(black_box(product));
    }
    start.elapsed().as_secs_f64() * 1_000_000_000.0 / iterations as f64
}

fn time_bigint(left: &BigUint, right: &BigUint, iterations: usize) -> f64 {
    let start = Instant::now();
    for _ in 0..iterations {
        let product = black_box(left) * black_box(right);
        drop(black_box(product));
    }
    start.elapsed().as_secs_f64() * 1_000_000_000.0 / iterations as f64
}

fn decimal_operand(digits: usize, seed: u64) -> String {
    let mut state = seed;
    let mut text = String::with_capacity(digits);
    for index in 0..digits {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        let digit = if index == 0 {
            1 + (state % 9) as u8
        } else {
            (state % 10) as u8
        };
        text.push(char::from(b'0' + digit));
    }
    text
}

fn median(values: &mut [f64]) -> f64 {
    values.sort_by(f64::total_cmp);
    let middle = values.len() / 2;
    if values.len().is_multiple_of(2) {
        (values[middle - 1] + values[middle]) / 2.0
    } else {
        values[middle]
    }
}

fn parse_positive(value: &str, name: &str) -> usize {
    let parsed = value.parse::<usize>().unwrap_or_else(|_| usage());
    if parsed == 0 {
        eprintln!("{name} must be positive");
        std::process::exit(2);
    }
    parsed
}

fn usage() -> ! {
    eprintln!("usage: cargo bench --bench multiplication [digits [repetitions]]");
    std::process::exit(2);
}

//! Computing the digits of e with binary splitting, Malachite (or GMP) big
//! integers, and Rayon.
//!
//! Modules:
//! * [`compute`]: the binary-splitting computation, its options and profiling.
//! * [`backend`]: the big-integer backends behind one trait.
//! * [`alloc_stats`]: the optional counting allocator.
//! * [`bench`]: benchmark commands and their shared measurement harness.
//! * [`cli`]: argument parsing and command dispatch.

mod alloc_stats;
mod backend;
mod bench;
mod cli;
mod compute;

pub use cli::run_cli;

#[cfg(target_arch = "wasm32")]
pub use wasm_bindgen_rayon::init_thread_pool;

#[cfg(target_arch = "wasm32")]
mod browser {
    use crate::compute::{DEFAULT_OPTIONS, compute_e_with_options};
    use wasm_bindgen::prelude::*;

    const MAX_BROWSER_DIGITS: u32 = 1_000_000;

    #[wasm_bindgen]
    pub fn compute_e_browser(digits: u32) -> Result<String, JsValue> {
        if !(1..=MAX_BROWSER_DIGITS).contains(&digits) {
            return Err(JsValue::from_str("digits must be between 1 and 1,000,000"));
        }

        Ok(compute_e_with_options(digits as usize, DEFAULT_OPTIONS))
    }
}

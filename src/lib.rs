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
    use crate::backend::BackendKind;
    use crate::compute::{DEFAULT_OPTIONS, PHASE_NAMES, compute_e_with_backend};
    use wasm_bindgen::prelude::*;

    const MAX_BROWSER_DIGITS: u32 = 10_000_000;

    fn check_digits(digits: u32) -> Result<(), JsValue> {
        if (1..=MAX_BROWSER_DIGITS).contains(&digits) {
            Ok(())
        } else {
            Err(JsValue::from_str("digits must be between 1 and 10,000,000"))
        }
    }

    /// Largest precision accepted by the browser exports.
    #[wasm_bindgen]
    pub fn max_browser_digits() -> u32 {
        MAX_BROWSER_DIGITS
    }

    /// Computes e to `digits` decimal places.
    #[wasm_bindgen]
    pub fn compute_e_browser(digits: u32) -> Result<String, JsValue> {
        Ok(compute_e_profiled(digits)?.take_result())
    }

    /// The digits of e plus the wall time of each computation phase.
    #[wasm_bindgen]
    pub struct ProfiledE {
        result: String,
        phase_ms: Vec<f64>,
    }

    #[wasm_bindgen]
    impl ProfiledE {
        /// Moves the result string out (later calls return an empty string),
        /// avoiding a copy of a string that can be 10 MB.
        pub fn take_result(&mut self) -> String {
            std::mem::take(&mut self.result)
        }

        /// Phase times in milliseconds, in the order of [`phase_names`].
        #[wasm_bindgen(getter)]
        pub fn phase_ms(&self) -> Vec<f64> {
            self.phase_ms.clone()
        }
    }

    /// Names of the phases reported by [`ProfiledE::phase_ms`].
    #[wasm_bindgen]
    pub fn phase_names() -> Vec<String> {
        PHASE_NAMES.iter().map(|name| name.to_string()).collect()
    }

    /// Computes e and reports how long each phase took.
    #[wasm_bindgen]
    pub fn compute_e_profiled(digits: u32) -> Result<ProfiledE, JsValue> {
        check_digits(digits)?;
        let (result, phases) = compute_e_with_backend(
            digits as usize,
            DEFAULT_OPTIONS,
            BackendKind::Malachite,
            None,
        );
        Ok(ProfiledE {
            result,
            phase_ms: phases
                .values()
                .iter()
                .map(|&ns| ns as f64 / 1_000_000.0)
                .collect(),
        })
    }
}

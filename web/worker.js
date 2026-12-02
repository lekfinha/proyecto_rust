// Runs the WebAssembly computation off the page's main thread.
//
// Protocol (page -> worker):
//   { type: "init", threads }     load the module and start `threads` Rayon threads
//   { type: "compute", digits }   compute e
// Protocol (worker -> page):
//   { type: "ready", threads, initMs, maxDigits, phaseNames }
//   { type: "result", digits, result, computeMs, phaseMs }
//   { type: "error", stage, fatal, error }
//
// The Rayon thread pool can be started only once per worker, so the page
// creates a new worker to change the thread count or to cancel a computation.

const BUILD_COMMAND =
  "rustup run nightly wasm-pack build --no-opt --target web --out-dir web/pkg . -- -Z build-std=panic_abort,std";

let wasm;

async function initialize(threads) {
  const start = performance.now();
  try {
    wasm = await import("./pkg/e_computation.js");
  } catch (error) {
    throw new Error(
      `Could not load the WebAssembly package in web/pkg/. Build it first with: ${BUILD_COMMAND}` +
        ` (${error instanceof Error ? error.message : error})`,
    );
  }
  await wasm.default();
  await wasm.initThreadPool(threads);
  self.postMessage({
    type: "ready",
    threads,
    initMs: performance.now() - start,
    maxDigits: wasm.max_browser_digits(),
    phaseNames: wasm.phase_names(),
  });
}

function compute(digits) {
  // Time only the computation: module loading and thread start-up happened
  // during initialization, and moving the string out happens afterwards.
  const start = performance.now();
  const profiled = wasm.compute_e_profiled(digits);
  const computeMs = performance.now() - start;
  const phaseMs = Array.from(profiled.phase_ms);
  const result = profiled.take_result();
  profiled.free();
  self.postMessage({ type: "result", digits, result, computeMs, phaseMs });
}

self.addEventListener("message", async ({ data }) => {
  try {
    if (data.type === "init") {
      await initialize(data.threads);
    } else if (data.type === "compute") {
      compute(data.digits);
    }
  } catch (error) {
    self.postMessage({
      type: "error",
      stage: data.type,
      // A WebAssembly trap (for example running out of memory) can leave the
      // module unusable; an invalid argument does not.
      fatal: error instanceof WebAssembly.RuntimeError,
      error: error instanceof Error ? error.message : String(error),
    });
  }
});

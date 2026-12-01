import init, {
  compute_e_browser,
  initThreadPool,
} from "./pkg/e_computation.js";

let runtimeInitialized;

self.addEventListener("message", async ({ data: digits }) => {
  try {
    runtimeInitialized ??= (async () => {
      await init();
      const threadCount = navigator.hardwareConcurrency || 1;
      await initThreadPool(threadCount);
      return threadCount;
    })();
    const threadCount = await runtimeInitialized;
    self.postMessage({ result: compute_e_browser(digits), threadCount });
  } catch (error) {
    self.postMessage({
      error: error instanceof Error ? error.message : String(error),
    });
  }
});

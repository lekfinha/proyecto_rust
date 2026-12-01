from functools import partial
from http.server import SimpleHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path


class CrossOriginIsolatedHandler(SimpleHTTPRequestHandler):
    def end_headers(self):
        self.send_header("Cross-Origin-Opener-Policy", "same-origin")
        self.send_header("Cross-Origin-Embedder-Policy", "require-corp")
        super().end_headers()


if __name__ == "__main__":
    web_root = Path(__file__).resolve().parent
    handler = partial(CrossOriginIsolatedHandler, directory=web_root)
    with ThreadingHTTPServer(("127.0.0.1", 8000), handler) as server:
        print("Serving threaded WASM demo at http://127.0.0.1:8000/")
        server.serve_forever()

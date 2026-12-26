# SPDX-License-Identifier: Apache-2.0
"""Loopback transport for the offline Flatpak lifecycle fixture.

Serve only regular repository objects. Reject one application payload on
request, after plan resolution. Keys, journals and private installation data
are outside the repository root.
"""
from __future__ import annotations

from contextlib import contextmanager
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
import re
import threading
from urllib.parse import unquote, urlsplit

from flatpak_vm import ROOT, require, URL, PORT

MAX_OBJECT = 4 * 1024 * 1024


def public_path(repo: Path, request: str) -> Path | None:
    path = unquote(urlsplit(request).path)
    if not re.fullmatch(r"/(?:summary(?:\.idx)?(?:\.sig)?|config|(?:objects|summaries|refs)/[a-zA-Z0-9_+./-]+)", path):
        return None
    if any(part in ("", "..", ".") for part in path[1:].split("/")):
        return None
    candidate = repo / path[1:]
    if candidate.resolve() != candidate or not candidate.is_file():
        return None
    return candidate


class Repository(BaseHTTPRequestHandler):
    def log_message(self, *_args):
        pass

    def do_HEAD(self):
        self.respond(False)

    def do_GET(self):
        self.respond(True)

    def respond(self, body):
        path = public_path(ROOT / "repo", self.path)
        if path is None or path.stat().st_size > MAX_OBJECT:
            self.send_error(404)
            return
        # Block only the app's large, unique object. In a new installation
        # the runtime must be able to finish before this fault is injected.
        if (path.suffix == ".filez" and path.stat().st_size >= 384 * 1024
                and (ROOT / "block-payload").exists()):
            self.server.denied.set()
            self.send_error(404)
            return
        data = path.read_bytes()
        self.send_response(200)
        self.send_header("Content-Type", "application/octet-stream")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        if body:
            self.wfile.write(data)
            if path.suffix == ".filez":
                with self.server.lock:
                    self.server.payload_bytes += len(data)


@contextmanager
def serve():
    """Serve a single bounded, loopback-only repository during one worker call."""
    with ThreadingHTTPServer(("127.0.0.1", PORT), Repository) as server:
        require(URL == f"http://127.0.0.1:{server.server_port}", "Unexpected fixture address.")
        server.denied = threading.Event()
        server.lock = threading.Lock()
        server.payload_bytes = 0
        thread = threading.Thread(target=server.serve_forever, args=(0.05,), daemon=True)
        thread.start()
        try:
            yield server
        finally:
            server.shutdown()
            thread.join(timeout=5)
            require(not thread.is_alive(), "Fixture HTTP server did not stop.")

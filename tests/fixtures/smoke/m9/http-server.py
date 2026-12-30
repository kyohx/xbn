"""Serve deterministic HTTP and TLS fixtures on three loopback ports."""

import faulthandler
import http.server
import pathlib
import socketserver
import ssl
import sys
import threading
import time
import urllib.parse


class Handler(http.server.BaseHTTPRequestHandler):
    def log_message(self, format, *args):
        pass

    def reply(self, status, body=b"", headers=(), delay=0):
        self.send_response(status)
        self.send_header("Content-Length", str(len(body)))
        for key, value in headers:
            self.send_header(key, value)
        self.end_headers()
        if delay:
            time.sleep(delay)
        try:
            self.wfile.write(body)
        except (BrokenPipeError, ConnectionResetError, ssl.SSLError):
            pass

    def redirect(self, path):
        self.reply(302, headers=[("Location", path)])

    def do_GET(self):
        if self.path == "/same":
            self.redirect("/headers")
        elif self.path == "/cross":
            self.redirect(f"http://127.0.0.1:{second.server_port}/headers")
        elif self.path.startswith("/query?"):
            pairs = urllib.parse.parse_qsl(urllib.parse.urlsplit(self.path).query,
                                           strict_parsing=True, errors="strict")
            if len(pairs) == 1 and pairs[0][0] == "q":
                self.reply(200, pairs[0][1].encode("utf-8"))
            else:
                self.reply(400)
        elif self.path == "/headers":
            body = self.headers.get("X-Test", "absent").encode()
            self.reply(200, body, [("Set-Cookie", "one"), ("Set-Cookie", "two")])
        elif self.path == "/invalid":
            self.reply(404, b"\x00\xff\x80")
        elif self.path == "/empty":
            self.reply(200)
        elif self.path == "/slow":
            self.reply(200, b"slow", delay=0.6)
        elif self.path == "/downgrade":
            self.redirect(f"http://127.0.0.1:{first.server_port}/empty")
        elif self.path.startswith(("/chain/", "/slow-chain/")):
            prefix, count = self.path.rsplit("/", 1)
            remaining = int(count)
            if prefix == "/slow-chain":
                time.sleep(0.08)
            if remaining:
                self.redirect(f"{prefix}/{remaining - 1}")
            else:
                self.reply(200)
        else:
            self.reply(500)

    def receive(self):
        length = int(self.headers.get("Content-Length", "0"))
        data = self.rfile.read(length)
        if self.path == "/same":
            self.redirect("/headers")
        else:
            self.reply(200, self.command.encode() + b":" + data)

    do_POST = do_PUT = do_PATCH = do_DELETE = receive


class LoopbackServer(http.server.ThreadingHTTPServer):
    def server_bind(self):
        # HTTPServer's default bind reverse-resolves the address. These fixtures
        # only need numeric loopback endpoints, including during startup.
        socketserver.TCPServer.server_bind(self)
        self.server_name, self.server_port = self.server_address


def server():
    return LoopbackServer(("127.0.0.1", 0), Handler)


def main():
    global first, second, secure
    # Preserve the blocked startup stack in the existing CI server log before
    # the smoke runners' startup deadlines; cancel once readiness is published.
    faulthandler.dump_traceback_later(5)
    print("Binding loopback listeners", flush=True)
    first, second, secure = server(), server(), server()
    print("Configuring TLS", flush=True)
    context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    context.load_cert_chain(sys.argv[2], sys.argv[3])
    secure.socket = context.wrap_socket(secure.socket, server_side=True)
    print("Starting request handlers", flush=True)
    for endpoint in (first, second, secure):
        threading.Thread(target=endpoint.serve_forever, daemon=True).start()
    path = pathlib.Path(sys.argv[1])
    path.write_text(f"{first.server_port} {secure.server_port}\n", encoding="utf-8")
    faulthandler.cancel_dump_traceback_later()
    print("HTTP/TLS fixtures ready", flush=True)
    threading.Event().wait()


if __name__ == "__main__":
    main()

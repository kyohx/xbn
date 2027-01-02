#!/usr/bin/env python3
"""Verify the real TCP chat example with multiple processes and independent stdin pipes."""
import argparse
import os
from pathlib import Path
import queue
import runpy
import socket
import subprocess
import sys
import tempfile
import threading
import time

ROOT = Path(__file__).resolve().parents[1]
smoke = runpy.run_path(str(ROOT / "tests/stdlib-smoke.py"))
spawn, stop_tree = smoke["spawn"], smoke["stop_tree"]


class Peer:
    def __init__(self, command, mode, port):
        self.process = spawn(
            [*command, mode, str(port)],
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            text=True,
            encoding="utf-8",
            bufsize=1,
        )
        self.lines = []
        self.events = queue.Queue()
        self.reader = threading.Thread(target=self.read_output, daemon=True)
        self.reader.start()

    def read_output(self):
        for line in self.process.stdout:
            self.events.put(line.rstrip("\r\n"))
        self.events.put(None)

    def expect(self, text, timeout=10):
        until = time.monotonic() + timeout
        while True:
            remaining = until - time.monotonic()
            if remaining <= 0:
                raise AssertionError((text, self.lines, self.process.poll()))
            try:
                line = self.events.get(timeout=remaining)
            except queue.Empty:
                raise AssertionError((text, self.lines, self.process.poll())) from None
            if line is None:
                raise AssertionError((text, self.lines, self.process.poll()))
            self.lines.append(line)
            if text in line:
                return

    def expect_all(self, texts, timeout=10):
        waiting = set(texts)
        until = time.monotonic() + timeout
        while waiting:
            remaining = until - time.monotonic()
            if remaining <= 0:
                raise AssertionError((waiting, self.lines, self.process.poll()))
            try:
                line = self.events.get(timeout=remaining)
            except queue.Empty:
                raise AssertionError((waiting, self.lines, self.process.poll())) from None
            if line is None:
                raise AssertionError((waiting, self.lines, self.process.poll()))
            self.lines.append(line)
            waiting = {text for text in waiting if text not in line}

    def send(self, text):
        self.process.stdin.write(text + "\n")
        self.process.stdin.flush()

    def eof(self):
        self.process.stdin.close()

    def wait(self, status=0):
        actual = self.process.wait(timeout=10)
        error = self.process.stderr.read()
        assert actual == status and not error, (actual, error, self.lines)

    def close(self):
        if self.process.poll() is None:
            stop_tree(self.process)
        self.reader.join(timeout=5)
        for stream in (self.process.stdin, self.process.stdout, self.process.stderr):
            if not stream.closed:
                stream.close()


def free_port():
    with socket.socket() as listener:
        listener.bind(("127.0.0.1", 0))
        return listener.getsockname()[1]


def chat(command, server_command):
    port = free_port()
    peers = []

    def start(mode):
        peer = Peer(server_command if mode == "server" else command, mode, port)
        peers.append(peer)
        return peer

    def join(server, number):
        peer = start("client")
        peer.expect("接続しました。")
        server.expect(f"client#{number} が参加しました。")
        peer.expect(f"server> client#{number} が参加しました。")
        return peer

    try:
        server = start("server")
        server.expect("で接続を待っています。")
        server.expect("サーバーを開始しました。")
        first = join(server, 1)
        second = join(server, 2)
        first.expect("server> client#2 が参加しました。")
        # Messages flow independently, without alternating turns.
        first.send("first-1")
        first.send("first-2")
        server.expect("client#1> first-1")
        server.expect("client#1> first-2")
        second.expect("client#1> first-1")
        second.expect("client#1> first-2")
        second.send("second-1")
        second.send("second-2")
        server.expect("client#2> second-1")
        server.expect("client#2> second-2")
        first.expect("client#2> second-1")
        first.expect("client#2> second-2")
        # Simultaneous client and server sends.
        first.send("crossed-client")
        server.send("crossed-server")
        server.expect("client#1> crossed-client")
        first.expect("server> crossed-server")
        second.expect_all(("client#1> crossed-client", "server> crossed-server"))
        first.send("/quit")
        first.wait()
        server.expect("client#1 が退出しました。")
        second.expect("server> client#1 が退出しました。")
        third = join(server, 3)
        second.expect("server> client#3 が参加しました。")
        third.send("after-join")
        server.expect("client#3> after-join")
        second.expect("client#3> after-join")
        # Abrupt disconnect must not stop the server or remaining clients.
        stop_tree(third.process)
        server.expect("client#3 が退出しました。")
        second.expect("server> client#3 が退出しました。")
        second.send("after-disconnect")
        server.expect("client#2> after-disconnect")
        fourth = join(server, 4)
        second.expect("server> client#4 が参加しました。")
        # Keep a full-size UTF-8 body; its sender label is a separate frame.
        body = "あ" * 1365 + "a"
        second.send(body)
        assert len(body.encode("utf-8")) == 4096
        server.expect("client#2> " + body)
        fourth.expect("client#2> " + body)
        second.send(body + "b")
        second.expect("メッセージは UTF-8 で4096バイトまでです。")
        second.send("after-limit")
        server.expect("client#2> after-limit")
        fourth.expect("client#2> after-limit")
        # Server shutdown closes all shared connections, not blocked stdin.
        time.sleep(0.05)
        server.send("/quit")
        for peer in (second, fourth):
            peer.expect("サーバーがチャットを終了しました。")
            peer.expect("入力待ちの場合は Enter または EOF で終了してください。")
            assert peer.process.poll() is None, peer.lines
        server.wait()
        second.send("")
        fourth.eof()
        second.wait()
        fourth.wait()
        print("multiclient chat: crossed sends, dynamic joins/leaves, disconnect, frame limit and shutdown passed", flush=True)
    finally:
        for peer in reversed(peers):
            peer.close()


def capacity(command):
    port = free_port()
    server = Peer(command, "server", port)
    sockets = []
    try:
        server.expect("で接続を待っています。")
        server.expect("サーバーを開始しました。")
        for number in range(1, 9):
            connection = socket.create_connection(("127.0.0.1", port), timeout=10)
            sockets.append(connection)
            server.expect(f"client#{number} が参加しました。")
        with socket.create_connection(("127.0.0.1", port), timeout=10) as refused:
            with refused.makefile("rb") as messages:
                assert messages.readline() == b"server\n"
                assert messages.readline().decode("utf-8") == "参加者が上限に達しました。\n"
                assert messages.readline() == b""
        sockets[0].close()
        server.expect("client#1 が退出しました。")
        sockets.append(socket.create_connection(("127.0.0.1", port), timeout=10))
        server.expect("client#9 が参加しました。")
        server.send("/quit")
        server.wait()
        print("multiclient chat: eight-client limit and reuse passed", flush=True)
    finally:
        for connection in sockets:
            connection.close()
        server.close()


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("xbn", type=Path)
    smoke["add_program_options"](parser)
    args = parser.parse_args()
    if sys.platform == "darwin":
        raise SystemExit("Run in Linux/Windows; do not open a loopback listener on the macOS host")
    xbn = args.xbn.resolve(strict=True)
    source = ROOT / "examples/tcp-chat.xbn"
    subprocess.run([str(xbn), "check", str(source)], check=True, timeout=60)
    with tempfile.TemporaryDirectory(prefix="xbn-tcp-chat-") as directory:
        # Killed run invocations may not remove their own native temporary files.
        # Keep those files within this enclosing temporary directory.
        for name in ("TMPDIR", "TMP", "TEMP"):
            os.environ[name] = directory
        command = smoke["prepare_program"](xbn, source, Path(directory),
                                           **smoke["program_options"](args))
        # Keep one server launched by the CLI to exercise live stdin/stdout
        # forwarding. The five other processes reuse the suite's executable.
        chat(command, [xbn, "run", source, "--"])
        capacity(command)


if __name__ == "__main__":
    main()

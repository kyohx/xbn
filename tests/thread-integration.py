#!/usr/bin/env python3
"""Run XBN worker/channel end-to-end tests with bounded child processes."""

import argparse
from contextlib import contextmanager
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import os
import queue
import re
from pathlib import Path
import runpy
import subprocess
import sys
import tempfile
import threading

ROOT = Path(__file__).resolve().parents[1]
FIXTURES = ROOT / "tests/fixtures/thread"
smoke = runpy.run_path(str(ROOT / "tests/stdlib-smoke.py"))
spawn, stop_tree = smoke["spawn"], smoke["stop_tree"]


def execute(command, *, status=0, out=b"", err=b"", stderr_contains=(), cwd=None,
            env=None, timeout=60):
    process = spawn(command, cwd=cwd, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE,
                    stderr=subprocess.PIPE, env=env)
    try:
        stdout, stderr = process.communicate(timeout=timeout)
    except BaseException as error:
        stop_tree(process, primary_error=error)
        raise
    message = (f"{command}\nstatus={process.returncode}\n"
               f"stdout={stdout!r}\nstderr={stderr!r}")
    assert process.returncode == status, message
    if out is not None:
        assert out == stdout, message
    if err is not None:
        assert err == stderr, message
    for part in stderr_contains:
        assert part.encode("utf-8") in stderr, message
    assert "生存オブジェクト".encode() not in stderr, message
    return stdout, stderr


def build(xbn, source, work):
    executable = work / (source.stem + (".exe" if os.name == "nt" else ".bin"))
    execute([xbn, "build", source, "-o", executable], cwd=source.parent, timeout=90)
    return executable


def program(xbn, source, work, standalone=False):
    if standalone:
        return [build(xbn, source, work)]
    return [xbn, "run", source, "--"]


def case(xbn, work, name, out, *args, standalone=False, **options):
    print(f"  {name}", flush=True)
    command = program(xbn, FIXTURES / (name + ".xbn"), work, standalone)
    return execute([*command, *args], cwd=work, out=out, **options)


def checks(xbn, work):
    # Each source is valid for a direct call on main, except signatures with
    # prohibited channels and wrong spawn forms. Test both paths when possible
    # to ensure that a diagnostic is specifically caused by thread safety.
    tests = {
        "global-read": ('let g = 1\nfunc worker()\n    print(g)\nendfunc', "worker()", "thread.spawn(worker)", "ワーカー"),
        "global-write": ('let g = 1\nfunc worker()\n    g = 2\nendfunc', "worker()", "thread.spawn(worker)", "ワーカー"),
        "global-element": ('let g = [1]\nfunc worker()\n    g[0] = 2\nendfunc', "worker()", "thread.spawn(worker)", "ワーカー"),
        "indirect-call": ('func target()\nendfunc\nfunc worker()\n    let f = target\n    f()\nendfunc', "worker()", "thread.spawn(worker)", "ワーカー"),
        "generic-global": ('let g = 1\nfunc helper[T](x: T) -> T\n    print(g)\n    return x\nendfunc\nfunc worker()\n    helper[int](3)\nendfunc', "worker()", "thread.spawn(worker)", "ワーカー"),
        "worker-exit": ('import system\nfunc worker()\n    system.exit(0, now=true)\nendfunc', "worker()", "thread.spawn(worker)", "ワーカー"),
        "worker-exit-normal": ('import system\nfunc worker()\n    system.exit(0)\nendfunc', "worker()", "thread.spawn(worker)", "ワーカー"),
        "nested-spawn": ('func child()\nendfunc\nfunc worker()\n    thread.spawn(child)\nendfunc', "worker()", "thread.spawn(worker)", "ワーカー"),
        "callback": ('import system\nimport test\nfunc callback()\n    system.exit(0)\n    throw ValueError("x")\nendfunc\nfunc worker()\n    test.assert_throws[ValueError](callback)\nendfunc', "worker()", "thread.spawn(worker)", "ワーカー"),
        "unknown-callback": ('import test\nfunc callback()\n    throw ValueError("x")\nendfunc\nfunc worker()\n    let f = callback\n    test.assert_throws[ValueError](f)\nendfunc', "worker()", "thread.spawn(worker)", "ワーカー"),
        "with-enter": ('import system\nstruct Guard implements ContextManager[int]\n    func enter() -> int\n        system.exit(0)\n        return 1\n    endfunc\n    func exit()\n    endfunc\nendstruct\nfunc worker()\n    with n = Guard()\n        print(n)\n    endwith\nendfunc', "worker()", "thread.spawn(worker)", "ワーカー"),
        "with-exit": ('import system\nstruct Guard implements ContextManager[int]\n    func enter() -> int\n        return 1\n    endfunc\n    func exit()\n        system.exit(0)\n    endfunc\nendstruct\nfunc worker()\n    with n = Guard()\n        print(n)\n    endwith\nendfunc', "worker()", "thread.spawn(worker)", "ワーカー"),
        "file-input": ('import files\nfunc worker(f: files.File)\n    files.close(f)\nendfunc', 'worker(files.open("x", "rb"))', 'thread.spawn(worker, files.open("x", "rb"))', ""),
        "file-return": ('import files\nfunc worker() -> files.File\n    return files.open("x", "rb")\nendfunc', "worker()", "thread.spawn(worker)", ""),
        "file-private": ('import files\nstruct Hidden\n    private file: files.File\n    init()\n        self.file = files.open("x", "rb")\n    endinit\nendstruct\nfunc worker(hidden: Hidden)\nendfunc', "worker(Hidden())", "thread.spawn(worker, Hidden())", ""),
        "endpoint-return": ('func worker() -> thread.Sender[int]\n    let ch = thread.channel[int](1)\n    return ch.take_sender()\nendfunc', "worker()", "thread.spawn(worker)", ""),
        "factory-input": ('func worker(ch: thread.Channel[int])\nendfunc', "worker(thread.channel[int](1))", "thread.spawn(worker, thread.channel[int](1))", ""),
        "handle-input": ('func child()\nendfunc\nfunc worker(h: thread.Thread[void])\nendfunc', "worker(thread.spawn(child))", "thread.spawn(worker, thread.spawn(child))", ""),
        "function-input": ('func target()\nendfunc\nfunc worker(f: func())\nendfunc', "worker(target)", "thread.spawn(worker, target)", ""),
        "stream-input": ('import files\nfunc worker(s: stream[str])\nendfunc', 'worker(files.lines("x"))', 'thread.spawn(worker, files.lines("x"))', ""),
        "stream-return": ('import files\nfunc worker() -> stream[str]\n    return files.lines("x")\nendfunc', "worker()", "thread.spawn(worker)", ""),
        "listener-return": ('import net\nfunc worker() -> net.TcpListener\n    return net.tcp_listen("127.0.0.1", 0)\nendfunc', "worker()", "thread.spawn(worker)", ""),
        "listener-message": ("import net", "", "thread.channel[net.TcpListener](1)", ""),
        "listener-nested-message": ("import net\nstruct Box\n    listeners: net.TcpListener?[]\nendstruct", "", "thread.channel[Box](1)", ""),
        "udp-return": ('import net\nfunc worker() -> net.UdpSocket\n    return net.udp_bind("127.0.0.1", 0)\nendfunc', 'worker()', 'thread.spawn(worker)', ""),
        "udp-message": ("import net", "", "thread.channel[net.UdpSocket](1)", ""),
        "udp-nested-message": ("import net\nstruct Box\n    sockets: net.UdpSocket?[]\nendstruct", "", "thread.channel[Box](1)", ""),
        "tcp-return": ('import net\nfunc worker() -> net.TcpStream\n    return net.tcp_connect("127.0.0.1", 1234)\nendfunc', "worker()", "thread.spawn(worker)", ""),
        "tcp-message": ("import net", "", "thread.channel[net.TcpStream](1)", ""),
        "tcp-nested-message": ("import net\nstruct Box\n    sockets: net.TcpStream?[]\nendstruct", "", "thread.channel[Box](1)", ""),
        "removed-shared-type": ("import net", "", "let peer: net.SharedTcpStream? = null", ""),
        "removed-share-function": ("import net", "", 'net.tcp_share(net.tcp_connect("127.0.0.1", 1234))', ""),
        "function-value-target": ('func worker()\nendfunc', "", "let f = worker\n    thread.spawn(f)", ""),
        "nested-target": ("", "", "func inner()\n    endfunc\n    thread.spawn(inner)", ""),
        "method-target": ('struct Worker\n    func run()\n    endfunc\nendstruct', "", "let w = Worker()\n    thread.spawn(w.run)", ""),
        "too-many-args": ('func worker(x: int, y: int)\nendfunc', "worker(1, 2)", "thread.spawn(worker, 1, 2)", ""),
        "constant-write": ("", "", "thread.MAX_THREADS = 12", ""),
        "endpoint-message": ("", "", "thread.channel[thread.Sender[int]](1)", ""),
        "factory-message": ("", "", "thread.channel[thread.Channel[int]](1)", ""),
        "handle-message": ("", "", "thread.channel[thread.Thread[int]](1)", ""),
        "nested-message": ("struct Input\n    endpoints: thread.Sender[int][]\nendstruct", "", "thread.channel[Input](1)", ""),
    }
    for name, (decl, valid, invalid, marker) in tests.items():
        fixture = work / f"negative-{name}.xbn"
        def write(statement):
            fixture.write_text("import thread\n" + decl + "\nfunc main()\n    "
                               + statement + "\nendfunc\n", encoding="utf-8")
        if valid:
            write(valid)
            execute([xbn, "check", fixture], cwd=work)
        write(invalid)
        execute([xbn, "check", fixture], cwd=work, status=1, err=None,
                stderr_contains=(marker,) if marker else ())
    print(f"  {len(tests)} compile-time rejections", flush=True)


def existing_api_cases(xbn, work):
    # Reuse the existing public API conformance tests inside four real workers.
    # No duplicate expected values, no invocation through a dynamic callback.
    suite = work / "api-suite"
    suite.mkdir()
    names = ("m9/test_base64", "m9/test_math", "m9/test_regex_matches",
             "m9/test_rfc3339", "m9/test_string_operations", "m9/test_url",
             "m9/test_http_options", "m7/test_array_order", "m7/test_associative_index")
    modules = []
    count = 0
    for name in names:
        original = ROOT / "tests/fixtures/smoke" / (name + ".xbn")
        contents = original.read_text(encoding="utf-8")
        tests = re.findall(r"^func (test_[A-Za-z0-9_]+)\(\)", contents, re.MULTILINE)
        assert tests, name
        count += len(tests)
        module = original.stem.removeprefix("test_")
        modules.append(module)
        body = "\n".join("    " + test + "()" for test in tests)
        (suite / (module + ".xbn")).write_text(contents + "\npub func exercise()\n"
                                                + body + "\nendfunc\n", encoding="utf-8")
    imports = "\n".join("import ." + module for module in modules)
    calls = "\n".join("    " + module + ".exercise()" for module in modules)
    source = suite / "main.xbn"
    source.write_text(f"""import thread
import test
{imports}
func worker(gate: thread.Receiver[int])
    gate.receive(timeout=10.0)
{calls}
endfunc
func main()
    let ch = thread.channel[int](4)
    let tx = ch.take_sender()
    let rx = ch.take_receiver()
    let workers: thread.Thread[void][] = []
    for i = 1 to 4
        append(workers, thread.spawn(worker, rx))
    next
    rx.close()
    for i = 1 to 4
        tx.send(i)
    next
    tx.close()
    for h in workers
        h.join(timeout=30.0)
    next
    print("API suite ok")
endfunc
""", encoding="utf-8")
    execute([xbn, "run", source], cwd=suite, out=b"API suite ok\n", timeout=120)
    print(f"  {count} existing API test functions in four workers", flush=True)


class Handler(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_GET(self):
        message = self.path
        if self.headers.get("X-Thread"):
            message += ":" + self.headers["X-Thread"]
        self.reply(message.encode())

    do_DELETE = do_GET

    def do_POST(self):
        self.reply(self.rfile.read(int(self.headers.get("Content-Length", "0"))))

    do_PUT = do_PATCH = do_POST

    def reply(self, data):
        self.send_response(200)
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)


@contextmanager
def server():
    with ThreadingHTTPServer(("127.0.0.1", 0), Handler) as http:
        worker = threading.Thread(target=http.serve_forever, daemon=True)
        worker.start()
        try:
            yield f"http://127.0.0.1:{http.server_port}"
        finally:
            http.shutdown()
            worker.join(timeout=5)


def sdk_cases(xbn, work, app):
    # The caller has already built the signed packages and written xbn.toml.
    for name in ("sdk-tls", "sdk-hooks"):
        local = app / ("thread265-" + name + ".xbn")
        directory = work / name
        directory.mkdir()
        local.write_bytes((FIXTURES / (name + ".xbn")).read_bytes())
        try:
            command = program(xbn, local, work)
            env = dict(os.environ)
            env["XBN_TEST_SDK_HOOKS"] = ""
            env["XBN_TEST_SDK_DROPS"] = "1"
            env["XBN_TEST_SDK_THREAD_TLS_DIR"] = str(directory)
            if name == "sdk-tls":
                _, err = execute([*command, directory], cwd=app, out=b"sdk tls ok\n",
                                 err=None, env=env)
            else:
                _, err = execute([*command, directory], cwd=app,
                                 out=b"main\n[worker]\n", err=None, env=env)
                assert (directory / "before-thread-exit").read_text() == "done"
                assert (directory / "tls-completed").read_text() == "complete"
            hooks = [line for line in err.splitlines() if line.startswith(b"hook:")]
            # sdk-tls imports words only; sdk-hooks imports both modules.
            expected = [b"hook:words.init", b"hook:words.finish"] if name == "sdk-tls" else [
                b"hook:words.init", b"hook:counts.init", b"hook:counts.finish", b"hook:words.finish"]
            assert hooks == expected, (name, err)
            assert b"finalize preceded worker TLS cleanup" not in err, err
        finally:
            local.unlink()
    # Confirm the same signatures are callable on main, but the compiler must
    # reject unverified native and precompiled XBN calls from worker code.
    for module, expression in [("counts", 'counts.sum_values("1,2")'),
                               ("words", "words.new_counter(1)"),
                               ("numbers", "numbers.twice(3)")]:
        local = app / "thread265-rejected.xbn"
        try:
            def write(call):
                local.write_text(f"import thread\nimport {module}\nfunc worker()\n"
                                 f"    {expression}\nendfunc\nfunc main()\n    {call}\nendfunc\n",
                                 encoding="utf-8")
            write("worker()")
            execute([xbn, "check", local], cwd=app)
            write("thread.spawn(worker)")
            execute([xbn, "check", local], cwd=app, status=1, err=None,
                    stderr_contains=("ワーカー",))
        finally:
            local.unlink()
    print("  native SDK and external XBN thread checks passed", flush=True)


def stdin_cases(xbn, work, standalone, options):
    # The prompt is emitted only after reserving stdin. The external harness
    # opens the gate after reading that prompt, before providing any input.
    fixture = FIXTURES / "stdin.xbn"
    command = (program(xbn, fixture, work, standalone) if standalone else
               smoke["prepare_program"](xbn, fixture, work, **options))
    for mode, owner, conflict, payload, expected in (
        ("worker", b"worker owner",
         b"main rejected", b"one\r\nsecond\n\xff\nlast",
         [b"first one", b"second second", b"invalid UTF-8", b"after invalid last",
          b"EOFError", b"after EOF true"]),
        ("main", b"main owner",
         b"worker rejected", b"main line\nworker line\n",
         [b"main main line", b"worker worker line"]),
        ("workers", b"worker owner",
         b"worker rejected", b"final line\n", [b"first final line"]),
    ):
        gate = work / f"stdin-{mode}.gate"
        # Preserve a worker-owned interactive read through the run CLI.
        owner_command = (program(xbn, fixture, work) if mode == "worker" and not standalone else command)
        process = spawn([*owner_command, mode, str(gate)], cwd=work,
                        stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                        stderr=subprocess.PIPE)
        lines = queue.Queue()

        def pump():
            for line in iter(process.stdout.readline, b""):
                lines.put(line.rstrip(b"\r\n"))
            lines.put(None)

        reader = threading.Thread(target=pump, daemon=True)
        reader.start()
        try:
            assert lines.get(timeout=20) == owner
            gate.touch()
            assert lines.get(timeout=20) == conflict
            process.stdin.write(payload)
            process.stdin.close()
            process.wait(timeout=20)
            reader.join(timeout=5)
            assert not reader.is_alive()
            actual = []
            while True:
                line = lines.get(timeout=5)
                if line is None:
                    break
                actual.append(line)
            assert process.returncode == 0, process.stderr.read()
            assert process.stderr.read() == b""
            assert actual == expected, (mode, actual, expected)
        except BaseException as error:
            if process.poll() is None:
                stop_tree(process, primary_error=error)
            raise
        finally:
            gate.unlink(missing_ok=True)
    print("  stdin contention, sequential reads, UTF-8 and EOF passed", flush=True)


def library_spawn_boundary(xbn, work, standalone):
    """Local source modules may spawn; separately compiled libraries may not."""
    project = work / "library-spawn"
    project.mkdir()
    module = project / "helper.xbn"
    source = ("import thread\nfunc worker(n: int) -> int\n    return n + 1\nendfunc\n"
              "pub func start() -> int\n    return thread.spawn(worker, 41).join()\nendfunc\n")
    module.write_text(source, encoding="utf-8")
    app = project / "app.xbn"
    app.write_text("import .helper\nfunc main()\n    print(helper.start())\nendfunc\n",
                   encoding="utf-8")
    execute(program(xbn, app, project, standalone), cwd=project, out=b"42\n")

    package = project / "helper.xbn.lib"
    for producer in (module, project / "wrapper.xbn"):
        if producer != module:
            producer.write_text("import .helper\npub func start() -> int\n"
                                "    return helper.start()\nendfunc\n", encoding="utf-8")
        execute([xbn, "build", "--emit=lib", producer, "-o", package], cwd=project,
                status=1, err=None, stderr_contains=("XBN 製外部ライブラリ内では thread.spawn を使用できません",))
        assert not package.exists(), package

    # Ordinary XBN external libraries remain usable by a threaded executable.
    module.write_text(source.replace("thread.spawn(worker, 41).join()", "worker(41)"),
                      encoding="utf-8")
    execute([xbn, "build", "--emit=lib", module, "-o", package], cwd=project)
    module.unlink()
    (project / "xbn.toml").write_text('[dependencies]\nhelper = "helper.xbn.lib"\n',
                                      encoding="utf-8")
    app.write_text("import thread\nimport helper\nfunc worker() -> int\n    return 7\nendfunc\n"
                   "func main()\n    print(helper.start(), thread.spawn(worker).join())\nendfunc\n",
                   encoding="utf-8")
    execute(program(xbn, app, project, standalone), cwd=project, out=b"42 7\n")
    print("  external library spawn boundary passed", flush=True)


def socket_public_api(xbn, work, standalone, network, legacy=None):
    project = work / "socket-public"
    project.mkdir()
    source = project / "sockets.xbn"
    package = project / "sockets.xbn.lib"
    source.write_text("""import net
pub func open(host: str, port: int) -> net.TcpStream
    return net.tcp_connect(host, port)
endfunc
pub func keep(socket: net.TcpStream) -> net.TcpStream
    return socket
endfunc
pub func read(socket: net.TcpStream, count: int) -> bytes
    return net.tcp_read(socket, count)
endfunc
pub func write(socket: net.TcpStream, data: bytes)
    net.tcp_write(socket, data)
endfunc
pub func closed(socket: net.TcpStream) -> bool
    return is_closed(socket)
endfunc
pub func close(socket: net.TcpStream)
    socket.close()
endfunc
pub func listen_tcp() -> net.TcpListener
    return net.tcp_listen("127.0.0.1", 0)
endfunc
pub func accept_tcp(listener: net.TcpListener) -> net.TcpStream
    return net.tcp_accept(listener)
endfunc
pub func listener_port(listener: net.TcpListener) -> int
    return net.tcp_local_port(listener)
endfunc
pub func close_listener(listener: net.TcpListener)
    net.tcp_close(listener)
endfunc
pub func bind_udp() -> net.UdpSocket
    return net.udp_bind("127.0.0.1", 0)
endfunc
pub func send_udp(s: net.UdpSocket, port: int, data: bytes)
    net.udp_send(s, "127.0.0.1", port, data)
endfunc
pub func recv_udp(s: net.UdpSocket) -> net.Datagram
    return net.udp_recv(s)
endfunc
pub func close_udp(s: net.UdpSocket)
    s.close()
endfunc
""", encoding="utf-8")
    execute([legacy or xbn, "build", "--emit=lib", source, "-o", package], cwd=project)
    source.unlink()
    (project / "xbn.toml").write_text('[dependencies]\nsockets = "sockets.xbn.lib"\n',
                                      encoding="utf-8")
    app = project / "main.xbn"
    app.write_text("""import net
import sockets
import thread
import test
func read_one(socket: net.TcpStream) -> str
    return decode(net.tcp_read(socket, 1))
endfunc
struct UdpAliases
    first: net.UdpSocket
    second: net.UdpSocket
endstruct
func receive(s: net.UdpSocket) -> net.Datagram
    return net.udp_recv(s)
endfunc
func fail(s: net.UdpSocket)
    throw ValueError("worker failure")
endfunc
func close_aliases(args: UdpAliases)
    with s = args.first
        test.assert(not s.is_closed())
    endwith
    test.assert(args.second.is_closed())
endfunc
func await_close(s: net.UdpSocket) -> bool
    try
        net.udp_recv(s)
    catch err: NetworkError
        return true
    endtry
    return false
endfunc
struct ListenerAliases
    first: net.TcpListener
    second: net.TcpListener
endstruct
func accept_one(listener: net.TcpListener) -> int
    with peer = net.tcp_accept(listener, timeout=5.0)
        let data = net.tcp_read(peer, 1)
        return int(data[0])
    endwith
endfunc
struct AcceptAfterDisconnect
    listener: net.TcpListener
    ready: thread.Sender[int]
endstruct
func accept_after_disconnect(args: AcceptAfterDisconnect) -> int
    try
        with peer = net.tcp_accept(args.listener, timeout=5.0)
            args.ready.send(1)
            test.assert_equal(len(net.tcp_read(peer, 1)), 0)
            net.tcp_read(peer, 1)
            test.assert(false)
        endwith
    catch error: NetworkError
        test.assert(not args.listener.is_closed())
    endtry
    return accept_one(args.listener)
endfunc
func wait_for_accept(listener: net.TcpListener) -> bool
    try
        with peer = net.tcp_accept(listener)
            return false
        endwith
    catch err: NetworkError
        return listener.is_closed()
    endtry
endfunc
func fail_accept(listener: net.TcpListener)
    throw ValueError("listener worker failure")
endfunc
func close_listener_aliases(args: ListenerAliases)
    with listener = args.first
        test.assert(not listener.is_closed())
    endwith
    test.assert(args.second.is_closed())
endfunc
func test_shared_listener()
    let listener = sockets.listen_tcp()
    let listener_ref = listener
    let port = sockets.listener_port(listener_ref)
    ' Calls through the old ABI and current workers share one listener.
    with client = net.tcp_connect("127.0.0.1", port)
        with peer = sockets.accept_tcp(listener)
            net.tcp_write(client, b"Z")
            test.assert_equal(decode(net.tcp_read(peer, 1)), "Z")
        endwith
    endwith
    let a = thread.spawn(accept_one, listener)
    let b = thread.spawn(accept_one, listener_ref)
    with pa = net.tcp_connect("127.0.0.1", port)
        with pb = net.tcp_connect("127.0.0.1", port)
            net.tcp_write(pa, b"A")
            net.tcp_write(pb, b"B")
            let first = a.join(timeout=5.0)
            let second = b.join(timeout=5.0)
            test.assert((first == 65 and second == 66) or (first == 66 and second == 65))
        endwith
    endwith
    test.assert(not listener_ref.is_closed())
    ' A caught per-connection EOF/NetworkError is not a listener failure.
    let ready = thread.channel[int](1)
    let c = thread.spawn(accept_after_disconnect, AcceptAfterDisconnect(listener, ready.take_sender()))
    with disconnected = net.tcp_connect("127.0.0.1", port)
        test.assert_equal(ready.take_receiver().receive(timeout=5.0), 1)
    endwith
    with client = net.tcp_connect("127.0.0.1", port)
        net.tcp_write(client, b"C")
        test.assert_equal(c.join(timeout=5.0), 67)
    endwith
    let pending = thread.spawn(wait_for_accept, listener_ref)
    thread.spawn(close_listener_aliases, ListenerAliases(listener, listener_ref)).join(timeout=5.0)
    test.assert(pending.join(timeout=5.0))
    test.assert(is_closed(listener_ref))
    sockets.close_listener(listener)
    let other = sockets.listen_tcp()
    let waiting = thread.spawn(wait_for_accept, other)
    let failed = thread.spawn(fail_accept, other)
    try
        failed.join(timeout=5.0)
        test.assert(false)
    catch err: ValueError
    endtry
    test.assert(waiting.join(timeout=5.0))
    test.assert(other.is_closed())
endfunc
func test_shared_udp()
    let s = sockets.bind_udp()
    let other_ref = s
    let port = net.udp_local_port(s)
    let reader = thread.spawn(receive, s)
    sockets.send_udp(other_ref, port, b"")
    let packet = reader.join(timeout=5.0)
    test.assert_equal(len(packet.data), 0)
    test.assert_equal(packet.sender_host, "127.0.0.1")
    test.assert_equal(packet.sender_port, port)
    sockets.send_udp(other_ref, port, b"next")
    test.assert_equal(decode(sockets.recv_udp(s).data), "next")
    test.assert(not other_ref.is_closed())
    thread.spawn(close_aliases, UdpAliases(s, other_ref)).join(timeout=5.0)
    test.assert(is_closed(other_ref))
    sockets.close_udp(other_ref)

    let other = sockets.bind_udp()
    let blocked = thread.spawn(await_close, other)
    let failed = thread.spawn(fail, other)
    try
        failed.join(timeout=5.0)
        test.assert(false)
    catch err: ValueError
    endtry
    test.assert(blocked.join(timeout=5.0))
    test.assert(other.is_closed())
endfunc
func main()
    let listener = net.tcp_listen("127.0.0.1", 0)
    let socket = sockets.open("127.0.0.1", net.tcp_local_port(listener))
    let peer = net.tcp_accept(listener)
    let other_alias = sockets.keep(socket)
    test.assert(not sockets.closed(other_alias))
    let worker = thread.spawn(read_one, socket)
    sockets.write(peer, b"A")
    test.assert_equal(worker.join(timeout=5.0), "A")
    net.tcp_write(other_alias, b"B")
    test.assert_equal(decode(sockets.read(peer, 1)), "B")
    sockets.close(other_alias)
    test.assert(socket.is_closed())
    test.assert(sockets.closed(socket))
    test.assert_equal(len(sockets.read(peer, 1)), 0)
    test.assert(peer.is_closed())
    peer.close()
    listener.close()
    test_shared_udp()
    test_shared_listener()
    print("sockets public ok")
endfunc
""", encoding="utf-8")
    execute([xbn, "check", app], cwd=project)
    if network:
        execute(program(xbn, app, project, standalone), cwd=project, out=b"sockets public ok\n")
    print("  socket public API archive compatibility", flush=True)


def timed_listener_archive(xbn, work, standalone, network, legacy=None):
    # The timed ABI was added after v0.2.5. A separate compiler may provide
    # the already-existing timed symbol without the v0.2.5 build constraint.
    project = work / "timed-listener-api"
    project.mkdir()
    source = project / "timed.xbn"
    package = project / "timed.xbn.lib"
    source.write_text("""import net
pub func accept(listener: net.TcpListener, timeout: float) -> net.TcpStream
    return net.tcp_accept(listener, timeout=timeout)
endfunc
""", encoding="utf-8")
    execute([legacy or xbn, "build", "--emit=lib", source, "-o", package], cwd=project)
    source.unlink()
    (project / "xbn.toml").write_text('[dependencies]\ntimed = "timed.xbn.lib"\n', encoding="utf-8")
    app = project / "main.xbn"
    app.write_text("""import net
import timed
import test
func main()
    with listener = net.tcp_listen("127.0.0.1", 0)
        try
            timed.accept(listener, 0.0)
            test.assert(false)
        catch error: TimeoutError
            test.assert(not listener.is_closed())
        endtry
        with client = net.tcp_connect("127.0.0.1", net.tcp_local_port(listener))
            with peer = timed.accept(listener, 0.0)
                net.tcp_write(client, b"T")
                test.assert_equal(decode(net.tcp_read(peer, 1)), "T")
            endwith
        endwith
        listener.close()
        try
            timed.accept(listener, 0.0)
            test.assert(false)
        catch error: NetworkError
        endtry
    endwith
    print("timed listener ABI ok")
endfunc
""", encoding="utf-8")
    execute([xbn, "check", app], cwd=project)
    if network:
        execute(program(xbn, app, project, standalone), cwd=project, out=b"timed listener ABI ok\n")
    print("  timed listener archive compatibility", flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("xbn", type=lambda p: Path(p).resolve())
    parser.add_argument("--standalone", action="store_true", help="small distribution-only subset")
    parser.add_argument("--shared-tcp", action="store_true", help="include shared TCP and UDP socket fixtures")
    parser.add_argument("--network", action="store_true", help="loopback HTTP and TCP/UDP checks")
    smoke["add_program_options"](parser)
    parser.add_argument("--legacy-xbn", type=lambda p: Path(p).resolve(),
                        help="create TCP/UDP API archive with the older compiler")
    parser.add_argument("--legacy-timed-xbn", type=lambda p: Path(p).resolve(),
                        help="create timed accept archive with the pre-shared-listener compiler")
    parser.add_argument("--sdk-app", type=lambda p: Path(p).resolve(), help="use existing packaged SDK fixture project")
    args = parser.parse_args()
    options = smoke["program_options"](args)
    with tempfile.TemporaryDirectory(prefix="xbn-thread265-") as temporary:
        work = Path(temporary)
        if args.sdk_app:
            sdk_cases(args.xbn, work, args.sdk_app)
            return
        case(args.xbn, work, "basic", b"basic ok\n", standalone=args.standalone)
        case(args.xbn, work, "graph", b"construct 11\ngraph ok\n", standalone=args.standalone)
        library_spawn_boundary(args.xbn, work, args.standalone)
        stdin_cases(args.xbn, work, args.standalone, options)
        socket_public_api(args.xbn, work, args.standalone, args.network or args.shared_tcp,
                       args.legacy_xbn)
        timed_listener_archive(args.xbn, work, args.standalone, args.network or args.shared_tcp,
                               args.legacy_timed_xbn)
        if not args.standalone:
            for name, label in (("stdlib-values", "stdlib values"), ("endpoints", "endpoints"), ("timeout", "timeout"),
                                ("limits", "limits"), ("closure-race", "race"), ("deadline-race", "deadline race"),
                                ("gc-independent", "gc")):
                case(args.xbn, work, name, (label + " ok\n").encode())
            child_env = {**os.environ, "XBN_THREAD265_UNSET": "os-parent"}
            lines, _ = case(args.xbn, work, "standard", None, work, sys.executable, FIXTURES / "process-env.py", env=child_env)
            expected = [f"worker line {i} {n} {'x'*40}".encode() for i in range(1, 9) for n in range(1, 11)]
            assert lines.splitlines()[-1] == b"standard ok", lines
            assert sorted(lines.splitlines()[:-1]) == sorted(expected), lines
            existing_api_cases(args.xbn, work)
            checks(args.xbn, work)
        if not args.standalone:
            exe = smoke["prepare_program"](args.xbn, FIXTURES / "exception-values.xbn", work, **options)
            execute([*exe, "caught"], cwd=work, out=b"exception values ok\n")
            execute([*exe, "unhandled"], cwd=work, status=1, err=None,
                    stderr_contains=("ValueError: copied exception marker", "exception-values.xbn:7:", "exception-values.xbn:36:"))
        shutdown_source = FIXTURES / "shutdown.xbn"
        shutdown = (program(args.xbn, shutdown_source, work, args.standalone) if args.standalone else
                    smoke["prepare_program"](args.xbn, shutdown_source, work, **options))
        normal = b"main finally\nworker eof\nworker finally\n"
        failure = b"main finally\nworker finally\n"
        execute([*shutdown, "normal"], cwd=work, out=normal)
        execute([*shutdown, "exit"], cwd=work, out=normal, status=23)
        # Keep CLI forwarding of an immediate worker shutdown's exit status.
        immediate = shutdown if args.standalone else program(args.xbn, shutdown_source, work)
        execute([*immediate, "now"], cwd=work, status=24)
        if not args.standalone:
            execute([*shutdown, "fail"], cwd=work, out=failure, status=1, err=None,
                    stderr_contains=("KeyError: unreceived worker failure", "shutdown.xbn:22:"))
            execute([*shutdown, "both-fail"], cwd=work, out=failure, status=1, err=None,
                    stderr_contains=("KeyError: unreceived worker failure", "ValueError: main failure priority"))
            execute([*shutdown, "exit-priority"], cwd=work, out=failure, status=23, err=None,
                    stderr_contains=("KeyError: unreceived worker failure",))
        case(args.xbn, work, "stack", b"", status=1, err=None,
             stderr_contains=("ValueError: thread trace marker", "stack.xbn:3:", "stack.xbn:6:", "stack.xbn:9:"), standalone=args.standalone)
        if args.network or args.shared_tcp:
            case(args.xbn, work, "shared-tcp", b"shared tcp ok\n", standalone=args.standalone)
            sample = ROOT / "examples/tcp-worker-pool.xbn"
            execute(program(args.xbn, sample, work, args.standalone), cwd=work, out=b"8 204\n")
        if args.network:
            sample = ROOT / "examples/udp-beacon.xbn"
            execute(program(args.xbn, sample, work, args.standalone), cwd=work,
                    out="観測値: 21.5 °C\n".encode())
            with server() as base:
                case(args.xbn, work, "network", b"network ok\n", base, standalone=args.standalone)
            chat_args = [sys.executable, ROOT / "tests/tcp-chat.py", args.xbn]
            if options.get("native_runtime") is not None:
                chat_args.extend(["--native-runtime", options["native_runtime"],
                                  "--native-libs=" + options["native_libs"]])
            elif options.get("build_once"):
                chat_args.append("--build-once")
            out, _ = execute(chat_args, cwd=work, out=None, timeout=180)
            print(out.decode("utf-8"), end="", flush=True)
    print("Thread integration tests passed", flush=True)


if __name__ == "__main__":
    main()

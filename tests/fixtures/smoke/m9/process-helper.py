"""Portable child for system.run; binary streams avoid console encoding rules."""

import os
import sys


def check_equal(actual, expected, label):
    if actual != expected:
        raise AssertionError(f"{label}: {actual!r} != {expected!r}")


if sys.argv[1] == "echo":
    # Flush both pipes before reading stdin to expose sequential pipe deadlocks.
    sys.stdout.buffer.write(b"o" * 262144)
    sys.stdout.buffer.flush()
    sys.stderr.buffer.write(b"e" * 262144)
    sys.stderr.buffer.flush()
    sys.stdout.buffer.write(sys.stdin.buffer.read())
elif sys.argv[1] == "arguments":
    check_equal(sys.argv[2:], ["two words", 'quote"inside', "trailing\\", "", "日本語", "'; & literal"], "arguments")
    check_equal(os.environ.get("XBN_STDLIB_VALUE"), "child-value", "environment value")
    check_equal("XBN_STDLIB_MISSING" in os.environ, False, "unset environment value")
    check_equal(os.environ.get("XBN_STDLIB_EMPTY"), "", "empty environment value")
    check_equal(sys.stdin.buffer.read(), b"INPUT\x00\xff", "stdin")
    sys.stdout.buffer.write("引数と環境変数".encode("utf-8"))
    sys.stderr.buffer.write(b"error")
    sys.exit(7)
elif sys.argv[1] == "eof":
    check_equal(sys.stdin.buffer.read(), b"", "stdin EOF")
else:
    raise AssertionError(sys.argv)

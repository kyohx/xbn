import os
import sys
assert "XBN_THREAD265_UNSET" not in os.environ
value = os.environ.get("XBN_THREAD265_TEST", "missing")
if sys.argv[1:] == ["echo"]:
    value += ":" + sys.stdin.buffer.read().decode("utf-8")
sys.stdout.write(value)

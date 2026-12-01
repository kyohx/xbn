#!/usr/bin/env python3
"""Check failure capture, timeout and minimization using a controlled probe."""
import importlib.util
import io
from pathlib import Path
import sys
import tempfile
import unittest
from unittest.mock import patch

SPEC = importlib.util.spec_from_file_location("fuzz_syntax", Path(__file__).resolve().parents[1] / "scripts/fuzz-syntax.py")
FUZZ = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(FUZZ)


class RunnerTest(unittest.TestCase):
    def test_failures_are_saved_minimized_and_replayed(self):
        with tempfile.TemporaryDirectory() as directory:
            probe = Path(directory) / "probe.py"
            probe.write_text('import os, pathlib, signal, sys, time\ns = pathlib.Path(os.environ["XBN_FUZZ_INPUT"]).read_text()\nif "SLOW" in s: time.sleep(5)\nif "CRASH" in s: os.kill(os.getpid(), signal.SIGTERM)\nif "CRLF" in s and b"\\r\\n" not in pathlib.Path(os.environ["XBN_FUZZ_INPUT"]).read_bytes(): sys.exit(1)\nsys.exit(1 if "BAD" in s else 0)\n')
            command = [sys.executable, str(probe)]
            invoke = lambda source: FUZZ.invoke(command, source, directory, 0.5, 512)
            self.assertIsNone(invoke("valid")[0])
            self.assertEqual(invoke("SLOW")[0], "timeout")
            self.assertEqual(invoke("CRASH")[0], "crash")
            source = "日本語abcdefghBADijklmnop"
            kind, output = invoke(source)
            self.assertEqual(kind, "property")
            minimum = FUZZ.save_failure(source, kind, output, directory, {"seed": 63}, lambda s: invoke(s)[0] == kind, 10)
            self.assertEqual(invoke(minimum.read_text())[0], kind)
            self.assertLess(len(minimum.read_text()), len(source))
            self.assertTrue(list(Path(directory).glob("*.json")))
            self.assertTrue(list(Path(directory).glob("*.log")))
            replay = Path(directory) / "replay.xbn"
            replay.write_bytes(b"CRLF\r\n")
            # Replay must not normalize the artifact's line endings.
            with patch.object(FUZZ, "build_probe", return_value=command), \
                    patch.object(sys, "argv", ["fuzz-syntax", "--replay", str(replay)]), \
                    patch.object(sys, "stdout", io.TextIOWrapper(io.BytesIO())):
                self.assertEqual(FUZZ.main(), 0)


    def test_mutations_keep_utf8_and_the_generation_budget(self):
        import random
        rng = random.Random(63)
        for _ in range(1000):
            value = FUZZ.mutate(rng, 'let a = "日本語"\r\n', 64)
            self.assertLessEqual(len(value.encode()), 64)
            self.assertEqual(value.encode().decode(), value)


if __name__ == "__main__":
    unittest.main()

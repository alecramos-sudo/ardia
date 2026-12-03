import pathlib
import shutil
import subprocess
import tempfile
import unittest


TESTS = pathlib.Path(__file__).resolve().parent
ROOT = TESTS.parent
SCENARIOS = TESTS / "unpacked_developer_mode" / "scenarios.cc"


@unittest.skipUnless(shutil.which("clang++"), "clang++ is required")
class UnpackedDeveloperModeTests(unittest.TestCase):
    def test_developer_mode_follows_the_last_unpacked_add(self):
        with tempfile.TemporaryDirectory(prefix="ardia-unpacked-mode-") as directory:
            executable = pathlib.Path(directory) / "unpacked-mode"
            build = subprocess.run([
                "clang++", "-std=c++20", "-Wall", "-Wextra", "-Werror", "-g",
                "-fsanitize=address,undefined", "-fno-sanitize-recover=undefined", "-fno-omit-frame-pointer",
                "-I", str(ROOT.parents[2]), str(SCENARIOS), "-o", str(executable),
            ], capture_output=True, text=True, timeout=180)
            self.assertEqual(build.returncode, 0, build.stderr)
            result = subprocess.run([str(executable)], capture_output=True, text=True, timeout=60)
            self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
            self.assertIn("unpacked developer mode scenarios passed", result.stdout)


if __name__ == "__main__":
    unittest.main()

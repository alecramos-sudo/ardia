import pathlib
import re
import shutil
import subprocess
import tempfile
import unittest


TESTS = pathlib.Path(__file__).resolve().parent
ROOT = TESTS.parent
REPO = ROOT.parents[5]
SCENARIOS = TESTS / "adaptive_dark" / "scenarios.cc"
SERVICE = ROOT / "ac_adaptive_dark.cc"
PATCH = REPO / "engine/patches/chromium-adaptive-dark-web-content.patch"
HOOK = "g_ardia_adaptive_dark_web_content"


@unittest.skipUnless(shutil.which("clang++"), "clang++ is required")
class AdaptiveDarkScenarioTests(unittest.TestCase):
    def test_the_policy_follows_dark_mode_the_default_and_each_site(self):
        with tempfile.TemporaryDirectory(prefix="ardia-adaptive-dark-") as directory:
            executable = pathlib.Path(directory) / "adaptive_dark"
            build = subprocess.run([
                "clang++", "-std=c++20", "-Wall", "-Wextra", "-Werror", "-g",
                "-fsanitize=address,undefined", "-fno-sanitize-recover=undefined", "-fno-omit-frame-pointer",
                "-I", str(ROOT.parents[2]), str(SCENARIOS), "-o", str(executable),
            ], capture_output=True, text=True, timeout=180)
            self.assertEqual(build.returncode, 0, build.stderr)
            result = subprocess.run([str(executable)], capture_output=True, text=True, timeout=60)
            self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
            self.assertIn("adaptive dark scenarios passed", result.stdout)


class AdaptiveDarkWiringTests(unittest.TestCase):
    def setUp(self):
        self.patch = PATCH.read_text()
        self.service = SERVICE.read_text()

    def added(self):
        return "\n".join(line[1:] for line in self.patch.splitlines() if line.startswith("+") and not line.startswith("+++"))

    def test_the_hook_is_defined_once_and_starts_unset(self):
        added = self.added()
        self.assertIn(f"bool (*{HOOK})(content::WebContents* contents) = nullptr;", added)
        self.assertEqual(added.count(f"extern bool (*{HOOK})"), 1)
        self.assertIn(f"extern bool (*{HOOK})(content::WebContents* contents);", self.service)

    def test_an_adapted_page_prefers_dark_so_its_own_dark_style_wins(self):
        added = self.added()
        self.assertRegex(added, re.escape(f"{HOOK}(web_contents)) {{") + r"\s*preferred_color_scheme = blink::mojom::PreferredColorScheme::kDark;")

    def test_both_web_preference_paths_set_forced_darkening(self):
        added = self.added()
        self.assertEqual(added.count("force_dark_mode_enabled ="), 2)
        self.assertIn("prefs_changed |= web_prefs->force_dark_mode_enabled != adaptive_dark;", added)

    def test_the_hook_never_reads_page_content(self):
        self.assertNotIn("ExecuteJavaScript", self.service)
        self.assertNotIn("GetTitle", self.service)
        self.assertIn("GetLastCommittedURL()", self.service)

    def test_switching_updates_live_tabs_without_a_reload(self):
        self.assertIn("contents->OnWebPreferencesChanged();", self.service)
        self.assertNotIn("Reload", self.service)

    def test_the_service_sets_the_hook_after_the_policy(self):
        policy = self.service.index("ardia::CurrentPolicy() = ardia::PolicyFrom(call.args());")
        hook = self.service.index(f"{HOOK} = &ardia::AdaptsWebContents;")
        self.assertLess(policy, hook)


if __name__ == "__main__":
    unittest.main()

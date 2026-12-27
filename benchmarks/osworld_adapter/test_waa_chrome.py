"""The profile workaround must not change the evaluator or target a user's existing profile."""

import unittest

from waa_chrome import isolated_chrome_setup


class TestChromeSetup(unittest.TestCase):
    profile = r"C:\Temp\isolated guest"

    def test_only_cdp_browser_launch_changes_and_reuse_is_idempotent(self):
        launch = ["google-chrome", "--remote-debugging-port=1337", "--force-renderer-accessibility"]
        task = {
            "config": [
                {"type": "launch", "parameters": {"command": launch}},
                {"type": "launch", "parameters": {"command": ["socat", "forward"]}},
                {"type": "chrome_open_tabs", "parameters": {"urls_to_open": ["about:blank"]}},
            ],
            "evaluator": {"func": "unchanged"},
        }
        updated = isolated_chrome_setup(task, self.profile)
        args = updated["config"][0]["parameters"]["command"]
        self.assertEqual(args, ["google-chrome", "--user-data-dir=" + self.profile, "--no-first-run", *launch[1:]])
        self.assertEqual(launch[1], "--remote-debugging-port=1337")
        self.assertEqual(updated["config"][1:], task["config"][1:])
        self.assertEqual(updated["evaluator"], task["evaluator"])
        self.assertEqual(isolated_chrome_setup(updated, self.profile), updated)

    def test_ordinary_launch_and_preconfigured_profile_are_not_redirected(self):
        for args in (["chrome.exe"], ["chrome.exe", "--remote-debugging-port=1", "--user-data-dir", "custom"],
                     ["unrelated.exe", "--remote-debugging-port=1"]):
            task = {"config": [{"type": "launch", "parameters": {"command": args}}]}
            self.assertEqual(isolated_chrome_setup(task, self.profile), task)

    def test_do_not_redirect_profile_specific_tasks_or_use_network_paths(self):
        args = ["chrome.exe", "--remote-debugging-port=1", "--profile-directory=Default"]
        task = {"config": [{"type": "launch", "parameters": {"command": args}}]}
        with self.assertRaisesRegex(ValueError, "explicitly selected"):
            isolated_chrome_setup(task, self.profile)
        with self.assertRaisesRegex(ValueError, "local guest"):
            isolated_chrome_setup({"config": []}, r"\\server\share\profile")

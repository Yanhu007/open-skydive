"""Setup-only Chrome compatibility for fresh, disposable Windows Agent Arena guests."""

from copy import deepcopy
from pathlib import PureWindowsPath


def isolated_chrome_setup(task, profile_dir):
    """Give a CDP launch a non-default, guest-local profile without changing the official task."""
    profile = PureWindowsPath(profile_dir)
    if not profile.is_absolute() or profile.drive.startswith("\\\\") or ".." in profile.parts:
        raise ValueError("expected an absolute local guest profile directory")
    config = deepcopy(task)
    for step in config["config"]:
        if step["type"] != "launch":
            continue
        params = step["parameters"]
        args = params["command"]
        if not isinstance(args, list) or not args or params.get("shell"):
            continue
        if PureWindowsPath(args[0]).name.lower() not in ("google-chrome", "chrome.exe"):
            continue
        names = {arg.partition("=")[0].lower() for arg in args[1:]}
        if "--remote-debugging-port" not in names or "--user-data-dir" in names:
            continue
        if "--profile-directory" in names:
            raise ValueError("cannot replace an explicitly selected Chrome profile")
        args.insert(1, f"--user-data-dir={profile}")
        if "--no-first-run" not in names:
            args.insert(2, "--no-first-run")
    return config

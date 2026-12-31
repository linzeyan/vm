"""Keeps the vm.exe that is tested away from your own machines."""
import os
import subprocess
import sys


def environment(home, windows_home):
    """Makes this folder the home of the programs that get it. Ends the test if Windows does not go along."""
    env = os.environ | {"USERPROFILE": home, "WSLENV": "USERPROFILE/p"}
    seen = subprocess.run(["/mnt/c/Windows/System32/cmd.exe", "/c", "echo %USERPROFILE%"], env=env, cwd="/mnt/c",
                          stdin=subprocess.DEVNULL, capture_output=True, text=True).stdout.strip()
    if seen.lower() != windows_home.lower():
        sys.exit(f"Windows programs get USERPROFILE={seen}, not {windows_home}: the test would use your own machines.\n"
                 "In a machine of vm.exe, update vm.exe, then stop the machine and start it again.")
    return env

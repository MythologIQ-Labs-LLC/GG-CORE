"""Ctrl+C on the package launcher reports the daemon's result, not PowerShell's (#289).

Windows only: needs a console, Windows PowerShell 5.1 and console control events. The
stand-in daemon is a renamed copy of powershell.exe that runs serve.ps1 from PATH, exits
with GG_TEST_STOP_CODE when interrupted and records that it started.
"""
import hashlib
import json
import os
import shutil
import subprocess
import sys
import tempfile
import time
import unittest
from pathlib import Path

REPO = Path(__file__).resolve().parents[2]
PACKAGE = REPO / "packaging" / "qwen4-dev"
WINDOWS = sys.platform == "win32"
POWERSHELL = Path(os.environ.get("SystemRoot", r"C:\Windows")) / "System32/WindowsPowerShell/v1.0/powershell.exe"
SPAWN = ("import ctypes,subprocess,sys;ctypes.windll.kernel32.SetConsoleCtrlHandler(None,False);"
         "p=subprocess.Popen(sys.argv[1:],creationflags=subprocess.CREATE_NEW_CONSOLE);"
         "print(p.pid,flush=True);sys.exit(p.wait())")
CTRL_C = ("import ctypes,sys;k=ctypes.windll.kernel32;k.FreeConsole();"
          "ok=k.AttachConsole(int(sys.argv[1]));k.SetConsoleCtrlHandler(None,True);"
          "sys.exit(0 if ok and k.GenerateConsoleCtrlEvent(0,0) else 1)")
SERVE = ("[IO.File]::WriteAllText($env:GG_TEST_MARK, 'started')\n"
         "try { Start-Sleep 120 } finally { [Environment]::Exit([int]$env:GG_TEST_STOP_CODE) }\n")


def fixture(root):
    shutil.copytree(PACKAGE / "scripts", root / "scripts")
    models = root / "bin" / "models" / "qwen4"
    models.mkdir(parents=True)
    shutil.copyfile(POWERSHELL, root / "bin" / "gg-core-cli.exe")
    manifest = json.loads((PACKAGE / "qwen4.manifest.json").read_text(encoding="utf-8-sig"))
    second = models / manifest["shards"][0]["file"]
    first = models / second.name.replace("00002-of-", "00001-of-")
    first.write_bytes(b"abc")
    second.write_bytes(b"def")
    manifest["size_bytes"], manifest["sha256"] = 3, hashlib.sha256(b"abc").hexdigest().upper()
    manifest["shards"][0].update(size_bytes=3, sha256=hashlib.sha256(b"def").hexdigest().upper())
    Path(str(first) + ".manifest.json").write_text(json.dumps(manifest), encoding="utf-8")
    (root / "path").mkdir()
    (root / "path" / "serve.ps1").write_text(SERVE, encoding="ascii")
    (root / "profile").mkdir()


@unittest.skipUnless(WINDOWS, "console control events and Windows PowerShell are Windows only")
class LauncherInterrupt(unittest.TestCase):
    def setUp(self):
        import ctypes
        kernel = ctypes.WinDLL("kernel32")
        handle = kernel.OpenMutexW(0x00100000, False, "Local\\GG-Core-Qwen4-Dev-Serve")
        if handle:
            kernel.CloseHandle(handle)
            self.fail("a package launcher is running in this session; stop it before this test")

    def launch(self, code, log, command=False):
        with tempfile.TemporaryDirectory(prefix="gg launcher ") as temp:
            root = Path(temp)
            fixture(root)
            mark = root / "started.txt"
            env = dict(os.environ, USERPROFILE=str(root / "profile"), GG_TEST_MARK=str(mark),
                       GG_TEST_STOP_CODE=str(code), PSExecutionPolicyPreference="Bypass",
                       PATH=str(root / "path") + os.pathsep + os.environ["PATH"])
            script = [str(root / "scripts" / "Start-GgCore.ps1")]
            if log:
                script += ["-LogFile", str(root / "logs dir" / "daemon.log")]
                (root / "logs dir").mkdir()
            args = [str(POWERSHELL), "-NoProfile", "-ExecutionPolicy", "Bypass"]
            if command:  # the README's copy-paste form runs through -Command
                args += ["-Command", "& " + " ".join(a if a.startswith("-") else f"'{a}'" for a in script)]
            else:
                args += ["-File", *script]
            spawn = subprocess.Popen([sys.executable, "-c", SPAWN, *args], env=env,
                                     stdout=subprocess.PIPE, text=True)
            with spawn.stdout:
                return self.interrupt(spawn, mark)

    def interrupt(self, spawn, mark):
        try:
            pid = int(spawn.stdout.readline())
            deadline = time.monotonic() + 90
            while not mark.exists():
                self.assertIsNone(spawn.poll(), "launcher exited before the daemon started")
                self.assertLess(time.monotonic(), deadline, "stand-in daemon never started")
                time.sleep(0.2)
            time.sleep(1)
            self.assertEqual(subprocess.run([sys.executable, "-c", CTRL_C, str(pid)],
                                            timeout=30).returncode, 0)
            return spawn.wait(timeout=60)
        finally:
            if spawn.poll() is None:
                subprocess.run(["taskkill", "/T", "/F", "/PID", str(spawn.pid)],
                               capture_output=True, check=False)

    def test_clean_stop_exits_zero(self):
        for log, command in ((False, False), (True, False), (False, True), (True, True)):
            with self.subTest(log=log, command=command):
                self.assertEqual(self.launch(0, log, command), 0)

    def test_daemon_failure_code_is_kept(self):
        for log, command in ((False, False), (True, True)):
            with self.subTest(log=log, command=command):
                self.assertEqual(self.launch(3, log, command), 3)


if __name__ == "__main__":
    unittest.main()

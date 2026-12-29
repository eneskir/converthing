"""When memory runs out the file is not to blame, and one picture does not ask for more than it needs."""

import ctypes
import shutil
import subprocess
import sys
import tempfile
import unittest
from ctypes import wintypes
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from test_converter import build  # noqa: E402

CREATE_SUSPENDED = 4
LIMITS = 9
JOB_MEMORY = 0x200


class Basic(ctypes.Structure):
    _fields_ = [("times", ctypes.c_int64 * 2), ("flags", wintypes.DWORD), ("sizes", ctypes.c_size_t * 2), ("most", wintypes.DWORD),
                ("affinity", ctypes.c_size_t), ("classes", wintypes.DWORD * 2)]


class Limits(ctypes.Structure):
    _fields_ = [("basic", Basic), ("io", ctypes.c_ulonglong * 6), ("process", ctypes.c_size_t), ("job", ctypes.c_size_t),
                ("peak_process", ctypes.c_size_t), ("peak_job", ctypes.c_size_t)]


kernel = ctypes.WinDLL("kernel32", use_last_error=True)
kernel.CreateJobObjectW.restype = wintypes.HANDLE
kernel.AssignProcessToJobObject.argtypes = [wintypes.HANDLE, wintypes.HANDLE]
kernel.SetInformationJobObject.argtypes = [wintypes.HANDLE, ctypes.c_int, ctypes.c_void_p, wintypes.DWORD]
kernel.QueryInformationJobObject.argtypes = [wintypes.HANDLE, ctypes.c_int, ctypes.c_void_p, wintypes.DWORD, ctypes.c_void_p]
kernel.CloseHandle.argtypes = [wintypes.HANDLE]


def run(*words, megabytes=None):
    """Runs a program and all it starts with this much memory; tells its exit code, its words and the most it held."""
    job, limits = kernel.CreateJobObjectW(None, None), Limits()
    try:
        if megabytes:
            limits.basic.flags, limits.job = JOB_MEMORY, megabytes << 20
            assert kernel.SetInformationJobObject(job, LIMITS, ctypes.byref(limits), ctypes.sizeof(limits))
        child = subprocess.Popen(list(map(str, words)), stdout=subprocess.PIPE, stderr=subprocess.STDOUT, creationflags=CREATE_SUSPENDED)
        assert kernel.AssignProcessToJobObject(job, int(child._handle))
        ctypes.WinDLL("ntdll").NtResumeProcess(wintypes.HANDLE(int(child._handle)))
        told = child.communicate(timeout=60)[0].decode("utf8", "replace")
        assert kernel.QueryInformationJobObject(job, LIMITS, ctypes.byref(limits), ctypes.sizeof(limits), None)
        return child.returncode, told, limits.peak_job >> 20
    finally:
        kernel.CloseHandle(job)


class Memory(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.exe = build()
        cls.work = Path(tempfile.mkdtemp(prefix="converter-memory-"))
        cls.addClassCleanup(shutil.rmtree, cls.work, ignore_errors=True)
        cls.photo = cls.work / "photo.png"
        picture = ["-f", "lavfi", "-i", "testsrc2=size=4032x3024:rate=1", "-frames:v", "1"]
        subprocess.run(["ffmpeg", "-v", "error", *picture, cls.photo], check=True)

    def test_a_photo_of_twelve_million_dots_takes_less_than_half_a_gigabyte(self):
        for ending in ("jpg", "tif", "webp"):
            code, told, held = run(self.exe, self.photo, self.work / f"free-{ending}", "--to", ending)
            self.assertEqual(code, 0, told)
            self.assertLess(held, 500, ending)

    def test_the_file_is_not_called_damaged(self):
        code, told, _ = run(self.exe, self.photo, self.work / "short", "--to", "jpg", megabytes=120)
        self.assertEqual(code, 1, told)
        self.assertIn("memory", told)
        self.assertNotIn("damaged", told)


if __name__ == "__main__":
    unittest.main()

"""Runs one engine over a folder of .procreate files under the 8 GB memory limit.

An engine is any command that takes an input file and an output folder and writes
<name>.psd and <name>.report.json, {"losses": [{"layer": "Group/Layer", "what": "..."}]}.
The layer is its full path, top group first.

Usage: python -I -X utf8 run.py <input folder> <output folder> [--limit-mb N] [--timeout S] -- <engine command ...>
"""
import argparse
import ctypes
import json
import subprocess
import sys
import time
from ctypes import wintypes
from pathlib import Path

KERNEL = ctypes.WinDLL("kernel32", use_last_error=True)
JOB_MEMORY, KILL_ON_CLOSE = 0x200, 0x2000
EXTENDED_LIMITS = 9


class BasicLimits(ctypes.Structure):
    _fields_ = [("process_time", ctypes.c_int64), ("job_time", ctypes.c_int64), ("flags", wintypes.DWORD),
                ("min_set", ctypes.c_size_t), ("max_set", ctypes.c_size_t), ("active", wintypes.DWORD),
                ("affinity", ctypes.c_size_t), ("priority", wintypes.DWORD), ("scheduling", wintypes.DWORD)]


class ExtendedLimits(ctypes.Structure):
    _fields_ = [("basic", BasicLimits), ("io", ctypes.c_uint64 * 6), ("process_memory", ctypes.c_size_t),
                ("job_memory", ctypes.c_size_t), ("peak_process", ctypes.c_size_t), ("peak_job", ctypes.c_size_t)]


KERNEL.CreateJobObjectW.restype = wintypes.HANDLE
KERNEL.CreateJobObjectW.argtypes = [wintypes.LPVOID, wintypes.LPCWSTR]
KERNEL.SetInformationJobObject.argtypes = [wintypes.HANDLE, ctypes.c_int, wintypes.LPVOID, wintypes.DWORD]
KERNEL.QueryInformationJobObject.argtypes = [wintypes.HANDLE, ctypes.c_int, wintypes.LPVOID, wintypes.DWORD, wintypes.LPVOID]
KERNEL.AssignProcessToJobObject.argtypes = [wintypes.HANDLE, wintypes.HANDLE]
KERNEL.CloseHandle.argtypes = [wintypes.HANDLE]


def checked(ok):
    if not ok:
        raise ctypes.WinError(ctypes.get_last_error())


def run_limited(command, limit_mb, timeout):
    job = KERNEL.CreateJobObjectW(None, None)
    checked(job)
    try:
        limits = ExtendedLimits()
        limits.basic.flags = JOB_MEMORY | KILL_ON_CLOSE
        limits.job_memory = limit_mb << 20
        checked(KERNEL.SetInformationJobObject(job, EXTENDED_LIMITS, ctypes.byref(limits), ctypes.sizeof(limits)))
        start = time.perf_counter()
        process = subprocess.Popen(command, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
        checked(KERNEL.AssignProcessToJobObject(job, int(process._handle)))
        try:
            output, _ = process.communicate(timeout=timeout)
            code = process.returncode
        except subprocess.TimeoutExpired:
            process.kill()
            output, code = process.communicate()[0] + b"\n(stopped: timeout)", -1
        seconds = time.perf_counter() - start
        checked(KERNEL.QueryInformationJobObject(job, EXTENDED_LIMITS, ctypes.byref(limits), ctypes.sizeof(limits), None))
        return {"exit code": code, "seconds": round(seconds, 2), "peak MB": round(limits.peak_job / 2**20),
                "output": output.decode("utf-8", "replace")[-2000:]}
    finally:
        KERNEL.CloseHandle(job)


def main():
    if "--" not in sys.argv:
        sys.exit(__doc__)
    split = sys.argv.index("--")
    parser = argparse.ArgumentParser()
    parser.add_argument("inputs", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("--limit-mb", type=int, default=8192)
    parser.add_argument("--timeout", type=int, default=600)
    options = parser.parse_args(sys.argv[1:split])
    files = sorted(options.inputs.glob("*.procreate"))
    if not files:
        sys.exit(f"no .procreate files in {options.inputs}")
    options.output.mkdir(parents=True, exist_ok=True)
    if any(options.output.iterdir()):
        sys.exit(f"{options.output} is not empty; old results would mix with new ones")
    for file in files:
        run = run_limited([*sys.argv[split + 1:], str(file), str(options.output)], options.limit_mb, options.timeout)
        (options.output / f"{file.stem}.run.json").write_text(json.dumps(run, indent=1), "utf-8", newline="")
        print(f"{file.name}: exit {run['exit code']}, {run['seconds']} s, {run['peak MB']} MB")


if __name__ == "__main__":
    main()

"""How long a test waits for a program before it counts as hanging. Speed is measured elsewhere: a busy computer must not
fail a test."""
import subprocess
import tempfile

HANGS_AFTER = 600


def given(command: list[str], data: bytes) -> subprocess.CompletedProcess:
    """Runs a program that reads this. It comes from a file: into a pipe Windows takes only what it has memory for, and
    `subprocess` keeps silent when the rest is lost, so that a video without a picture would count as made."""
    with tempfile.TemporaryFile() as file:
        file.write(data)
        file.seek(0)
        return subprocess.run(command, stdin=file, capture_output=True, timeout=HANGS_AFTER)

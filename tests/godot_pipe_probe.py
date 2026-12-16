"""Linux feasibility check for a stock 4.6.3 Godot release, independent of the installed Play app."""
from contextlib import ExitStack
from pathlib import Path
from tempfile import TemporaryDirectory
from time import monotonic
import json
import os
import secrets
import select
import shutil
import struct
import subprocess


def receive(fd):
    deadline = monotonic() + 12

    def read_exact(size):
        result = bytearray()
        while len(result) < size:
            readable, _, _ = select.select([fd], [], [], max(0, deadline - monotonic()))
            if not readable:
                raise TimeoutError("No complete SDK frame")
            chunk = os.read(fd, size - len(result))
            if not chunk:
                raise EOFError("Incomplete SDK frame")
            result.extend(chunk)
        return result

    size, = struct.unpack("<I", read_exact(4))
    assert 0 < size <= 2 * 1024 * 1024
    return json.loads(read_exact(size))


def packet(**fields):
    body = json.dumps(fields).encode()
    return struct.pack("<I", len(body)) + body


def probe(game, oversized):
    with ExitStack() as stack:
        prefix = secrets.token_hex(16)

        def fifo(suffix):
            path = Path("/tmp") / (prefix + suffix)
            os.mkfifo(path, 0o600)
            stack.callback(path.unlink, missing_ok=True)
            fd = os.open(path, os.O_RDWR | os.O_NONBLOCK | os.O_NOFOLLOW)
            stack.callback(os.close, fd)
            return fd

        tx, rx = fifo("-in"), fifo("-out")
        child = subprocess.Popen([game, "--headless"], stdin=subprocess.PIPE, stdout=subprocess.PIPE)
        try:
            child.stdin.write((prefix + "\n").encode())
            child.stdin.close()
            assert receive(rx) == {"id": 0, "op": "hello", "version": 1}
            for suffix in ("-in", "-out"):
                Path("/tmp", prefix + suffix).unlink()
            if oversized:
                os.write(tx, struct.pack("<I", 2**32 - 1))
                assert child.wait(timeout=12) == 7
                return
            hello = packet(id=0, version=1)
            os.write(tx, hello[:2])
            os.write(tx, hello[2:])
            assert receive(rx) == {"id": 1, "op": "context"}
            data = receive(rx)
            assert data == {"id": 2, "op": "checkpoint", "files": {"a": "x" * 1048568}}
            os.write(tx, packet(id=2, result="checkpoint") + packet(id=1, result="context"))
            assert receive(rx) == {"id": 3, "op": "done"}
            os.write(tx, packet(id=3, op="closing"))
            assert child.wait(timeout=12) == 0
            assert b"Ordinary game output" in child.stdout.read()
        finally:
            if child.poll() is None:
                child.kill()
                child.wait()
            child.stdout.close()


with TemporaryDirectory() as root:
    project = Path(root) / "project"
    shutil.copytree(Path(__file__).parent / "fixtures/godot-pipe", project)
    game = Path(root) / "probe.x86_64"
    subprocess.run(["godot", "--headless", "--path", project, "--export-release", "Linux", game],
                   check=True, timeout=60, stdout=subprocess.DEVNULL)
    probe(game, False)
    probe(game, True)
    print("Linux release passed. Separate logs, bounded frames, 1 MiB checkpoint, reversed replies and shutdown.")

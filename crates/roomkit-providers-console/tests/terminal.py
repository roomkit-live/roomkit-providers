"""Exercise the compiled Rust terminal using a PTY and a pair of pipes."""

import fcntl
import os
import select
import struct
import subprocess
import sys
import termios
import time

command = [sys.argv[1], "--exact", "terminal", "--nocapture"]


def environment(mode):
    return dict(os.environ, ROOMKIT_CONSOLE_FIXTURE=mode)


for mode in ("pipe", "color"):
    result = subprocess.run(
        command,
        env=environment(mode),
        input=b"do one\ndo two\n",
        capture_output=True,
        check=True,
        timeout=8,
    ).stdout
    assert b'calls=["begin-one", "end-one", "begin-two", "end-two"]' in result, result
    assert result.count(b"Ready") == 1 and b"**" not in result, result
    assert (b"\x1b[" in result) == (mode == "color"), result
    assert b"Fixture" not in result


def session(mode):
    master, slave = os.openpty()
    fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack("HHHH", 25, 100, 0, 0))
    original = termios.tcgetattr(slave)
    child = subprocess.Popen(
        command, env=environment(mode), start_new_session=True, stdin=slave, stdout=slave, stderr=slave
    )
    output = bytearray()

    cursor = 0

    def until(marker):
        nonlocal cursor
        deadline = time.monotonic() + 6
        while marker not in output[cursor:]:
            remaining = deadline - time.monotonic()
            assert remaining > 0 and select.select([master], [], [], remaining)[0], (
                mode, marker, output[-1000:]
            )
            output.extend(os.read(master, 16384))
        cursor = output.index(marker, cursor) + len(marker)

    try:
        if mode == "dashboard":
            until(b"VOICE")
            os.write(master, b"q")
            until(b"\x1b[?1049l")
        else:
            until(b"Fixture")
            if mode == "queue":
                os.write(master, b"do slow\rdo two\r")
                until(b"1 queued")
                until(b"Idle")
                os.write(master, b"do wait\rdo next\r")
                until(b"Working")
                os.write(master, b"\x1b")
                until(b"Idle")
                os.write(master, b"quit\r")
            elif mode != "cancel":
                os.write(master, b"do wait\rdo lost\r")
                until(b"Working")
                os.write(master, b"\x03" if mode == "interrupt" else b"\x04")
            until(b"test result:")
        assert child.wait(timeout=6) == 0, output[-1000:]
        assert termios.tcgetattr(slave) == original, mode
        if mode == "queue":
            assert b'calls=["begin-slow", "end-slow", "begin-two", "end-two", "begin-wait", "begin-next", "end-next"]' in output, output[-1000:]
        elif mode in ("interrupt", "eof"):
            assert b'calls=["begin-wait"]' in output, output[-1000:]
    finally:
        if child.poll() is None:
            child.kill()
            child.wait()
        os.close(slave)
        os.close(master)


for case in ("queue", "interrupt", "eof", "cancel", "dashboard"):
    session(case)

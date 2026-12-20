import os
import sys
import socket
import array
import select
import signal
import fcntl
import termios
import threading
import tty
import time
import struct

path = sys.argv[1]

# Connect to the application's Unix socket.
sock = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
sock.connect(path)

# Receive the PTY master FD.
fds = array.array("i")
msg, ancdata, flags, addr = sock.recvmsg(
    1, socket.CMSG_SPACE(fds.itemsize)
)

for level, typ, data in ancdata:
    if level == socket.SOL_SOCKET and typ == socket.SCM_RIGHTS:
        fds.frombytes(data[:fds.itemsize])
        break

sock.close()

if not fds:
    raise RuntimeError("Failed to receive PTY master FD")

master = fds[0]

old = termios.tcgetattr(0)
tty.setraw(1)


def resize(*_):
    size = fcntl.ioctl(0, termios.TIOCGWINSZ, b"\0" * 8)
    fcntl.ioctl(master, termios.TIOCSWINSZ, size)
    os.write(master, b"\0")


signal.signal(signal.SIGWINCH, resize)
resize()


def write_all(fd, data):
    while data:
        n = os.write(fd, data)
        data = data[n:]


def force_refresh():
    size = fcntl.ioctl(master, termios.TIOCGWINSZ, b"\0" * 8)
    r, c = struct.unpack("HH", size[:4])
    size = struct.pack("HHHH", r - 1, c, 0, 0)
    fcntl.ioctl(master, termios.TIOCSWINSZ, size)
    time.sleep(0.05)
    resize()


threading.Thread(target=force_refresh, daemon=True).start()

try:
    while True:
        ready, _, _ = select.select([0, master], [], [])

        if 0 in ready:
            data = os.read(0, 4096)
            if not data:
                break
            write_all(master, data)

        if master in ready:
            try:
                data = os.read(master, 4096)
            except OSError:
                break

            if not data:
                break

            write_all(1, data)

finally:
    termios.tcsetattr(0, termios.TCSADRAIN, old)
    os.close(master)

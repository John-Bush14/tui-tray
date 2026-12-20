import sys
import pty
import os
import subprocess
import socket
import array
import threading
import psutil
import tempfile
import fcntl
import termios
import struct
import signal
from PyQt5.QtWidgets import QApplication, QSystemTrayIcon, QMenu
from PyQt5.QtGui import QIcon

if __name__ != "__main__":
    raise ImportError("This module is not meant to be imported.")

SOCKET = "/tmp/discordo-tray.sock"
LOCK = open("/tmp/discordo-tray.lock", "w")
try:
    fcntl.flock(LOCK, fcntl.LOCK_EX | fcntl.LOCK_NB)
except BlockingIOError:
    with socket.socket(socket.AF_UNIX) as client:
        client.connect(SOCKET)
        client.sendall(b"open_discordo")
    sys.exit(0)


logo = "/home/goppe-struyck/.config/discordo/logo.png"

pid, master = pty.fork()

if pid == 0:
    os.execvp("discordo", ["discordo"])

term_pid = -1


def on_activated(reason):
    if reason == QSystemTrayIcon.Trigger:
        toggle_discordo()


def toggle_discordo(only_open=False):
    global master, term_pid

    if term_pid != -1:
        try:
            if psutil.Process(term_pid).status() != psutil.STATUS_ZOMBIE:
                if not only_open:
                    os.kill(term_pid, 15)
                    term_pid = -1
                return
        finally:
            pass

    def send_fd(sock, fd):
        fds = array.array("i", [fd])
        sock.sendmsg([
            b"x"
        ], [
            (socket.SOL_SOCKET, socket.SCM_RIGHTS, fds)
        ])

    size = struct.pack("HHHH", 100, 100, 0, 0)
    fcntl.ioctl(master, termios.TIOCSWINSZ, size)
    foreground = os.tcgetpgrp(master)
    os.killpg(foreground, signal.SIGWINCH)
    os.write(master, b"\x0c")

    # Create a Unix-domain socket for FD transfer.
    with tempfile.TemporaryDirectory() as tmp:
        path = os.path.join(tmp, "pty.sock")
        server = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        server.bind(path)
        server.listen(1)
        server.settimeout(15)

        try:
            # Open a new Foot window.
            term_pid = subprocess.Popen([
                "footclient",
                "sh",
                "-c",
                f"{sys.executable} /home/goppe-struyck/.config/discordo/bridge.py {path}; sleep 10s"
            ]).pid

            # Wait for the bridge to connect.
            conn, _ = server.accept()

            with conn:
                send_fd(conn, master)

        finally:
            server.close()


def ipc_server():
    try:
        os.unlink(SOCKET)
    except FileNotFoundError:
        pass

    with socket.socket(socket.AF_UNIX) as server:
        server.bind(SOCKET)
        server.listen()

        while True:
            conn, _ = server.accept()

            with conn:
                command = conn.recv(1024)

                if command == b"open_discordo":
                    toggle_discordo(True)


threading.Thread(target=ipc_server, daemon=True).start()


def cleanup():
    global pid, master

    os.kill(pid, 15)
    os.close(master)


app = QApplication(sys.argv)
app.setQuitOnLastWindowClosed(False)

tray = QSystemTrayIcon(QIcon(logo), app)
tray.setToolTip("Discordo")
tray.activated.connect(on_activated)
tray.destroyed.connect(cleanup)

# Right-click menu
menu = QMenu()
quit_action = menu.addAction("Quit")
quit_action.triggered.connect(app.quit)
tray.setContextMenu(menu)

toggle_discordo(True)

tray.show()
sys.exit(app.exec_())

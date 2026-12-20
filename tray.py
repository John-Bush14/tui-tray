#!/usr/bin/env python3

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


def on_activated(reason):
    if reason == QSystemTrayIcon.Trigger:
        toggle_tui()


def parse_args():
    open = False
    logo = None
    name = None

    iterator = enumerate(sys.argv[1:])

    while True:
        i, arg = next(iterator, (None, None))
        match arg:
            case "--open":
                open = True
            case "--logo":
                logo = sys.argv[i + 2]
                next(iterator)
            case "--name":
                name = sys.argv[i + 2]
                next(iterator)
            case _:
                start_cmd = i
                break

    if i is None:
        raise ValueError("No command specified.")

    command = sys.argv[start_cmd + 1:]

    name = name or command[0].split("/")[-1]

    return command, name, logo, open


def assert_single_instance(lock):
    try:
        fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        return True
    except BlockingIOError:
        return False


def send_open_command(socket):
    with socket.socket(socket.AF_UNIX) as client:
        client.connect(socket)
        client.sendall(b"open_tui")


def toggle_tui(master, only_open=False):
    global term_pid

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
                f"{sys.executable} {os.path.dirname(os.path.abspath(__file__))}/bridge.py {path}"
            ]).pid

            # Wait for the bridge to connect.
            conn, _ = server.accept()

            with conn:
                send_fd(conn, master)

        finally:
            server.close()


def ipc_server(socket_path):
    try:
        os.unlink(socket_path)
    except FileNotFoundError:
        pass

    with socket.socket(socket.AF_UNIX) as server:
        server.bind(socket_path)
        server.listen()

        while True:
            conn, _ = server.accept()

            with conn:
                command = conn.recv(1024)

                if command == b"open_tui":
                    toggle_tui(True)


def run_with_pty(command):
    pid, master = pty.fork()
    if pid == 0:
        os.execvp(command[0], command)

    return pid, master


def cleanup(master, pid):
    os.kill(pid, 15)
    os.close(master)


def run_system_tray_app(logo, name, cleanup, activated):
    app = QApplication(sys.argv)
    app.setQuitOnLastWindowClosed(False)

    if logo is not None:
        tray = QSystemTrayIcon(QIcon(logo), app)
    else:
        tray = QSystemTrayIcon(app)

    tray.setToolTip(name)
    tray.activated.connect(activated)
    tray.destroyed.connect(cleanup)

    # Right-click menu
    menu = QMenu()
    quit_action = menu.addAction("Quit")
    quit_action.triggered.connect(app.quit)
    tray.setContextMenu(menu)

    tray.show()
    sys.exit(app.exec_())


command, name, logo, open_tui = parse_args()

socket_path = f"/tmp/{name}-tray.sock"
lock = open(f"/tmp/{name}-tray.lock", "w")

if not assert_single_instance(lock):
    if open_tui:
        send_open_command(socket_path)
    sys.exit(0)


pid, master = run_with_pty(command)

term_pid = -1

if open_tui:
    toggle_tui(master, True)

threading.Thread(target=lambda: ipc_server(socket_path), daemon=True).start()

run_system_tray_app(
    logo,
    name,
    lambda: cleanup(master, pid),
    lambda: toggle_tui(master)
)

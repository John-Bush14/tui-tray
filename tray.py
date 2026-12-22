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
import select
import fcntl
import termios
import struct
from PyQt5.QtWidgets import QApplication, QSystemTrayIcon, QMenu
from PyQt5.QtGui import QIcon

if __name__ != "__main__":
    raise ImportError("This module is not meant to be imported.")


class Arguments:
    def __init__(self):
        self.open = False
        self.logo = None
        self.name = None
        self.keep_draining = False
        self.terminal = "xdg-terminal-exec"

        args = enumerate(sys.argv[1:])

        while True:
            i, arg = next(args, (None, None))
            match arg:
                case "--open":
                    self.open = True
                case "--logo":
                    i, self.logo = next(args)
                case "--name":
                    i, self.name = next(args)
                case "--terminal":
                    i, self.terminal = next(args)
                case "--keep-draining":
                    self.keep_draining = True
                case _:
                    start_cmd = i
                    break

        if i is None:
            raise ValueError("No command specified.")

        self.command = sys.argv[start_cmd + 1:]
        self.name = self.name or self.command[0].split("/")[-1]


def assert_single_instance(lock):
    try:
        fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        return True
    except BlockingIOError:
        return False


def send_open_command(socket_path):
    with socket.socket(socket.AF_UNIX) as client:
        client.connect(socket_path)
        client.sendall(b"open_tui")


def is_alive(pid):
    try:
        return psutil.Process(pid).status() != psutil.STATUS_ZOMBIE
    except psutil.NoSuchProcess:
        return False


def send_fd(sock, fd):
    fds = array.array("i", [fd])
    sock.sendmsg([
        b"x"
    ], [
        (socket.SOL_SOCKET, socket.SCM_RIGHTS, fds)
    ])


def try_force_refresh(master):
    size = struct.pack("HHHH", 100, 100, 0, 0)
    fcntl.ioctl(master, termios.TIOCSWINSZ, size)
    os.write(master, b"\0")


def on_term_exit(master, keep_draining, pid):
    global term_pid

    os.waitpid(term_pid, 0)

    if not is_alive(pid):
        global app
        app.quit()
        os.close(master)
        sys.exit(0)

    try_force_refresh(master)

    if keep_draining:
        term_pid = -1
        while term_pid == -1:
            ready, _, _ = select.select([master], [], [])

            if term_pid == -1 and master in ready:
                os.read(master, 4096)


def open_terminal_with_bridge(args, path, pid):
    global term_pid

    cur_dir = os.path.dirname(os.path.abspath(__file__))
    term_pid = subprocess.Popen([
        args.terminal,
        sys.executable,
        f"{cur_dir}/bridge.py",
        path
    ]).pid

    threading.Thread(
        target=lambda: on_term_exit(master, args.keep_draining, pid)
    ).start()


def open_fd_server(path):
    server = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
    server.bind(path)
    server.listen(1)
    server.settimeout(15)
    return server


def toggle_tui(master, args, pid, only_open=False):
    global term_pid

    if term_pid != -1 and is_alive(term_pid):
        if not only_open:
            os.kill(term_pid, 15)

        return

    with tempfile.TemporaryDirectory() as tmp:
        path = os.path.join(tmp, "pty.sock")
        server = open_fd_server(path)

        try:
            open_terminal_with_bridge(args, path, pid)

            conn, _ = server.accept()
            send_fd(conn, master)

        finally:
            server.close()


def ipc_server(socket_path, open_tui):
    try:
        os.unlink(socket_path)
    except FileNotFoundError:
        pass

    with socket.socket(socket.AF_UNIX) as server:
        server.bind(socket_path)
        server.listen()

        while True:
            conn, _ = server.accept()

            if conn.recv(1024) == b"open_tui":
                open_tui()


def run_with_pty(command):
    pid, master = pty.fork()
    if pid == 0:
        os.execvp(command[0], command)

    return pid, master


def cleanup(master, pid):
    global term_pid, app
    app.quit()

    if term_pid != -1 and is_alive(term_pid):
        os.kill(term_pid, 15)

    os.kill(pid, 15)


def run_system_tray_app(logo, name, cleanup, activated):
    global app

    app = QApplication(sys.argv)
    app.setQuitOnLastWindowClosed(False)

    if logo is not None:
        tray = QSystemTrayIcon(QIcon(logo), app)
    else:
        tray = QSystemTrayIcon(app)

    tray.setToolTip(name)
    tray.activated.connect(activated)

    # Right-click menu
    menu = QMenu()
    quit_action = menu.addAction("Quit")
    quit_action.triggered.connect(cleanup)
    tray.setContextMenu(menu)

    tray.show()
    sys.exit(app.exec_())


args = Arguments()

socket_path = f"/tmp/{args.name}-tray.sock"
lock = open(f"/tmp/{args.name}-tray.lock", "w")

if not assert_single_instance(lock):
    if args.open:
        send_open_command(socket_path)
    sys.exit(0)

pid, master = run_with_pty(args.command)

term_pid = -1

if args.open:
    toggle_tui(master, args, pid, True)

threading.Thread(
    target=lambda: ipc_server(
        socket_path,
        lambda: toggle_tui(master, args, pid, True)
    ),
    daemon=True
).start()

run_system_tray_app(
    args.logo,
    args.name,
    lambda: cleanup(master, pid),
    lambda: toggle_tui(master, args, pid)
)

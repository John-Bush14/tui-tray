use clap::Parser;
use crossbeam_channel::{Receiver, Sender, select};
use image::imageops;
use nix::{
    poll::{self, PollFd, PollFlags, PollTimeout}, sys::{
        signal::{Signal as PsSignal, kill},
        socket::{ControlMessage, MsgFlags, sendmsg},
        wait::{WaitPidFlag, WaitStatus, waitpid},
    }, unistd::Pid,
};
use pty::fork::{Fork, Master};
use std::{
    fs::{self, File, TryLockError},
    io::{self, IoSlice},
    net::Shutdown,
    os::{
        fd::{AsRawFd, BorrowedFd},
        unix::{
            net::{UnixDatagram, UnixListener},
            process::CommandExt,
        },
    },
    path::PathBuf,
    process::Command,
    sync::atomic::{AtomicI32, Ordering},
    thread::Scope,
};
use tray_icon::{
    Icon, TrayIcon, TrayIconBuilder, TrayIconEvent,
    menu::{Menu, MenuEvent, MenuItem},
};

use crate::bridge::resize_slightly;

mod bridge;

const OPEN: [u8; 1] = *b"O";
const QUIT: [u8; 1] = *b"Q";

#[derive(Parser)]
#[command(author, version, about, long_about = None)]
struct Args {
    #[arg(last = true)]
    command: String,

    #[arg(long, short)]
    name: Option<String>,

    #[arg(long, short)]
    icon: Option<PathBuf>,

    #[arg(long, short)]
    terminal: Option<String>,

    #[arg(long, short)]
    keep_reading: bool,

    #[arg(long, short)]
    open: bool,
}

impl Args {
    fn build_tray_entry(&self, menu: Menu) -> TrayIcon {
        let mut builder = TrayIconBuilder::new().with_menu(Box::new(menu));

        if let Some(icon_path) = &self.icon {
            builder = builder.with_icon(load_icon(icon_path));
        }

        if let Some(name) = &self.name {
            builder = builder.with_tooltip(name);
        }

        builder.build().expect("Failed to create tray icon")
    }
}

fn acquire_lock(lock_path: &str) -> io::Result<Option<File>> {
    let lock_file = File::create(lock_path)?;
    match lock_file.try_lock() {
        Ok(_) => Ok(Some(lock_file)),
        Err(TryLockError::WouldBlock) => Ok(None),
        Err(TryLockError::Error(e)) => Err(e),
    }
}

fn send_signal(socket_path: &str, signal: [u8; 1]) -> io::Result<()> {
    let socket = UnixDatagram::unbound()?;
    socket.send_to(&signal, socket_path)?;
    Ok(())
}

fn ps_is_alive(pid: Pid) -> bool {
    match waitpid(pid, Some(WaitPidFlag::WNOHANG)) {
        Ok(WaitStatus::StillAlive) => true,
        Ok(_) => false,
        Err(e) => panic!(
            "Unexpected error while checking if process is alive: {:?}",
            e
        ),
    }
}

fn send_fd(socket: &UnixListener, fd: i32) {
    let (stream, _) = socket
        .accept()
        .expect("Failed to accept connection on Unix socket");

    let data = *b"F";
    let iov = [IoSlice::new(&data)];
    let cmsg = [ControlMessage::ScmRights(&[fd])];

    let n = sendmsg::<()>(stream.as_raw_fd(), &iov, &cmsg, MsgFlags::empty(), None)
        .expect("Failed to send file descriptor over Unix socket");

    assert_eq!(n, data.len(), "Failed to send all data");

    stream
        .shutdown(Shutdown::Both)
        .expect("Failed to shutdown stream");
}

fn run_with_pty(command: &str) -> pty::fork::Result<Fork> {
    let fork = Fork::from_ptmx()?;

    if let Fork::Parent(..) = fork {
        Ok(fork)
    } else {
        let err = Command::new(command).exec();

        panic!("Failed to execute command because of: {:?}", err)
    }
}

fn load_icon(path: &PathBuf) -> Icon {
    let icon_raw = image::open(path)
        .expect("Failed to open icon image")
        .into_rgba8();

    Icon::from_rgba(
        imageops::resize(&icon_raw, 64, 64, imageops::FilterType::Lanczos3).into_raw(),
        64,
        64,
    )
    .expect("Failed to create icon")
}

struct Context<'a> {
    args: &'a Args,
    term: &'a AtomicI32,
    master: &'a Master,
    socket_path: &'a str,
    tui_pid: Pid,
    systray_quit: Sender<()>,
}

impl<'a> Context<'a> {
    fn cleanup(&self) {
        match kill(self.tui_pid, PsSignal::SIGTERM) {
            Ok(_) => (),
            Err(nix::errno::Errno::ESRCH) => (),
            Err(e) => panic!("Unexpected error while trying to kill tui process: {:?}", e),
        };

        let term = self.term.load(Ordering::Acquire);
        if term != -1 {
            kill(Pid::from_raw(term), PsSignal::SIGTERM)
                .expect("Failed to send SIGTERM to terminal process");
        }

        fs::remove_file(self.socket_path).expect("Failed to remove socket file");
    }

    fn send_signal(&self, signal: [u8; 1]) -> io::Result<()> {
        send_signal(self.socket_path, signal)
    }

    fn on_term_quit(&self) {
        self.term.store(-1, Ordering::Release);

        if !ps_is_alive(self.tui_pid) {
            self.systray_quit
                .send(())
                .expect("Failed to send quit signal to systray thread");
            self.send_signal(QUIT)
                .expect("Failed to send quit signal to socket server");
        }

        resize_slightly(self.master.as_raw_fd());
        
        if self.args.keep_reading {
            self.keep_reading();
        }
    }

    #[inline(never)]
    fn keep_reading(&self) {
        let master = unsafe { BorrowedFd::borrow_raw(self.master.as_raw_fd()) };
        let mut fds = [PollFd::new(master, PollFlags::POLLIN)];
        let mut buf = [0u8; 4096];

        while self.term.load(Ordering::Relaxed) == -1 {
            nix::poll::poll(&mut fds, PollTimeout::NONE).expect("Failed to poll master fd");
        
            if self.term.load(Ordering::Relaxed) == -1 {
                let n = match nix::unistd::read(master, &mut buf) {
                    Ok(n) => n,
                    Err(nix::errno::Errno::EIO) => break,
                    Err(e) => panic!("Failed to read from master fd: {:?}", e),
                };

                if n == 0 {
                    break;
                }
            }
        }
    }

    fn show_terminal_unchecked(&'a self, scope: &'a Scope<'a, '_>) {
        let tempdir = tempfile::tempdir().expect("Failed to create temporary directory");
        let path = tempdir.path().join("socket");

        let socket = UnixListener::bind(&path).expect("Failed to connect to temporary file");

        let mut term = Command::new(self.args.terminal.as_deref().unwrap_or("xdg-terminal-exec"))
            .arg(std::env::current_exe().expect("Failed to get current executable path"))
            .arg("bridge")
            .arg(&path)
            .spawn()
            .expect("Failed to spawn terminal process");

        self.term.store(term.id() as i32, Ordering::Release);

        scope.spawn(move || {
            term.wait().expect("Failed to wait for terminal process");

            self.on_term_quit();
        });

        send_fd(&socket, self.master.as_raw_fd());
    }

    fn toggle_terminal(&'a self, scope: &'a Scope<'a, '_>) {
        if let Err(term) = self
            .term
            .compare_exchange(-1, 0, Ordering::Release, Ordering::Relaxed)
        {
            kill(Pid::from_raw(term), PsSignal::SIGTERM)
                .expect("Failed to send SIGTERM to terminal process");
        } else {
            self.show_terminal_unchecked(scope);
        }
    }

    fn systray_entry(&'a self, scope: &'a Scope<'a, '_>, rx: Receiver<()>) {
        let menu = Menu::new();
        let quit = MenuItem::new("Quit", true, None);
        menu.append(&quit).unwrap();

        let _tray_icon = self.args.build_tray_entry(menu);

        let menu_channel = MenuEvent::receiver();
        let tray_channel = TrayIconEvent::receiver();

        loop {
            select! {
                recv(menu_channel) -> event => {
                    if let Ok(event) = event
                        && event.id == quit.id()
                    {
                        self.send_signal(QUIT).expect("Couldn't send quit signal");

                        break;
                    }
                }
                recv(tray_channel) -> event => {
                    if let Ok(TrayIconEvent::Click { .. }) = event {
                        self.toggle_terminal(scope)
                    }
                }
                recv(rx) -> res => {
                    res.expect("Failed to receive quit signal from socket server");
                    break;
                }
            }
        }
    }

    fn show_terminal(&'a self, scope: &'a Scope<'a, '_>) {
        if self
            .term
            .compare_exchange(-1, 0, Ordering::Release, Ordering::Relaxed)
            .is_ok()
        {
            self.show_terminal_unchecked(scope)
        }
    }

    fn socket_server(&'a self, scope: &'a Scope<'a, '_>) {
        match fs::remove_file(self.socket_path) {
            Ok(_) => (),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
            Err(e) => panic!("IO error while trying to remove socket path {e}"),
        };
        let socket = UnixDatagram::bind(self.socket_path).expect("Failed to bind to socket");

        loop {
            let mut buf = [0u8; 1];
            socket
                .recv(&mut buf)
                .expect("Failed to receive message from socket");

            match buf {
                OPEN => self.show_terminal(scope),
                QUIT => break,
                _ => eprintln!("Received unknown message: {:?}", buf),
            }
        }
    }
}

fn main() {
    if std::env::args().nth(1).as_deref() == Some("bridge") {
        return bridge::main();
    }

    let args = Args::parse();

    let id = args
        .name
        .as_deref()
        .unwrap_or_else(|| args.command.split('/').next().unwrap_or(&args.command));

    let socket_path = format!("/tmp/{}.sock", id);
    let lock = acquire_lock(&format!("/tmp/{}.lock", id)).expect("Error trying to aqcuire lock");

    if lock.is_none() {
        if args.open {
            send_signal(&socket_path, OPEN).expect("Failed to send open signal");
        }

        return;
    }

    let fork = run_with_pty(&args.command).expect("Failed to fork process with pty");
    let Fork::Parent(pid, master) = fork else {
        unreachable!()
    };

    let (tx, rx) = crossbeam_channel::bounded::<()>(1);
    let term = AtomicI32::new(-1);

    let ctx = Context {
        args: &args,
        term: &term,
        master: &master,
        socket_path: &socket_path,
        tui_pid: Pid::from_raw(pid),
        systray_quit: tx,
    };

    std::thread::scope(|scope| {
        if args.open {
            ctx.show_terminal_unchecked(scope);
        }

        scope.spawn(|| ctx.systray_entry(scope, rx));

        ctx.socket_server(scope);

        ctx.cleanup();
    });
}

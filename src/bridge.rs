use nix::{
    cmsg_space, libc, sys::{
        select::{self, FdSet}, signal::{SaFlags, SigAction, SigHandler, SigSet, Signal, sigaction}, socket::{ControlMessageOwned, MsgFlags, recvmsg}, time::TimeVal,
    }, unistd::read,
};
use pty::fork::Master;
use std::{
    io::{self, IoSlice, IoSliceMut}, os::{
        fd::{AsRawFd, BorrowedFd, RawFd}, unix::net::UnixStream,
    }, path::PathBuf,
};

pub fn main() {
    let path = std::env::args().nth(2).expect("Expected a path argument");

    let master = receive_fd(&PathBuf::from(path));
    let stdin = std::io::stdin().as_raw_fd();
    let stdout = std::io::stdout().as_raw_fd();

    enter_raw_mode(stdin);

    setup_resize_handler(master, stdin);

    send_resize(master, stdin).expect("Failed to send initial resize");

    let stdin = unsafe { BorrowedFd::borrow_raw(stdin) };
    let master = unsafe { BorrowedFd::borrow_raw(master) };
    let stdout = unsafe { BorrowedFd::borrow_raw(stdout) };
    let mut buf = [0u8; 4096];
    loop {
        let mut readfds = FdSet::new();
        readfds.insert(stdin);
        readfds.insert(master);

        match select::select(None, Some(&mut readfds), None, None, None) {
            Ok(_) => {}
            Err(nix::errno::Errno::EINTR) => continue,
            Err(e) => panic!("select failed: {e}"),
        }

        if readfds.contains(stdin) {
            copy_all(&mut buf, stdin, master).expect("Failed to copy from stdin to master");
        }

        if readfds.contains(master) {
            copy_all(&mut buf, master, stdout).expect("Failed to copy from master to stdout");
        }
    }    
}

fn copy_all(mut buf: &mut [u8], src: BorrowedFd, dst: BorrowedFd) -> io::Result<()> {
    let n = read(src, buf).map_err(|e| io::Error::from_raw_os_error(e as i32))?;
    buf = &mut buf[..n];
    while !buf.is_empty() {
        let n = nix::unistd::write(dst, buf).map_err(|e| io::Error::from_raw_os_error(e as i32))?;
        buf = &mut buf[n..];
    }

    Ok(())
}

pub fn resize_slightly(master: RawFd) {
    let mut ws = get_winsize(master).expect("Failed to get winsize");
    ws.ws_row += 1;
    resize_pty(master, ws).expect("Failed to resize pty");
    unsafe {libc::write(master, c"".as_ptr().cast(), 1)}; // try to force update
}

fn setup_resize_handler(master: RawFd, stdin: RawFd) {
    static mut MASTER_FD: RawFd = -1;
    unsafe {
        MASTER_FD = master;
    }
    assert_eq!(stdin, 0, "stdin should be fd 0");
    extern "C" fn resize_handler(_sig: libc::c_int) {
        let _ = send_resize(unsafe { MASTER_FD }, 0);
    }

    let sa = SigAction::new(
        SigHandler::Handler(resize_handler),
        SaFlags::SA_RESTART,
        SigSet::empty(),
    );

    unsafe {
        sigaction(Signal::SIGWINCH, &sa).expect("sigaction failed");
    }
}

fn c_result<T>(res: libc::c_int, ok: T) -> Result<T, std::io::Error> {
    if res >= 0 {
        Ok(ok)
    } else {
        Err(std::io::Error::last_os_error())
    }
}

fn resize_pty(master: RawFd, ws: libc::winsize) -> Result<(), std::io::Error> {
    c_result(unsafe { libc::ioctl(master, libc::TIOCSWINSZ, &ws) }, ())
}

fn get_winsize(fd: RawFd) -> Result<libc::winsize, std::io::Error> {
    let mut ws = unsafe { std::mem::zeroed::<libc::winsize>() };
    c_result(unsafe { libc::ioctl(fd, libc::TIOCGWINSZ, &mut ws) }, ws)
}

fn send_resize(master: RawFd, stdin: RawFd) -> Result<(), std::io::Error> {
    let ws = get_winsize(stdin)?;
    resize_pty(master, ws)?;
    unsafe {libc::write(master, c"".as_ptr().cast(), 1)}; // try to force update

    Ok(())
}

fn enter_raw_mode(fd: RawFd) {
    let mut termios = unsafe { std::mem::zeroed::<libc::termios>() };
    if unsafe { libc::tcgetattr(fd, &mut termios) } != 0 {
        panic!("Failed to get terminal attributes");
    }

    unsafe { libc::cfmakeraw(&mut termios) };

    if unsafe { libc::tcsetattr(fd, libc::TCSANOW, &termios) } != 0 {
        panic!("Failed to set terminal attributes");
    }
}

fn receive_fd(path: &PathBuf) -> RawFd {
    let stream = UnixStream::connect(path).expect("Failed to connect to socket");

    let mut ancdata = cmsg_space!([RawFd; 1]);
    let mut buf = [0u8; 1];
    let mut iov = [IoSliceMut::new(&mut buf)];
    let msg = recvmsg::<()>(
        stream.as_raw_fd(),
        &mut iov,
        Some(&mut ancdata),
        MsgFlags::MSG_CMSG_CLOEXEC,
    )
    .expect("Failed to receive message");

    stream
        .shutdown(std::net::Shutdown::Both)
        .expect("Failed to shutdown stream");

    let ControlMessageOwned::ScmRights(fds) = msg
        .cmsgs()
        .expect("Couldn't get cmsgs'")
        .next()
        .expect("No control message received")
    else {
        panic!("Expected a control message with file descriptors");
    };

    fds[0]
}

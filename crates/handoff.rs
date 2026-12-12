// The listening-socket handoff between `pursc watch` (or `pursc serve`) and the dev builds it runs, included by
// both crates. `pursc watch` runs each build with one end of a Unix socket pair inherited as `PURSC_HANDOFF_FD`.
// A program's `serve` sends `LISTEN <pid> <host> <port>\n` on it. The watcher answers one byte: `Y` with the listening socket a previous
// build bound for that address attached, or `N`. After an `N` the program binds the port itself and sends `B` with
// the new socket attached, for the next build. Either way the watcher then knows that build is serving, so it
// stops the previous one, which only stops accepting and finishes its open requests: the socket, and its backlog,
// never close, so no request is refused during a restart.

/// Sends one byte, with `fd` attached when there is one.
pub unsafe fn send_fd(sock: i32, byte: u8, fd: Option<i32>) -> std::io::Result<()> {
    unsafe {
        let mut data = [byte];
        let mut iov = libc::iovec { iov_base: data.as_mut_ptr().cast(), iov_len: 1 };
        let mut space = [0u64; 8];
        let mut msg: libc::msghdr = std::mem::zeroed();
        msg.msg_iov = &mut iov;
        msg.msg_iovlen = 1;
        if let Some(fd) = fd {
            msg.msg_control = space.as_mut_ptr().cast();
            msg.msg_controllen = libc::CMSG_SPACE(std::mem::size_of::<i32>() as u32) as _;
            let c = libc::CMSG_FIRSTHDR(&msg);
            (*c).cmsg_level = libc::SOL_SOCKET;
            (*c).cmsg_type = libc::SCM_RIGHTS;
            (*c).cmsg_len = libc::CMSG_LEN(std::mem::size_of::<i32>() as u32) as _;
            std::ptr::write_unaligned(libc::CMSG_DATA(c).cast::<i32>(), fd);
        }
        if libc::sendmsg(sock, &msg, 0) == 1 { Ok(()) } else { Err(std::io::Error::last_os_error()) }
    }
}

/// Receives one byte and the descriptor attached to it, if any.
pub unsafe fn recv_fd(sock: i32) -> std::io::Result<(u8, Option<i32>)> {
    unsafe {
        let mut data = [0u8];
        let mut iov = libc::iovec { iov_base: data.as_mut_ptr().cast(), iov_len: 1 };
        let mut space = [0u64; 8];
        let mut msg: libc::msghdr = std::mem::zeroed();
        msg.msg_iov = &mut iov;
        msg.msg_iovlen = 1;
        msg.msg_control = space.as_mut_ptr().cast();
        msg.msg_controllen = std::mem::size_of_val(&space) as _;
        match libc::recvmsg(sock, &mut msg, 0) {
            1 => {}
            0 => return Err(std::io::ErrorKind::UnexpectedEof.into()),
            _ => return Err(std::io::Error::last_os_error()),
        }
        let c = libc::CMSG_FIRSTHDR(&msg);
        let fd = (!c.is_null() && (*c).cmsg_level == libc::SOL_SOCKET && (*c).cmsg_type == libc::SCM_RIGHTS)
            .then(|| std::ptr::read_unaligned(libc::CMSG_DATA(c).cast::<i32>()));
        Ok((data[0], fd))
    }
}

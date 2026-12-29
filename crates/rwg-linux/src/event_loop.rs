//! Shared Linux wait set. Drain each display's userspace queue before
//! sleeping. The display and optional transfer descriptors stay borrowed
//! only until poll returns. GLib folds in its private context and timeout.
use std::{
    io,
    os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd},
    sync::Arc,
};

pub(crate) struct EventLoop {
    wake: Arc<OwnedFd>,
}
pub(crate) enum Step<G> {
    Exit,
    Retry,
    Wait(G),
}

pub(crate) struct Wait {
    timeout: i32,
    pub flags: i16,
    pub writers: Vec<RawFd>,
}
impl Wait {
    pub fn deadline(&mut self, ms: i32) {
        self.timeout = self.timeout.min(ms.max(0));
    }
}
pub(crate) struct Ready {
    #[cfg(feature = "x11")]
    pub changed: bool,
    #[cfg(any(feature = "wayland", test))]
    pub display: i16,
}
impl EventLoop {
    pub fn new() -> Result<Self, String> {
        // SAFETY: eventfd returns a new descriptor on success.
        let fd = unsafe { libc::eventfd(0, libc::EFD_CLOEXEC | libc::EFD_NONBLOCK) };
        if fd < 0 {
            return Err(io::Error::last_os_error().to_string());
        }
        // SAFETY: just created, uniquely owned.
        let wake = Arc::new(unsafe { OwnedFd::from_raw_fd(fd) });
        Ok(Self { wake })
    }
    pub fn install(&self) {
        let wake = self.wake.clone();
        rwg_engine::host::set_waker(move || signal(&wake));
    }
    /// The display can return a protocol guard that must survive the poll.
    /// Drop it on failure and finish it before dispatching more callbacks.
    pub fn run<G>(
        &self,
        display: RawFd,
        mut poll: impl FnMut(&mut [libc::pollfd], i32) -> i32,
        mut prepare: impl FnMut(&mut Wait) -> Result<Step<G>, String>,
        mut finish: impl FnMut(G, Ready) -> Result<(), String>,
    ) -> Result<(), String> {
        let mut wait = Wait {
            timeout: i32::MAX,
            flags: libc::POLLIN,
            writers: Vec::new(),
        };
        loop {
            wait.timeout = i32::MAX;
            wait.flags = libc::POLLIN;
            wait.writers.clear();
            let guard = match prepare(&mut wait)? {
                Step::Exit => return Ok(()),
                Step::Retry => continue,
                Step::Wait(guard) => guard,
            };
            let timeout = if wait.timeout == i32::MAX {
                -1
            } else {
                wait.timeout
            };
            let ready = self.wait(
                display,
                wait.flags,
                timeout,
                wait.writers.iter().copied(),
                &mut poll,
            )?;
            finish(guard, ready)?;
        }
    }
    fn wait(
        &self,
        display: RawFd,
        events: i16,
        timeout: i32,
        writers: impl ExactSizeIterator<Item = RawFd>,
        poll: impl FnOnce(&mut [libc::pollfd], i32) -> i32,
    ) -> Result<Ready, String> {
        let mut stack = [libc::pollfd {
            fd: -1,
            events: libc::POLLIN,
            revents: 0,
        }; 4];
        let mut heap;
        let n = 2 + writers.len();
        let fds = if n <= stack.len() {
            &mut stack[..n]
        } else {
            heap = vec![stack[0]; n];
            &mut heap[..]
        };
        fds[0].fd = display;
        fds[0].events = events;
        fds[1].fd = self.wake.as_raw_fd();
        for (f, fd) in fds[2..].iter_mut().zip(writers) {
            f.fd = fd;
            f.events = libc::POLLOUT;
        }
        let status = poll(fds, timeout);
        if status < 0 {
            let error = io::Error::last_os_error();
            if error.kind() != io::ErrorKind::Interrupted {
                return Err(error.to_string());
            }
            return Ok(Ready {
                #[cfg(feature = "x11")]
                changed: false,
                #[cfg(any(feature = "wayland", test))]
                display: 0,
            });
        }
        if fds[1].revents != 0 {
            let mut count = 0u64;
            // SAFETY: a single eight-byte read consumes all accumulated wakes.
            unsafe {
                libc::read(fds[1].fd, (&mut count as *mut u64).cast(), 8);
            }
        }
        if fds[0].revents & (libc::POLLNVAL | libc::POLLERR | libc::POLLHUP) != 0
            && fds[0].revents & libc::POLLIN == 0
        {
            return Err("display disconnected".into());
        }
        Ok(Ready {
            #[cfg(any(feature = "wayland", test))]
            display: fds[0].revents,
            #[cfg(feature = "x11")]
            changed: status > 0,
        })
    }
}
#[cfg(any(feature = "wayland", test))]
pub(crate) fn poll(fds: &mut [libc::pollfd], timeout: i32) -> i32 {
    // SAFETY: the slice holds all live descriptors through the call.
    unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as _, timeout) }
}

fn signal(fd: &OwnedFd) {
    loop {
        // SAFETY: the shared eventfd stays open for this entire write.
        let rc = unsafe { libc::write(fd.as_raw_fd(), (&1u64 as *const u64).cast(), 8) };
        // A full counter already guarantees a wake.
        if rc >= 0 || io::Error::last_os_error().kind() != io::ErrorKind::Interrupted {
            break;
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn wake_coalesces_and_preserves_display_readiness() {
        use std::io::Write;
        let events = EventLoop::new().unwrap();
        let (a, mut b) = io::pipe().unwrap();
        for _ in 0..10 {
            signal(&events.wake)
        }
        b.write_all(b"a").unwrap();
        let ready = events
            .wait(a.as_raw_fd(), libc::POLLIN, 50, std::iter::empty(), poll)
            .unwrap();
        assert_ne!(ready.display & libc::POLLIN, 0);
        let mut count = 0u64;
        // SAFETY: the eventfd is live and count is writable.
        assert_eq!(
            unsafe { libc::read(events.wake.as_raw_fd(), (&mut count as *mut u64).cast(), 8) },
            -1
        );
        assert_eq!(io::Error::last_os_error().kind(), io::ErrorKind::WouldBlock);
    }
}

//! Tells when this Mac's network changed: Wi-Fi joined, a cable plugged in, a new
//! address. notify(3) keeps a flag in shared memory for it, so nothing waits for
//! the news and a look costs next to nothing.

use std::ffi::{c_char, c_int, CStr};

/// `kNotifySCNetworkChange` of `<notify_keys.h>`.
const NETWORK_CHANGE: &CStr = c"com.apple.system.config.network_change";
const NOTIFY_STATUS_OK: u32 = 0;

// libSystem: notify(3).
unsafe extern "C" {
    fn notify_register_check(name: *const c_char, out_token: *mut c_int) -> u32;
    fn notify_check(token: c_int, check: *mut c_int) -> u32;
    fn notify_cancel(token: c_int) -> u32;
}

pub(crate) struct NetworkWatch {
    token: c_int,
}

impl NetworkWatch {
    /// `None` when the system does not say when the network changes.
    pub(crate) fn start() -> Option<Self> {
        Self::on(NETWORK_CHANGE)
    }

    fn on(name: &CStr) -> Option<Self> {
        let mut token = -1;
        // SAFETY: the name is NUL-terminated and `token` is a valid out-pointer.
        let status = unsafe { notify_register_check(name.as_ptr(), &mut token) };
        if status != NOTIFY_STATUS_OK {
            tracing::debug!(status, "network change notification unavailable");
            return None;
        }
        let mut watch = Self { token };
        // The first look after a registration always says yes.
        watch.changed();
        Some(watch)
    }

    /// Whether the network changed since the last call.
    pub(crate) fn changed(&mut self) -> bool {
        let mut check = 0;
        // SAFETY: the token is registered until `drop` and `check` is a valid out-pointer.
        let status = unsafe { notify_check(self.token, &mut check) };
        status == NOTIFY_STATUS_OK && check != 0
    }
}

impl Drop for NetworkWatch {
    fn drop(&mut self) {
        // SAFETY: the token came from a successful registration and is cancelled once.
        unsafe { notify_cancel(self.token) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    unsafe extern "C" {
        fn notify_post(name: *const c_char) -> u32;
    }

    #[test]
    fn each_change_is_told_once() {
        // Of this test alone, so no real change of the network can disturb it.
        let name = std::ffi::CString::new(format!("herdr.test.network.{}", std::process::id()));
        let name = name.expect("name");
        let mut watch = NetworkWatch::on(&name).expect("watch");
        assert!(!watch.changed());
        for _ in 0..2 {
            // SAFETY: the name is NUL-terminated.
            unsafe { notify_post(name.as_ptr()) };
            let told = (0..200).any(|_| {
                std::thread::sleep(std::time::Duration::from_millis(5));
                watch.changed()
            });
            assert!(told);
            assert!(!watch.changed());
        }
        assert!(NetworkWatch::start().is_some());
    }
}

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc;
use std::thread::{self, JoinHandle};
use std::time::Duration;

use anyhow::Context;
use windows::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::SystemInformation::GetTickCount64;
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, GetMessageW, PeekMessageW, PostThreadMessageW, SetWindowsHookExW,
    UnhookWindowsHookEx, HHOOK, KBDLLHOOKSTRUCT, KBDLLHOOKSTRUCT_FLAGS, LLKHF_INJECTED,
    LLMHF_INJECTED, MSG, MSLLHOOKSTRUCT, PM_NOREMOVE, WH_KEYBOARD_LL, WH_MOUSE_LL, WM_QUIT,
};

// Only a timestamp is retained: no keys, mouse positions, or input history.
static CLOCK: InputClock = InputClock(AtomicU64::new(0));

struct InputClock(AtomicU64);

impl InputClock {
    fn keyboard(&self, flags: KBDLLHOOKSTRUCT_FLAGS, now: u64) {
        if flags.0 & LLKHF_INJECTED.0 == 0 {
            self.0.store(now, Ordering::Relaxed);
        }
    }

    fn mouse(&self, flags: u32, now: u64) {
        if flags & LLMHF_INJECTED == 0 {
            self.0.store(now, Ordering::Relaxed);
        }
    }

    fn elapsed(&self, now: u64) -> Duration {
        // Another thread may observe input after the caller sampled `now`.
        Duration::from_millis(now.saturating_sub(self.0.load(Ordering::Relaxed)))
    }
}

pub fn time() -> Duration {
    CLOCK.elapsed(unsafe { GetTickCount64() })
}

/// Owns the hooks for the application's lifetime, independently of tracker retries.
pub struct Monitor {
    thread_id: u32,
    thread: Option<JoinHandle<()>>,
}

impl Monitor {
    pub fn start() -> anyhow::Result<Self> {
        let (ready_tx, ready_rx) = mpsc::sync_channel(1);
        let thread = thread::Builder::new()
            .name("physical-input".into())
            .spawn(move || {
                match install_hooks() {
                    Ok((_keyboard, _mouse)) => {
                        // Ensure PostThreadMessage can reach this thread even before
                        // its first GetMessage. Hook callbacks run on this thread.
                        let mut message = MSG::default();
                        unsafe {
                            let _ = PeekMessageW(&mut message, None, 0, 0, PM_NOREMOVE);
                        }
                        if ready_tx.send(Ok(unsafe { GetCurrentThreadId() })).is_err() {
                            return;
                        }
                        loop {
                            let result = unsafe { GetMessageW(&mut message, None, 0, 0) }.0;
                            if result <= 0 {
                                if result == -1 {
                                    eprintln!(
                                        "Input monitor message loop failed: {}",
                                        std::io::Error::last_os_error()
                                    );
                                }
                                break;
                            }
                        }
                    }
                    Err(error) => {
                        let _ = ready_tx.send(Err(error));
                    }
                }
            })
            .context("start input monitor thread")?;

        match ready_rx
            .recv()
            .context("input monitor stopped during startup")?
        {
            Ok(thread_id) => Ok(Self {
                thread_id,
                thread: Some(thread),
            }),
            Err(error) => {
                let _ = thread.join();
                Err(error)
            }
        }
    }
}

impl Drop for Monitor {
    fn drop(&mut self) {
        unsafe {
            let _ = PostThreadMessageW(self.thread_id, WM_QUIT, WPARAM(0), LPARAM(0));
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

struct Hook(HHOOK);

impl Drop for Hook {
    fn drop(&mut self) {
        unsafe {
            let _ = UnhookWindowsHookEx(self.0);
        }
    }
}

fn install_hooks() -> anyhow::Result<(Hook, Hook)> {
    // Bootstrap once from Windows so restarting while already idle preserves that
    // idle time. Pre-start input cannot be classified; after startup we never use
    // GetLastInputInfo again because synthetic input also updates it.
    let mut info = LASTINPUTINFO::default();
    info.cbSize = std::mem::size_of_val(&info) as u32;
    let has_input = unsafe { GetLastInputInfo(&mut info) }.as_bool();
    let now = unsafe { GetTickCount64() };
    let elapsed = if has_input {
        (now as u32).wrapping_sub(info.dwTime) as u64
    } else {
        0
    };
    CLOCK
        .0
        .store(now.saturating_sub(elapsed), Ordering::Relaxed);

    let module = unsafe { GetModuleHandleW(None) }.context("get input hook module")?;
    let keyboard = Hook(
        unsafe { SetWindowsHookExW(WH_KEYBOARD_LL, Some(keyboard_hook), Some(module.into()), 0) }
            .context("install keyboard input hook")?,
    );
    let mouse = Hook(
        unsafe { SetWindowsHookExW(WH_MOUSE_LL, Some(mouse_hook), Some(module.into()), 0) }
            .context("install mouse input hook")?,
    );
    Ok((keyboard, mouse))
}

unsafe extern "system" fn keyboard_hook(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code == 0 {
        // Windows guarantees a valid event pointer for HC_ACTION (code == 0).
        let event = &*(lparam.0 as *const KBDLLHOOKSTRUCT);
        CLOCK.keyboard(event.flags, GetTickCount64());
    }
    // Observe input only; never suppress it or disrupt other hooks.
    CallNextHookEx(None, code, wparam, lparam)
}

unsafe extern "system" fn mouse_hook(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code == 0 {
        let event = &*(lparam.0 as *const MSLLHOOKSTRUCT);
        CLOCK.mouse(event.flags, GetTickCount64());
    }
    CallNextHookEx(None, code, wparam, lparam)
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::UI::WindowsAndMessaging::{
        LLKHF_EXTENDED, LLKHF_LOWER_IL_INJECTED, LLMHF_LOWER_IL_INJECTED,
    };

    #[test]
    fn synthetic_keyboard_and_mouse_do_not_keep_user_active() {
        let clock = InputClock(AtomicU64::new(1_000));
        for now in (2_000..=602_000).step_by(1_000) {
            clock.keyboard(LLKHF_INJECTED, now);
            clock.mouse(LLMHF_INJECTED, now);
        }
        assert_eq!(clock.elapsed(602_000), Duration::from_secs(601));

        // Lower-integrity injected events also carry the general injected flag.
        clock.keyboard(LLKHF_INJECTED | LLKHF_LOWER_IL_INJECTED, 603_000);
        clock.mouse(LLMHF_INJECTED | LLMHF_LOWER_IL_INJECTED, 603_000);
        assert_eq!(clock.elapsed(603_000), Duration::from_secs(602));

        // A real key resets idle even with unrelated keyboard flags set.
        clock.keyboard(LLKHF_EXTENDED, 604_000);
        assert_eq!(clock.elapsed(605_000), Duration::from_secs(1));
        clock.mouse(0, 606_000);
        assert_eq!(clock.elapsed(607_000), Duration::from_secs(1));
    }

    #[test]
    fn elapsed_handles_long_uptime_and_concurrent_input() {
        let now = u32::MAX as u64 + 10_000;
        let clock = InputClock(AtomicU64::new(now));
        assert_eq!(clock.elapsed(now + 301_000), Duration::from_secs(301));
        clock.mouse(0, now + 302_000);
        assert_eq!(clock.elapsed(now + 301_000), Duration::ZERO);
    }
}

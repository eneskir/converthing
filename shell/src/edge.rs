//! Notices files that are dragged to the right edge of the screen.
//!
//! Windows tells of a drag only to the window under it. So while a mouse button is held at the edge, a strip that nobody
//! sees stands there and is told what is dragged. At any other time there is none that could take a click.

use std::ffi::OsString;
use std::os::windows::ffi::OsStringExt;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Sender};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use windows::Win32::Foundation::{COLORREF, HWND, POINT, POINTL};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITOR_DEFAULTTONULL, MONITORINFO, MonitorFromPoint,
};
use windows::Win32::System::Com::{DVASPECT_CONTENT, FORMATETC, IDataObject, TYMED_HGLOBAL};
use windows::Win32::System::Ole::{
    CF_HDROP, DROPEFFECT, DROPEFFECT_COPY, DROPEFFECT_NONE, IDropTarget, IDropTarget_Impl, OleInitialize, OleUninitialize,
    RegisterDragDrop, ReleaseStgMedium, RevokeDragDrop,
};
use windows::Win32::System::SystemServices::MODIFIERKEYS_FLAGS;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_LBUTTON, VK_RBUTTON};
use windows::Win32::UI::Shell::{DragQueryFileW, HDROP};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, DispatchMessageW, GetCursorPos, HWND_TOPMOST, LWA_ALPHA, MSG, PM_REMOVE, PeekMessageW,
    SW_HIDE, SWP_NOACTIVATE, SWP_SHOWWINDOW, SetLayeredWindowAttributes, SetWindowPos, ShowWindow, WS_EX_LAYERED,
    WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};
use windows_core::{Ref, Result, implement, w};

/// What happens at the edge. Whoever is told must answer fast: the program that holds the files waits meanwhile.
pub enum News {
    /// These files are held there, at this height of the screen.
    Come { files: Vec<PathBuf>, at: (i32, i32) },
    /// They were let go of, or taken away again.
    Gone,
}

/// So near to the edge the strip comes, in dots of the screen.
const NEAR: i32 = 3;
const STRIP: i32 = 8;
/// Whoever takes hold of something here already drags a scroll bar.
const BEGINS_HERE: i32 = 40;

/// Watches until it is dropped.
pub struct Edge {
    is_over: Arc<AtomicBool>,
    is_covered: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Edge {
    /// `width`: how far from the edge, in dots of a usual screen, files still belong to what is shown there.
    pub fn watch(width: i32, tell: impl Fn(News) + Send + 'static) -> Self {
        let is_over = Arc::new(AtomicBool::new(false));
        let is_covered = Arc::new(AtomicBool::new(false));
        let (ends, covers) = (is_over.clone(), is_covered.clone());
        let thread = thread::spawn(move || {
            if let Err(error) = watch(&ends, &covers, width, &tell) {
                eprintln!("{error}");
            }
        });
        Self { is_over, is_covered, thread: Some(thread) }
    }

    /// What the files can be dropped on stands there now. Until then the strip keeps their place.
    pub fn is_ready(&self) {
        self.is_covered.store(true, Ordering::Relaxed);
    }
}

impl Drop for Edge {
    fn drop(&mut self) {
        self.is_over.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// Ole on this thread, for as long as this lives.
struct Ole;

impl Ole {
    fn begin() -> Result<Self> {
        unsafe { OleInitialize(None)? };
        Ok(Self)
    }
}

impl Drop for Ole {
    fn drop(&mut self) {
        unsafe { OleUninitialize() };
    }
}

struct Strip(HWND);

impl Strip {
    fn new(found: Sender<Vec<PathBuf>>) -> Result<Self> {
        let look = WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE;
        unsafe {
            let window = CreateWindowExW(look, w!("STATIC"), w!(""), WS_POPUP, 0, 0, 0, 0, None, None, None, None)?;
            let strip = Self(window);
            // With nothing at all to see Windows would look through it.
            SetLayeredWindowAttributes(window, COLORREF(0), 1, LWA_ALPHA)?;
            let target: IDropTarget = Target(found).into();
            RegisterDragDrop(window, &target)?;
            Ok(strip)
        }
    }

    fn show(&self, screen: &Screen) {
        let (x, height) = (screen.right - STRIP, screen.bottom - screen.top);
        let _ =
            unsafe { SetWindowPos(self.0, Some(HWND_TOPMOST), x, screen.top, STRIP, height, SWP_NOACTIVATE | SWP_SHOWWINDOW) };
    }

    fn hide(&self) {
        let _ = unsafe { ShowWindow(self.0, SW_HIDE) };
    }
}

impl Drop for Strip {
    fn drop(&mut self) {
        unsafe {
            let _ = RevokeDragDrop(self.0);
            let _ = DestroyWindow(self.0);
        }
    }
}

#[implement(IDropTarget)]
struct Target(Sender<Vec<PathBuf>>);

impl IDropTarget_Impl for Target_Impl {
    fn DragEnter(&self, data: Ref<IDataObject>, _: MODIFIERKEYS_FLAGS, _: &POINTL, effect: *mut DROPEFFECT) -> Result<()> {
        let files = data.as_ref().map(files_in).unwrap_or_default();
        let is_ours = !files.is_empty();
        if is_ours {
            let _ = self.0.send(files);
        }
        answer(effect, is_ours);
        Ok(())
    }

    fn DragOver(&self, _: MODIFIERKEYS_FLAGS, _: &POINTL, effect: *mut DROPEFFECT) -> Result<()> {
        answer(effect, true);
        Ok(())
    }

    fn DragLeave(&self) -> Result<()> {
        Ok(())
    }

    /// Let go before anything was there to choose from: nothing is done.
    fn Drop(&self, _: Ref<IDataObject>, _: MODIFIERKEYS_FLAGS, _: &POINTL, effect: *mut DROPEFFECT) -> Result<()> {
        answer(effect, false);
        Ok(())
    }
}

fn answer(effect: *mut DROPEFFECT, takes: bool) {
    if let Some(effect) = unsafe { effect.as_mut() } {
        *effect = if takes { *effect & DROPEFFECT_COPY } else { DROPEFFECT_NONE };
    }
}

fn files_in(data: &IDataObject) -> Vec<PathBuf> {
    let asked = FORMATETC {
        cfFormat: CF_HDROP.0,
        ptd: std::ptr::null_mut(),
        dwAspect: DVASPECT_CONTENT.0,
        lindex: -1,
        tymed: TYMED_HGLOBAL.0 as u32,
    };
    unsafe {
        let Ok(mut given) = data.GetData(&asked) else { return Vec::new() };
        let drop = HDROP(given.u.hGlobal.0);
        let count = DragQueryFileW(drop, u32::MAX, None);
        let files = (0..count).map(|number| {
            let mut name = vec![0; DragQueryFileW(drop, number, None) as usize + 1];
            let long = DragQueryFileW(drop, number, Some(&mut name)) as usize;
            PathBuf::from(OsString::from_wide(&name[..long]))
        });
        let files = files.collect();
        ReleaseStgMedium(&mut given);
        files
    }
}

/// The part of a screen that windows can have, when nothing else is right of it.
struct Screen {
    top: i32,
    right: i32,
    bottom: i32,
}

impl Screen {
    fn under(at: POINT) -> Option<Self> {
        let mut told = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..MONITORINFO::default() };
        unsafe {
            if !GetMonitorInfoW(MonitorFromPoint(at, MONITOR_DEFAULTTONEAREST), &mut told).as_bool() {
                return None;
            }
            let beyond = MonitorFromPoint(POINT { x: told.rcMonitor.right + 1, y: at.y }, MONITOR_DEFAULTTONULL);
            let is_outermost = beyond.is_invalid();
            is_outermost.then_some(Self { top: told.rcWork.top, right: told.rcWork.right, bottom: told.rcWork.bottom })
        }
    }
}

/// What the held mouse is doing.
#[derive(Clone, Copy, PartialEq)]
enum Held {
    Nothing,
    /// Taken hold of somewhere else, so it may be a drag.
    Elsewhere,
    /// Taken hold of at the edge itself.
    Here,
}

fn watch(is_over: &AtomicBool, is_covered: &AtomicBool, width: i32, tell: &dyn Fn(News)) -> Result<()> {
    const IDLE: Duration = Duration::from_millis(100);
    const AWAKE: Duration = Duration::from_millis(15);
    let _ole = Ole::begin()?;
    let (found, finds) = mpsc::channel();
    let strip = Strip::new(found)?;
    let (mut held, mut is_shown, mut has_come) = (Held::Nothing, false, false);
    while !is_over.load(Ordering::Relaxed) {
        let mut message = MSG::default();
        while unsafe { PeekMessageW(&mut message, None, 0, 0, PM_REMOVE) }.as_bool() {
            unsafe { DispatchMessageW(&message) };
        }
        let mut at = POINT::default();
        let is_held = [VK_LBUTTON, VK_RBUTTON].iter().any(|key| unsafe { GetAsyncKeyState(i32::from(key.0)) } < 0);
        let screen = if is_held && unsafe { GetCursorPos(&mut at) }.is_ok() { Screen::under(at) } else { None };
        let from_edge = screen.as_ref().map_or(i32::MAX, |screen| screen.right - at.x);
        held = match held {
            _ if !is_held => Held::Nothing,
            Held::Nothing if from_edge <= BEGINS_HERE => Held::Here,
            Held::Nothing => Held::Elsewhere,
            other => other,
        };
        if let Some(files) = finds.try_iter().last()
            && !has_come
        {
            has_come = true;
            is_covered.store(false, Ordering::Relaxed);
            tell(News::Come { files, at: (at.x, at.y) });
        }
        // It stays until something else is there, or files that are let go of meanwhile would fall on another program.
        let is_near = from_edge <= if is_shown { BEGINS_HERE } else { NEAR };
        let is_wanted =
            held == Held::Elsewhere && if has_come { from_edge <= width && !is_covered.load(Ordering::Relaxed) } else { is_near };
        if is_wanted != is_shown {
            match screen.filter(|_| is_wanted) {
                Some(screen) => strip.show(&screen),
                None => strip.hide(),
            }
            is_shown = is_wanted;
        }
        if has_come && (!is_held || from_edge > width) {
            has_come = false;
            tell(News::Gone);
        }
        thread::sleep(if held == Held::Elsewhere { AWAKE } else { IDLE });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_ends_when_it_is_dropped() {
        let edge = Edge::watch(200, |_| ());
        thread::sleep(Duration::from_millis(50));
        drop(edge);
    }
}

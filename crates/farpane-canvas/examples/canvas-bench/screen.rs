//! What Windows really shows, and what this process used.

use anyhow::Context as _;
use windows::Win32::Foundation::{FILETIME, HWND, LPARAM, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_DONOTROUND, DwmSetWindowAttribute,
};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::ProcessStatus::{
    GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX,
};
use windows::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{BOOL, Result};

pub struct Shot {
    pub size: (u32, u32),
    pub bgra: Vec<u8>,
}

/// Copies the window's client area off the screen, with everything in front of it.
pub fn capture(hwnd: HWND) -> Result<Shot> {
    let (corner, (width, height)) = client(hwnd)?;
    let mut bgra = vec![0; width as usize * height as usize * 4];
    let mut info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width as i32,
            // Negative for rows from the top down.
            biHeight: -(height as i32),
            biPlanes: 1,
            biBitCount: 32,
            ..Default::default()
        },
        ..Default::default()
    };
    // SAFETY: `bgra` has room for every row that `info` describes, and
    // everything made here is released here.
    unsafe {
        let screen = GetDC(None);
        let memory = CreateCompatibleDC(Some(screen));
        let bitmap = CreateCompatibleBitmap(screen, width as i32, height as i32);
        let before = SelectObject(memory, bitmap.into());
        let copied = BitBlt(
            memory,
            0,
            0,
            width as i32,
            height as i32,
            Some(screen),
            corner.x,
            corner.y,
            SRCCOPY,
        );
        SelectObject(memory, before);
        GetDIBits(
            memory,
            bitmap,
            0,
            height,
            Some(bgra.as_mut_ptr().cast()),
            &mut info,
            DIB_RGB_COLORS,
        );
        let _ = DeleteObject(bitmap.into());
        let _ = DeleteDC(memory);
        ReleaseDC(None, screen);
        copied?;
    }
    Ok(Shot {
        size: (width, height),
        bgra,
    })
}

/// Windows 11 otherwise cuts the window's corners off the picture.
pub fn square_corners(hwnd: HWND) -> Result<()> {
    let square = DWMWCP_DONOTROUND;
    // SAFETY: `square` is a local of the size given.
    unsafe {
        DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            (&raw const square).cast(),
            size_of_val(&square) as u32,
        )
    }
}

/// The graphics processor that both GPUI and the layer use, which is the first.
pub fn graphics() -> anyhow::Result<String> {
    let first = farpane_media::adapters().into_iter().next();
    Ok(first.context("there is no graphics adapter")?.name)
}

/// Where the client area is on the screen, and its size.
fn client(hwnd: HWND) -> Result<(POINT, (u32, u32))> {
    let (mut area, mut corner) = (RECT::default(), POINT::default());
    // SAFETY: Both are locals of the right type.
    unsafe {
        GetClientRect(hwnd, &mut area)?;
        ClientToScreen(hwnd, &mut corner).ok()?;
    }
    Ok((corner, (area.right as u32, area.bottom as u32)))
}

/// Keeps the window in front without taking the keyboard, and sizes its client area.
pub fn place(hwnd: HWND, corner: Option<(i32, i32)>, size: (u32, u32)) -> Result<()> {
    let mut outer = RECT::default();
    // SAFETY: `outer` is a local of the right type.
    unsafe { GetWindowRect(hwnd, &mut outer)? };
    let (_, now) = client(hwnd)?;
    let (x, y) = corner.unwrap_or_default();
    let stay = if corner.is_none() {
        SWP_NOMOVE
    } else {
        Default::default()
    };
    // SAFETY: Windows checks the handle.
    unsafe {
        SetWindowPos(
            hwnd,
            Some(HWND_TOPMOST),
            x,
            y,
            outer.right - outer.left - now.0 as i32 + size.0 as i32,
            outer.bottom - outer.top - now.1 as i32 + size.1 as i32,
            SWP_NOACTIVATE | stay,
        )
    }
}

/// The work area corner of a display that the window is not on.
pub fn other_display(hwnd: HWND) -> Option<(i32, i32)> {
    unsafe extern "system" fn add(
        monitor: HMONITOR,
        _: HDC,
        area: *mut RECT,
        found: LPARAM,
    ) -> BOOL {
        // SAFETY: Windows passes on the pointer given below and a valid area.
        unsafe { (*(found.0 as *mut Vec<(HMONITOR, RECT)>)).push((monitor, *area)) };
        true.into()
    }
    let mut displays: Vec<(HMONITOR, RECT)> = Vec::new();
    // SAFETY: `displays` outlives the call, which runs `add` before returning.
    let here = unsafe {
        let _ = EnumDisplayMonitors(None, None, Some(add), LPARAM(&raw mut displays as isize));
        MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST)
    };
    let (_, area) = displays.iter().find(|(monitor, _)| *monitor != here)?;
    Some((area.left + 100, area.top + 100))
}

/// Presses and releases the left button there, without moving the real pointer.
/// Returns whether Windows would have sent a real click to this window.
pub fn click(hwnd: HWND, (x, y): (u32, u32)) -> Result<bool> {
    let at = LPARAM((y << 16 | x) as isize);
    let (corner, _) = client(hwnd)?;
    // SAFETY: Windows checks the handle, and these messages carry no pointers.
    unsafe {
        PostMessageW(Some(hwnd), WM_MOUSEMOVE, WPARAM(0), at)?;
        PostMessageW(Some(hwnd), WM_LBUTTONDOWN, WPARAM(1), at)?;
        PostMessageW(Some(hwnd), WM_LBUTTONUP, WPARAM(0), at)?;
        Ok(WindowFromPoint(POINT {
            x: corner.x + x as i32,
            y: corner.y + y as i32,
        }) == hwnd)
    }
}

/// Processor seconds and private memory in MiB used by this process so far.
pub fn used() -> Result<(f64, u64)> {
    let mut times = [FILETIME::default(); 4];
    let mut memory = PROCESS_MEMORY_COUNTERS_EX::default();
    let [created, ended, kernel, user] = &mut times;
    // SAFETY: Each pointer is to a local, with its size where one is asked for.
    unsafe {
        let process = GetCurrentProcess();
        GetProcessTimes(process, created, ended, kernel, user)?;
        GetProcessMemoryInfo(
            process,
            (&raw mut memory).cast::<PROCESS_MEMORY_COUNTERS>(),
            size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32,
        )?;
    }
    let seconds = |time: &FILETIME| {
        (u64::from(time.dwHighDateTime) << 32 | u64::from(time.dwLowDateTime)) as f64 / 1e7
    };
    Ok((
        seconds(kernel) + seconds(user),
        memory.PrivateUsage as u64 >> 20,
    ))
}

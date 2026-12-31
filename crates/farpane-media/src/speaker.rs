//! Plays sound through Windows' default output.

use std::sync::mpsc;
use std::thread;

use windows::Win32::Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0};
use windows::Win32::Media::Audio::*;
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
};
use windows::Win32::System::Threading::{
    AvRevertMmThreadCharacteristics, AvSetMmThreadCharacteristicsW, CreateEventW,
    WaitForSingleObject,
};
use windows::core::{Result, w};

use crate::playback::{self, Device, Frame, RATE};

pub use crate::playback::Speaker;

impl Speaker {
    /// Fails if there is nothing to play on now. If that changes later, the
    /// sound moves by itself.
    pub fn open() -> anyhow::Result<Self> {
        let (speaker, shared) = Self::unplayed();
        let (opened, opening) = mpsc::channel();
        thread::spawn(move || {
            // SAFETY: Undone below, on the same thread.
            let com = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
            let ahead = Ahead::new();
            playback::run(&shared, opened, Output::open);
            drop(ahead);
            if com.is_ok() {
                // SAFETY: Nothing made with COM is left on this thread.
                unsafe { CoUninitialize() };
            }
        });
        opening.recv()??;
        Ok(speaker)
    }
}

/// Has this thread run ahead of ordinary work, or a busy PC interrupts the sound.
/// It cannot be sent to another thread, as only this one can give that back.
struct Ahead(HANDLE);

impl Ahead {
    /// None if Windows does not allow it, and then the sound plays without.
    fn new() -> Option<Self> {
        // SAFETY: The name and the index outlive the call.
        let task = unsafe { AvSetMmThreadCharacteristicsW(w!("Pro Audio"), &mut 0) };
        task.ok().map(Self)
    }
}

impl Drop for Ahead {
    fn drop(&mut self) {
        // SAFETY: The handle is from `new`, on this same thread, and still in use.
        let _ = unsafe { AvRevertMmThreadCharacteristics(self.0) };
    }
}

struct Output {
    client: IAudioClient,
    render: IAudioRenderClient,
    /// Signaled when Windows wants more.
    ready: HANDLE,
    /// Initialized Rust storage, reused for every write to the native buffer.
    scratch: Vec<Frame>,
}

impl Output {
    fn open() -> Result<Self> {
        let block = size_of::<Frame>() as u16;
        let format = WAVEFORMATEX {
            wFormatTag: 3, // `f32`
            nChannels: 2,
            nSamplesPerSec: RATE,
            nAvgBytesPerSec: RATE * u32::from(block),
            nBlockAlign: block,
            wBitsPerSample: 32,
            cbSize: 0,
        };
        // Windows converts to what the output takes.
        let flags = AUDCLNT_STREAMFLAGS_EVENTCALLBACK
            | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM
            | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
        // SAFETY: Every pointer is to a local that outlives its call.
        unsafe {
            let devices: IMMDeviceEnumerator =
                CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
            let device = devices.GetDefaultAudioEndpoint(eRender, eConsole)?;
            let client: IAudioClient = device.Activate(CLSCTX_ALL, None)?;
            client.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, 0, 0, &format, None)?;
            let output = Self {
                render: client.GetService()?,
                scratch: vec![[0.0; 2]; client.GetBufferSize()? as usize],
                ready: CreateEventW(None, false, false, None)?,
                client,
            };
            output.client.SetEventHandle(output.ready)?;
            output.client.Start()?;
            Ok(output)
        }
    }
}

impl Device for Output {
    type Error = windows::core::Error;

    /// Wait until Windows wants more, then have `fill` write it.
    fn play(&mut self, fill: impl FnOnce(&mut [Frame])) -> Result<()> {
        // SAFETY: Windows gives a buffer for as many frames as asked for, which
        // is ours until it is released.
        unsafe {
            if WaitForSingleObject(self.ready, 2000) != WAIT_OBJECT_0 {
                return Err(AUDCLNT_E_DEVICE_INVALIDATED.into());
            }
            let frames =
                (self.scratch.len() as u32).saturating_sub(self.client.GetCurrentPadding()?);
            if frames == 0 {
                return Ok(());
            }
            let samples = &mut self.scratch[..frames as usize];
            fill(samples);
            // No Rust reference to uninitialized output memory, and no
            // callback or mutex acquisition while the device buffer is held.
            let buffer = self.render.GetBuffer(frames)?;
            buffer.copy_from_nonoverlapping(samples.as_ptr().cast(), size_of_val(samples));
            self.render.ReleaseBuffer(frames, 0)
        }
    }
}

impl Drop for Output {
    fn drop(&mut self) {
        // SAFETY: The handle is ours, and the client no longer signals it.
        unsafe {
            let _ = self.client.Stop();
            let _ = CloseHandle(self.ready);
        }
    }
}

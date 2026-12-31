//! Plays sound through ALSA's default output, which a desktop routes to PipeWire or
//! PulseAudio. ALSA's library is loaded when sound is first wanted, so nothing of it
//! is needed to build Farpane, and a computer without it only has no sound.

use std::ffi::{CStr, c_char, c_int, c_long, c_uint, c_ulong, c_void};
use std::ptr::{self, NonNull};
use std::sync::OnceLock;
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use libloading::Library;

use crate::playback::{self, Device, Frame, RATE, frames};

pub use crate::playback::Speaker;

const LIBRARY: &str = "libasound.so.2";
/// How much the device holds, which adds to what waits. More than on Windows, as
/// nothing has this thread run ahead of ordinary work.
const LATENCY_US: c_uint = 40_000;
/// The most that is written at once, if the device's period is not shorter.
const CHUNK: usize = frames(10);
/// A device that takes nothing for this long is gone. One that sleeps may need two
/// seconds to start.
const STALL: Duration = Duration::from_secs(5);
/// How long to wait for the first try to open the device.
const OPEN_WAIT: Duration = Duration::from_secs(5);
/// How often it may fail in a row, and recover, before it is opened again.
const RECOVERIES: u32 = 8;
/// Keeps a device that fails as soon as it is opened from taking a whole processor.
const BEFORE_REOPENING: Duration = Duration::from_millis(100);

// As in `alsa/pcm.h`.
const STREAM_PLAYBACK: c_int = 0;
const NONBLOCK: c_int = 1;
/// `f32`, as the processor has it.
const FORMAT_FLOAT: c_int = if cfg!(target_endian = "little") {
    14
} else {
    15
};
const ACCESS_RW_INTERLEAVED: c_int = 3;
const STATE_PREPARED: c_int = 2;
const EAGAIN: c_int = 11;

/// `snd_pcm_t`.
type Pcm = *mut c_void;

macro_rules! functions {
    ($($name:ident($($kind:ty),*) -> $out:ty;)*) => {
        struct Alsa {
            $($name: unsafe extern "C" fn($($kind),*) -> $out,)*
            /// Never unloaded once it is kept in [`Alsa::get`], as the plugins that
            /// it loads may still run.
            _library: Library,
        }

        impl Alsa {
            fn load(name: &str) -> Result<Self, libloading::Error> {
                // SAFETY: Loading ALSA's library runs nothing but its own set-up.
                let library = unsafe { Library::new(name)? };
                // SAFETY: Each is declared as in `alsa/pcm.h` and `alsa/error.h`,
                // and the library is kept with the pointers.
                unsafe {
                    Ok(Self {
                        $($name: *library.get(stringify!($name))?,)*
                        _library: library,
                    })
                }
            }
        }
    };
}

functions! {
    snd_pcm_open(*mut Pcm, *const c_char, c_int, c_int) -> c_int;
    snd_pcm_set_params(Pcm, c_int, c_int, c_uint, c_uint, c_int, c_uint) -> c_int;
    snd_pcm_get_params(Pcm, *mut c_ulong, *mut c_ulong) -> c_int;
    snd_pcm_state(Pcm) -> c_int;
    snd_pcm_wait(Pcm, c_int) -> c_int;
    snd_pcm_avail_update(Pcm) -> c_long;
    snd_pcm_writei(Pcm, *const c_void, c_ulong) -> c_long;
    snd_pcm_recover(Pcm, c_int, c_int) -> c_int;
    snd_pcm_drop(Pcm) -> c_int;
    snd_pcm_close(Pcm) -> c_int;
    snd_strerror(c_int) -> *const c_char;
}

impl Alsa {
    fn get(name: &str) -> Result<&'static Self, Failed> {
        static ALSA: OnceLock<Alsa> = OnceLock::new();
        if name == LIBRARY
            && let Some(alsa) = ALSA.get()
        {
            return Ok(alsa);
        }
        let alsa = Self::load(name).map_err(|error| {
            Failed(format!("ALSA's library, {name}, cannot be loaded: {error}"))
        })?;
        Ok(ALSA.get_or_init(|| alsa))
    }

    /// Fails if `code` is one of ALSA's errors.
    fn check(&self, code: c_int, doing: &str) -> Result<(), Failed> {
        if code >= 0 {
            return Ok(());
        }
        // SAFETY: It takes any number, and gives a string that ends with a zero and
        // is copied before anything else asks.
        let why = unsafe { CStr::from_ptr((self.snd_strerror)(code)) };
        Err(Failed(format!("{doing}: {}", why.to_string_lossy())))
    }
}

#[derive(Clone, Debug)]
struct Failed(String);

impl std::fmt::Display for Failed {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Failed {}

impl Speaker {
    /// Fails if there is nothing to play on now. If that changes later, the
    /// sound moves by itself.
    pub fn open() -> anyhow::Result<Self> {
        Self::open_from(LIBRARY)
    }

    fn open_from(library: &'static str) -> anyhow::Result<Self> {
        let (speaker, shared) = Self::unplayed();
        let (opened, opening) = mpsc::channel();
        thread::spawn(move || playback::run(&shared, opened, || Output::open(library)));
        // A sound server that hangs must not hold up the caller. The thread ends
        // once it is let go, as the speaker is gone by then.
        let Ok(first) = opening.recv_timeout(OPEN_WAIT) else {
            anyhow::bail!("the sound output does not answer");
        };
        first?;
        Ok(speaker)
    }
}

/// The open device. ALSA's handle stays on the thread that opened it, which the
/// pointer sees to.
struct Output {
    alsa: &'static Alsa,
    pcm: NonNull<c_void>,
    /// What is written next. Its length is the most written at once.
    scratch: Vec<Frame>,
    /// How many frames the device holds.
    buffer: usize,
    /// Failures recovered from since the last write that worked, and in all.
    failed: u32,
    recovered: u32,
}

impl Output {
    fn open(library: &str) -> Result<Self, Failed> {
        let alsa = Alsa::get(library)?;
        let mut pcm: Pcm = ptr::null_mut();
        // Without blocking, so that a device that is in use fails at once.
        // SAFETY: The name ends with a zero, and both pointers outlive the call.
        let code = unsafe {
            (alsa.snd_pcm_open)(&mut pcm, c"default".as_ptr(), STREAM_PLAYBACK, NONBLOCK)
        };
        alsa.check(code, "opening the default sound output")?;
        let Some(pcm) = NonNull::new(pcm) else {
            return Err(Failed("ALSA opened no sound output".into()));
        };
        // Closed from here on, also if setting it up fails.
        let mut output = Self {
            alsa,
            pcm,
            scratch: Vec::new(),
            buffer: 0,
            failed: 0,
            recovered: 0,
        };
        // ALSA converts to what the output takes.
        // SAFETY: The handle is open, and this is its thread.
        let code = unsafe {
            (alsa.snd_pcm_set_params)(
                pcm.as_ptr(),
                FORMAT_FLOAT,
                ACCESS_RW_INTERLEAVED,
                2,
                RATE,
                1,
                LATENCY_US,
            )
        };
        alsa.check(code, "setting up the sound output")?;
        let (mut buffer, mut period) = (0, 0);
        // SAFETY: The handle is open, and both numbers outlive the call.
        let code = unsafe { (alsa.snd_pcm_get_params)(pcm.as_ptr(), &mut buffer, &mut period) };
        alsa.check(code, "asking the sound output for its sizes")?;
        check_sizes(buffer, period)?;
        output.buffer = buffer as usize;
        output.scratch = vec![[0.0; 2]; (period as usize).min(CHUNK)];
        log::info!(
            "sound output: 32-bit float, stereo, {RATE} Hz, a buffer of {buffer} frames \
             in periods of {period}"
        );
        Ok(output)
    }

    /// How many frames the device has room for, or ALSA's error.
    fn room(&self) -> Result<usize, c_int> {
        // SAFETY: The handle is open, and this is its thread.
        let room = unsafe { (self.alsa.snd_pcm_avail_update)(self.pcm.as_ptr()) };
        usize::try_from(room).map_err(|_| room as c_int)
    }

    /// Wait until the device has room for more, or until `deadline`.
    fn wait(&self, deadline: Instant) -> Result<(), c_int> {
        let left = deadline.saturating_duration_since(Instant::now());
        // SAFETY: The handle is open, and this is its thread.
        let code =
            unsafe { (self.alsa.snd_pcm_wait)(self.pcm.as_ptr(), left.as_millis() as c_int) };
        if code < 0 { Err(code) } else { Ok(()) }
    }

    /// After an underrun or a suspend, make the device take sound again. It is of
    /// no more use if that fails, as when it was unplugged.
    fn recover(&mut self, error: c_int) -> Result<(), Failed> {
        self.failed += 1;
        self.recovered += 1;
        // While a driver is still suspended this waits, a second at a time.
        // SAFETY: The handle is open, and this is its thread. 1 keeps it quiet.
        let code = unsafe { (self.alsa.snd_pcm_recover)(self.pcm.as_ptr(), error, 1) };
        let recovered = self.alsa.check(code, "the sound output failed");
        if recovered.is_ok() && self.failed <= RECOVERIES {
            return Ok(());
        }
        thread::sleep(BEFORE_REOPENING);
        recovered.and(Err(Failed("the sound output keeps failing".into())))
    }

    /// Wait until a chunk can be written, and give its length.
    fn ready(&self, deadline: Instant) -> Result<usize, c_int> {
        loop {
            let room = self.room()?;
            if room >= self.scratch.len() {
                return Ok(self.scratch.len());
            }
            // The device starts when its buffer is full, which may not be a whole
            // number of chunks.
            // SAFETY: The handle is open, and this is its thread.
            let state = unsafe { (self.alsa.snd_pcm_state)(self.pcm.as_ptr()) };
            if room > 0 && state == STATE_PREPARED {
                return Ok(room);
            }
            if Instant::now() >= deadline {
                return Ok(0);
            }
            self.wait(deadline)?;
        }
    }

    /// Write the first `count` frames of `scratch`. Gives how many went, which are
    /// all unless the deadline came.
    fn write(&self, count: usize, deadline: Instant) -> Result<usize, c_int> {
        let mut done = 0;
        while done < count {
            let rest = &self.scratch[done..count];
            // SAFETY: The handle is open, and this is its thread. `rest` holds that
            // many frames of two `f32`, as the device was set up for, and ALSA
            // keeps no pointer to them.
            let wrote = unsafe {
                (self.alsa.snd_pcm_writei)(
                    self.pcm.as_ptr(),
                    rest.as_ptr().cast(),
                    rest.len() as c_ulong,
                )
            };
            match usize::try_from(wrote) {
                Ok(wrote) if wrote > 0 => done += wrote,
                Err(_) if wrote as c_int != -EAGAIN => return Err(wrote as c_int),
                _ if Instant::now() >= deadline => break,
                _ => self.wait(deadline)?,
            }
        }
        Ok(done)
    }
}

/// Sizes that nothing sensible has would have [`Output`] spin or allocate too much.
fn check_sizes(buffer: c_ulong, period: c_ulong) -> Result<(), Failed> {
    if period == 0 || period > buffer || buffer > c_ulong::from(RATE) * 10 {
        return Err(Failed(format!(
            "the sound output has a buffer of {buffer} frames and periods of {period}"
        )));
    }
    Ok(())
}

impl Device for Output {
    type Error = Failed;

    fn play(&mut self, fill: impl FnOnce(&mut [Frame])) -> Result<(), Failed> {
        let deadline = Instant::now() + STALL;
        let count = match self.ready(deadline) {
            Ok(0) => return Err(Failed("the sound output takes no more".into())),
            Ok(count) => count,
            Err(error) => return self.recover(error),
        };
        // No mutex is held while ALSA is called.
        fill(&mut self.scratch[..count]);
        match self.write(count, deadline) {
            Ok(done) if done == count => self.failed = 0,
            Ok(_) => return Err(Failed("the sound output takes no more".into())),
            Err(error) => return self.recover(error),
        }
        // A device that has played all of it already does not keep time, such as
        // ALSA's `null`. Do not spin on it.
        if self.room().is_ok_and(|room| room >= self.buffer) {
            thread::sleep(Duration::from_secs(1) * count as u32 / RATE);
        }
        Ok(())
    }
}

impl Drop for Output {
    fn drop(&mut self) {
        // What the device still holds is not waited for.
        // SAFETY: The handle is open, this is its thread, and nothing uses it after
        // this, the only place that closes it.
        unsafe {
            (self.alsa.snd_pcm_drop)(self.pcm.as_ptr());
            (self.alsa.snd_pcm_close)(self.pcm.as_ptr());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Quiet enough for a test that runs on somebody's desk.
    const QUIET: f32 = 0.01;

    /// Shows what would be logged of the device, with `--nocapture`.
    struct Printed;

    impl log::Log for Printed {
        fn enabled(&self, _: &log::Metadata) -> bool {
            true
        }

        fn log(&self, record: &log::Record) {
            println!("log: {}", record.args());
        }

        fn flush(&self) {}
    }

    #[test]
    fn opening_without_alsa_fails_plainly() {
        let error = Speaker::open_from("libasound-that-is-not-there.so.2")
            .err()
            .expect("there is no such library");
        assert!(
            error
                .to_string()
                .starts_with("ALSA's library, libasound-that-is-not-there.so.2, cannot be loaded"),
            "{error}"
        );
    }

    #[test]
    #[ignore = "needs a sound device"]
    fn a_second_of_quiet_sound_is_played_at_the_device_s_pace() {
        let speaker = Speaker::open().expect("the default output opens");
        let began = Instant::now();
        for unit in 0..100 {
            let samples: Vec<f32> = (unit * 480..(unit + 1) * 480)
                .flat_map(|i| {
                    let turns = 440.0 * i as f64 / f64::from(RATE);
                    let sample = (turns.fract() * std::f64::consts::TAU).sin() as f32 * QUIET;
                    [sample, sample]
                })
                .collect();
            speaker.play(&samples);
            let due = Duration::from_millis(10 * (unit as u64 + 1));
            thread::sleep(due.saturating_sub(began.elapsed()));
        }
        let (waiting, gaps) = speaker.state();
        println!("after a second, {waiting:?} waits, with {gaps} gaps");
        assert!(waiting < Duration::from_millis(400), "{waiting:?} waits");

        thread::sleep(Duration::from_millis(600));
        let (waiting, after) = speaker.state();
        println!("600 ms later, {waiting:?} waits, with {after} gaps");
        assert_eq!(waiting, Duration::ZERO, "the device takes nothing");
        assert!(after > gaps, "it has not noticed that it ran out");

        let began = Instant::now();
        drop(speaker);
        assert!(began.elapsed() < Duration::from_millis(100));
    }

    #[test]
    #[ignore = "needs a sound device"]
    fn writing_goes_on_after_an_underrun() {
        // Another test may have set it.
        let _ = log::set_logger(&Printed);
        log::set_max_level(log::LevelFilter::Info);
        let mut output = Output::open(LIBRARY).expect("the default output opens");
        let silence = |output: &mut Output| {
            let (began, mut written) = (Instant::now(), 0);
            while written < frames(200) {
                output
                    .play(|out| {
                        out.fill([0.0; 2]);
                        written += out.len();
                    })
                    .expect("the output takes sound");
            }
            began.elapsed()
        };
        let first = silence(&mut output);
        // Longer than the device's buffer, which then runs dry.
        thread::sleep(Duration::from_millis(300));
        let second = silence(&mut output);
        println!(
            "200 ms took {first:?} and then {second:?}, with {} recoveries and a buffer of {} \
             frames",
            output.recovered, output.buffer
        );
        for took in [first, second] {
            assert!(took > Duration::from_millis(80), "not paced: {took:?}");
            assert!(took < Duration::from_secs(1), "stalled: {took:?}");
        }
        let began = Instant::now();
        drop(output);
        let closing = began.elapsed();
        println!("closing took {closing:?}");
        assert!(closing < Duration::from_millis(500));
    }
}

//! A bounded queue between the network and the decoder.
//!
//! The Mac reads no input while it is stuck sending. Emptying the socket on its
//! own thread keeps the Mac free even when decoding is slow, and the age of the
//! oldest undecoded data says how far the picture is behind.

use std::collections::VecDeque;
use std::io::{self, Read};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread;
use std::time::{Duration, Instant};

use crate::hearing::Hearing;

const CHUNK: usize = 64 * 1024;
/// Keep queue metadata bounded even if each read returns only a few bytes.
const MAX_CHUNKS: usize = 16_384;

pub struct Flow {
    state: Mutex<State>,
    changed: Condvar,
    hearing: Arc<Hearing>,
}

struct State {
    chunks: VecDeque<(Instant, Vec<u8>)>,
    bytes: usize,
    /// All that has come, also what was thrown away.
    received: u64,
    limit: usize,
    /// When the chunk now being decoded arrived.
    decoding: Option<Instant>,
    /// How the stream ended, once it has. The reader takes the error.
    ended: Option<io::Result<()>>,
    abandoned: bool,
    /// Nobody wants what arrives any more, only how it ends.
    ending: bool,
    /// The source came to its end, without an error.
    in_order: bool,
}

impl Flow {
    /// Read `source` on a new thread. The result yields the same bytes.
    pub fn start(mut source: impl Read + Send + 'static, limit: usize) -> (Arc<Self>, Drained) {
        let flow = Arc::new(Self {
            state: Mutex::new(State {
                chunks: VecDeque::new(),
                bytes: 0,
                received: 0,
                limit,
                decoding: None,
                ended: None,
                abandoned: false,
                ending: false,
                in_order: false,
            }),
            changed: Condvar::new(),
            hearing: Arc::new(Hearing::default()),
        });
        let filling = Arc::clone(&flow);
        thread::spawn(move || {
            let ended = filling.fill(&mut source);
            filling.lock().ended = Some(ended);
            filling.changed.notify_all();
        });
        let drained = Drained {
            flow: Arc::clone(&flow),
            chunk: Vec::new(),
            at: 0,
            blocked: Duration::ZERO,
        };
        (flow, drained)
    }

    /// When the Mac last sent anything. UDP packets touch it too.
    pub fn hearing(&self) -> Arc<Hearing> {
        Arc::clone(&self.hearing)
    }

    /// Whether data the Mac sent is still waiting, or being decoded.
    pub fn waiting(&self) -> bool {
        let state = self.lock();
        state.bytes > 0 || state.decoding.is_some()
    }

    /// Whether the stream has ended, one way or the other.
    pub fn ended(&self) -> bool {
        self.lock().ended.is_some()
    }

    /// Whether the Mac closed the connection, rather than losing it. This holds
    /// even if [`Self::end`] threw the rest of a message away before that.
    pub fn closed_in_order(&self) -> bool {
        self.lock().in_order
    }

    /// Hold at most about this much undecoded data. A small limit makes the
    /// Mac wait for the decoder.
    pub fn set_limit(&self, limit: usize) {
        self.lock().limit = limit;
        self.changed.notify_all();
    }

    /// Forget what waits, and whatever still comes. The reader goes on to the end
    /// at once, which can otherwise take a minute.
    pub fn end(&self) {
        let mut state = self.lock();
        state.ending = true;
        state.chunks.clear();
        state.bytes = 0;
        self.changed.notify_all();
    }

    /// How many bytes are still to be decoded.
    pub fn depth(&self) -> usize {
        self.lock().bytes
    }

    /// How many bytes have come in all.
    pub fn received(&self) -> u64 {
        self.lock().received
    }

    /// How long the oldest undecoded data has been waiting.
    pub fn lag(&self) -> Duration {
        let state = self.lock();
        let oldest = state
            .decoding
            .or_else(|| state.chunks.front().map(|(arrived, _)| *arrived));
        oldest.map_or(Duration::ZERO, |arrived| arrived.elapsed())
    }

    fn fill(&self, source: &mut impl Read) -> io::Result<()> {
        let mut chunk = vec![0; CHUNK];
        loop {
            let mut state = self.lock();
            while (state.bytes >= state.limit || state.chunks.len() >= MAX_CHUNKS)
                && !state.abandoned
                && !state.ending
            {
                state = self.wait(state);
            }
            if state.abandoned {
                return Ok(());
            }
            let state_ending = state.ending;
            drop(state);

            let len = source.read(&mut chunk)?;
            if len == 0 {
                self.lock().in_order = true;
                return Ok(());
            }
            self.hearing.touch();
            self.lock().received += len as u64;
            if state_ending {
                continue;
            }
            // Small records must not each retain 64 KiB against a queue
            // budget that only counts their payload.
            let data = chunk[..len].to_vec();
            let mut state = self.lock();
            if state.ending {
                continue;
            }
            state.bytes += len;
            state.chunks.push_back((Instant::now(), data));
            self.changed.notify_all();
        }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().expect("no holder panics")
    }

    fn wait<'a>(&self, state: MutexGuard<'a, State>) -> MutexGuard<'a, State> {
        self.changed.wait(state).expect("no holder panics")
    }
}

pub struct Drained {
    flow: Arc<Flow>,
    chunk: Vec<u8>,
    at: usize,
    /// How long reads have waited for the network in all.
    pub blocked: Duration,
}

impl Drained {
    /// Wait for the next byte, or the end. This does not count as `blocked`.
    pub fn wait(&self) {
        if self.at < self.chunk.len() {
            return;
        }
        let mut state = self.flow.lock();
        // Everything taken so far has been decoded.
        state.decoding = None;
        while state.chunks.is_empty() && state.ended.is_none() {
            state = self.flow.wait(state);
        }
    }

    /// Whether the stream ended cleanly between two messages: nothing is left
    /// to read, and the source reached its end without an error.
    pub fn at_clean_end(&self) -> bool {
        if self.at < self.chunk.len() {
            return false;
        }
        let state = self.flow.lock();
        state.chunks.is_empty() && state.in_order
    }

    /// How long the next undecoded byte has been here, or zero without one.
    pub fn waiting(&self) -> Duration {
        let state = self.flow.lock();
        let arrived = if self.at < self.chunk.len() {
            state.decoding
        } else {
            state.chunks.front().map(|(arrived, _)| *arrived)
        };
        arrived.map_or(Duration::ZERO, |arrived| arrived.elapsed())
    }
}

impl Read for Drained {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if out.is_empty() {
            return Ok(0);
        }
        if self.at == self.chunk.len() {
            let mut state = self.flow.lock();
            // Everything taken so far has been decoded.
            state.decoding = None;
            loop {
                if let Some((arrived, chunk)) = state.chunks.pop_front() {
                    state.bytes -= chunk.len();
                    state.decoding = Some(arrived);
                    (self.chunk, self.at) = (chunk, 0);
                    self.flow.changed.notify_all();
                    break;
                }
                if let Some(ended) = &mut state.ended {
                    return std::mem::replace(ended, Ok(())).map(|()| 0);
                }
                let began = Instant::now();
                state = self.flow.wait(state);
                self.blocked += began.elapsed();
            }
        }
        let count = out.len().min(self.chunk.len() - self.at);
        out[..count].copy_from_slice(&self.chunk[self.at..self.at + count]);
        self.at += count;
        Ok(count)
    }
}

impl Drop for Drained {
    fn drop(&mut self) {
        self.flow.lock().abandoned = true;
        self.flow.changed.notify_all();
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;

    use super::*;

    #[test]
    fn tiny_reads_do_not_retain_a_full_network_buffer() {
        let (sender, receiver) = mpsc::channel();
        let (_, mut drained) = Flow::start(Source(receiver, None), CHUNK);
        assert_eq!(drained.read(&mut []).unwrap(), 0);
        sender.send(vec![7; 16]).unwrap();
        drained.read_exact(&mut [0; 16]).unwrap();
        assert_eq!(drained.chunk.capacity(), 16);
    }

    #[test]
    fn at_the_end_nothing_that_waits_is_read() {
        let (sender, source) = mpsc::channel();
        let (flow, mut drained) = Flow::start(Source(source, None), usize::MAX);
        sender.send(vec![1; 10]).unwrap();
        drained.wait();
        flow.end();
        sender.send(vec![2; 10]).unwrap();
        drop(sender);
        assert_eq!(drained.read(&mut [0; 10]).unwrap(), 0);
    }

    /// Leaving throws away what waits, and so the rest of a message that is half
    /// read. The Mac still closed the connection in order.
    #[test]
    fn half_a_message_does_not_hide_that_the_mac_closed_in_order() {
        for (ending, in_order) in [(None, true), (Some(io::Error::other("cut")), false)] {
            let (sender, source) = mpsc::channel();
            let (flow, mut drained) = Flow::start(Source(source, ending), usize::MAX);
            sender.send(vec![1; 10]).unwrap();
            drained.read_exact(&mut [0; 4]).unwrap();
            flow.end();
            sender.send(vec![2; 10]).unwrap();
            assert!(!flow.closed_in_order(), "it goes on");
            drop(sender);
            assert!(drained.read_exact(&mut [0; 16]).is_err());
            assert!(!drained.at_clean_end() || in_order);
            assert_eq!(flow.closed_in_order(), in_order);
        }
    }

    /// Yields one chunk per message, then the given ending.
    struct Source(mpsc::Receiver<Vec<u8>>, Option<io::Error>);

    impl Read for Source {
        fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
            match self.0.recv() {
                Ok(chunk) => {
                    out[..chunk.len()].copy_from_slice(&chunk);
                    Ok(chunk.len())
                }
                Err(_) => self.1.take().map_or(Ok(0), Err),
            }
        }
    }

    #[test]
    fn bytes_and_then_the_error_come_through_in_order() {
        let (sender, receiver) = mpsc::channel();
        for chunk in [&b"one"[..], b"two", b"three"] {
            sender.send(chunk.to_vec()).unwrap();
        }
        drop(sender);
        let error = io::Error::other("cut");
        let (_, mut drained) = Flow::start(Source(receiver, Some(error)), 1);
        let mut out = Vec::new();
        let error = drained.read_to_end(&mut out).unwrap_err();
        assert_eq!(
            (&out[..], error.to_string().as_str()),
            (&b"onetwothree"[..], "cut")
        );
    }

    #[test]
    fn a_small_limit_holds_the_source_back_and_a_large_one_does_not() {
        let (sender, receiver) = mpsc::channel();
        for _ in 0..10 {
            sender.send(vec![0; 100]).unwrap();
        }
        let (flow, mut drained) = Flow::start(Source(receiver, None), 1);
        let holds = |bytes| {
            let deadline = Instant::now() + Duration::from_secs(10);
            while flow.lock().bytes < bytes && Instant::now() < deadline {
                thread::sleep(Duration::from_millis(1));
            }
            // Time for more to come, if it did.
            thread::sleep(Duration::from_millis(100));
            assert_eq!(flow.lock().bytes, bytes);
        };
        holds(100);
        assert!(flow.lag() >= Duration::from_millis(50));

        flow.set_limit(10_000);
        holds(1000);

        // Both a chunk begun and one untouched count, but not one used up.
        assert!(drained.waiting() >= Duration::from_millis(150));
        drained.read_exact(&mut [0; 950]).unwrap();
        assert!(drained.waiting() >= Duration::from_millis(50));
        drained.read_exact(&mut [0; 50]).unwrap();
        assert_eq!(drained.waiting(), Duration::ZERO);

        drop(sender);
        drained.read_to_end(&mut Vec::new()).unwrap();
        assert_eq!(flow.lag(), Duration::ZERO);
    }
}

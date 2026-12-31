//! Asks Windows' own DNS-SD, so that no socket of this program listens.
//!
//! Windows gets a number as each query's context, never a pointer, so a callback
//! that comes late or twice finds nothing under its number and only frees what it
//! was given. The memory that Windows does point into (the name, the request and
//! the cancel handle) is freed only after a query's last callback has come, and
//! is otherwise left in place.

use std::collections::HashMap;
use std::ffi::c_void;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::ptr::NonNull;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::SyncSender;
use std::sync::{Arc, LazyLock, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{
    DNS_REQUEST_PENDING, ERROR_ACCESS_DENIED, ERROR_CANCELLED, ERROR_SUCCESS,
};
use windows::Win32::NetworkManagement::Dns::{
    DNS_PTR_DATAW, DNS_QUERY_REQUEST_VERSION1, DNS_RECORDW, DNS_SERVICE_BROWSE_REQUEST,
    DNS_SERVICE_BROWSE_REQUEST_0, DNS_SERVICE_CANCEL, DNS_SERVICE_INSTANCE,
    DNS_SERVICE_RESOLVE_REQUEST, DNS_TYPE_PTR, DnsFree, DnsFreeRecordList, DnsServiceBrowse,
    DnsServiceBrowseCancel, DnsServiceFreeInstance, DnsServiceResolve, DnsServiceResolveCancel,
};
use windows::core::{PCWSTR, PWSTR};

use super::{Answer, Event, Provider, SERVICE, Trouble};

/// Kept after the last callback, in case Windows is not quite done with it.
const LINGER: Duration = Duration::from_secs(2);
/// How long the last callback may take after a cancel.
const GIVE_UP: Duration = Duration::from_secs(30);
/// Bounds on what is read of one callback.
const MAX_RECORDS: usize = 512;
const MAX_WIDE: usize = 512;

/// Where the callbacks of each running query report to, by its number.
static SINKS: LazyLock<Mutex<HashMap<usize, Sink>>> = LazyLock::new(Mutex::default);
static NUMBERS: AtomicUsize = AtomicUsize::new(1);

struct Sink {
    events: SyncSender<Event>,
    /// Zero for a search.
    question: u64,
    ended: Arc<AtomicBool>,
}

fn sinks() -> MutexGuard<'static, HashMap<usize, Sink>> {
    SINKS.lock().unwrap_or_else(PoisonError::into_inner)
}

/// What Windows points into while a query runs.
struct Held {
    name: Vec<u16>,
    request: Request,
    cancel: DNS_SERVICE_CANCEL,
}

enum Request {
    Browse(DNS_SERVICE_BROWSE_REQUEST),
    Resolve(DNS_SERVICE_RESOLVE_REQUEST),
}

/// One search or question. Dropping it leaves its memory in place, and only
/// `release` frees it.
pub(super) struct Query {
    held: NonNull<Held>,
    number: usize,
    /// Its last callback has come, or it never started.
    ended: Arc<AtomicBool>,
}

impl Query {
    fn new(name: &str, request: Request, events: &SyncSender<Event>, question: u64) -> Self {
        let number = NUMBERS.fetch_add(1, Ordering::Relaxed);
        let ended = Arc::new(AtomicBool::new(false));
        let sink = Sink {
            events: events.clone(),
            question,
            ended: Arc::clone(&ended),
        };
        sinks().insert(number, sink);
        let held = Box::new(Held {
            name: name.encode_utf16().chain([0]).collect(),
            request,
            cancel: DNS_SERVICE_CANCEL::default(),
        });
        Self {
            held: NonNull::from(Box::leak(held)),
            number,
            ended,
        }
    }

    fn release(self) {
        sinks().remove(&self.number);
        // SAFETY: `held` came from a box, and `self` was its only owner here.
        // Windows is done with it, as the query never started or had its last
        // callback a while ago.
        drop(unsafe { Box::from_raw(self.held.as_ptr()) });
    }
}

pub(super) struct Bonjour {
    events: SyncSender<Event>,
    /// Ended or cancelled, and not freed yet.
    retired: Vec<(Query, Instant)>,
    abandoned: usize,
}

impl Bonjour {
    pub(super) fn new(events: SyncSender<Event>) -> Self {
        Self {
            events,
            retired: Vec::new(),
            abandoned: 0,
        }
    }
}

impl Provider for Bonjour {
    type Query = Query;

    fn browse(&mut self) -> Result<Query, Trouble> {
        let request = Request::Browse(DNS_SERVICE_BROWSE_REQUEST {
            Version: DNS_QUERY_REQUEST_VERSION1.0,
            // All of them.
            InterfaceIndex: 0,
            QueryName: PCWSTR::null(),
            Anonymous: DNS_SERVICE_BROWSE_REQUEST_0 {
                pBrowseCallback: Some(browsed),
            },
            pQueryContext: std::ptr::null_mut(),
        });
        let query = Query::new(SERVICE, request, &self.events, 0);
        let held = query.held.as_ptr();
        // SAFETY: `held` is alive, and nothing else refers to it before the call.
        // The name, the request and the cancel handle stay where they are until
        // `release`. The context is a number that is never read through.
        let status = unsafe {
            let name = PCWSTR((*held).name.as_ptr());
            let Request::Browse(request) = &mut (*held).request else {
                unreachable!("made as a search above");
            };
            request.QueryName = name;
            request.pQueryContext = query.number as *mut c_void;
            DnsServiceBrowse(request, &raw mut (*held).cancel)
        };
        if status == DNS_REQUEST_PENDING {
            return Ok(query);
        }
        log::warn!("Nearby: the search did not start, status {status}");
        query.ended.store(true, Ordering::Release);
        self.end(query);
        Err(trouble(status as u32))
    }

    fn resolve(&mut self, name: &str, number: u64) -> Option<Query> {
        if name.contains('\0') {
            return None;
        }
        let request = Request::Resolve(DNS_SERVICE_RESOLVE_REQUEST {
            Version: DNS_QUERY_REQUEST_VERSION1.0,
            InterfaceIndex: 0, // All of them.
            QueryName: PWSTR::null(),
            pResolveCompletionCallback: Some(resolved),
            pQueryContext: std::ptr::null_mut(),
        });
        let query = Query::new(name, request, &self.events, number);
        let held = query.held.as_ptr();
        // SAFETY: As in `browse`.
        let status = unsafe {
            let name = PWSTR((*held).name.as_mut_ptr());
            let Request::Resolve(request) = &mut (*held).request else {
                unreachable!("made as a question above");
            };
            request.QueryName = name;
            request.pQueryContext = query.number as *mut c_void;
            DnsServiceResolve(request, &raw mut (*held).cancel)
        };
        if status == DNS_REQUEST_PENDING {
            return Some(query);
        }
        log::debug!("Nearby: a question did not start, status {status}");
        query.ended.store(true, Ordering::Release);
        self.end(query);
        None
    }

    fn end(&mut self, query: Query) {
        // One that was answered must not be cancelled.
        if !query.ended.load(Ordering::Acquire) {
            let held = query.held.as_ptr();
            // SAFETY: The query started, has not had its last callback, and is
            // cancelled only here, which takes it. No lock is held, as Windows
            // may call back on this thread before it returns.
            let status = unsafe {
                let cancel = &raw const (*held).cancel;
                match (*held).request {
                    Request::Browse(_) => DnsServiceBrowseCancel(cancel),
                    Request::Resolve(_) => DnsServiceResolveCancel(cancel),
                }
            };
            if status != ERROR_SUCCESS.0 as i32 {
                log::warn!("Nearby: cancelling failed, status {status}");
            }
        }
        self.retired.push((query, Instant::now()));
    }

    fn sweep(&mut self) {
        let now = Instant::now();
        let mut at = 0;
        while at < self.retired.len() {
            let (query, since) = &self.retired[at];
            let ended = query.ended.load(Ordering::Acquire);
            let age = now.duration_since(*since);
            if ended && age >= LINGER {
                self.retired.swap_remove(at).0.release();
            } else if !ended && age >= GIVE_UP {
                // Its memory stays, as Windows may still use it.
                sinks().remove(&self.retired.swap_remove(at).0.number);
                self.abandoned += 1;
                log::warn!("Nearby: {} queries never ended", self.abandoned);
            } else {
                at += 1;
            }
        }
    }

    fn finish(mut self) -> usize {
        while !self.retired.is_empty() {
            thread::sleep(Duration::from_millis(100));
            self.sweep();
        }
        self.abandoned
    }
}

fn trouble(status: u32) -> Trouble {
    if status == ERROR_ACCESS_DENIED.0 {
        Trouble::Denied
    } else {
        Trouble::Failed
    }
}

/// The records of one callback, which are this program's to free.
struct Records(*const DNS_RECORDW);

impl Drop for Records {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: Windows gave this list to the callback to free, once.
            unsafe { DnsFree(Some(self.0.cast()), DnsFreeRecordList) };
        }
    }
}

/// The answer of one callback, which is this program's to free.
struct Instance(*const DNS_SERVICE_INSTANCE);

impl Drop for Instance {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: Windows gave this to the callback to free, once.
            unsafe { DnsServiceFreeInstance(self.0) };
        }
    }
}

unsafe extern "system" fn browsed(
    status: u32,
    context: *const c_void,
    records: *const DNS_RECORDW,
) {
    let records = Records(records);
    // A panic must not reach Windows.
    let _ = catch_unwind(AssertUnwindSafe(|| {
        let number = context as usize;
        let event = if status == ERROR_SUCCESS.0 {
            // SAFETY: The list is Windows' until `records` is dropped, after this.
            Some(Event::Seen(unsafe { services(records.0) }))
        } else if status == ERROR_CANCELLED.0 {
            None
        } else {
            log::warn!("Nearby: the search failed, status {status}");
            Some(Event::Broke(trouble(status)))
        };
        let sinks = sinks();
        let Some(sink) = sinks.get(&number) else {
            return;
        };
        match event {
            // A full queue loses what was heard, rather than holding up Windows.
            Some(event) => drop(sink.events.try_send(event)),
            None => sink.ended.store(true, Ordering::Release),
        }
    }));
}

unsafe extern "system" fn resolved(
    status: u32,
    context: *const c_void,
    instance: *const DNS_SERVICE_INSTANCE,
) {
    let instance = Instance(instance);
    let _ = catch_unwind(AssertUnwindSafe(|| {
        // The first callback is taken as the answer, and its last one.
        let Some(sink) = sinks().remove(&(context as usize)) else {
            return;
        };
        sink.ended.store(true, Ordering::Release);
        // SAFETY: A non-null instance is valid until `instance` is dropped, and
        // its host name is null or ends with a zero.
        let answer = unsafe {
            instance
                .0
                .as_ref()
                .filter(|_| status == ERROR_SUCCESS.0)
                .and_then(|found| {
                    Some(Answer {
                        host: text(found.pszHostName.0)?,
                        port: found.wPort,
                        interface: found.dwInterfaceIndex,
                    })
                })
        };
        let _ = sink.events.try_send(Event::Answered(sink.question, answer));
    }));
}

/// The services that a list of records points to, with their times to live.
///
/// # Safety
///
/// `record` is null or the start of a record list from Windows.
unsafe fn services(mut record: *const DNS_RECORDW) -> Vec<(String, u32)> {
    let mut found = Vec::new();
    for _ in 0..MAX_RECORDS {
        // SAFETY: It is null or a record of the list.
        let Some(here) = (unsafe { record.as_ref() }) else {
            break;
        };
        if here.wType == DNS_TYPE_PTR.0
            && usize::from(here.wDataLength) >= size_of::<DNS_PTR_DATAW>()
        {
            // SAFETY: The type and length say that the data is a `PTR`, whose
            // name is null or ends with a zero.
            if let Some(name) = unsafe { text(here.Data.PTR.pNameHost.0) } {
                found.push((name, here.dwTtl));
            }
        }
        record = here.pNext;
    }
    found
}

/// A string from Windows, unless it is too long or is not text.
///
/// # Safety
///
/// `start` is null, or points to a string that ends with a zero.
unsafe fn text(start: *const u16) -> Option<String> {
    if start.is_null() {
        return None;
    }
    // SAFETY: Nothing after the zero is read.
    let length = (0..=MAX_WIDE).find(|&at| unsafe { *start.add(at) } == 0)?;
    // SAFETY: These are the units before the zero.
    String::from_utf16(unsafe { std::slice::from_raw_parts(start, length) }).ok()
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;

    use super::super::{Browse, work};
    use super::*;

    /// A record that points to `name`, which must outlive it.
    fn pointer(name: &mut [u16], life: u32) -> DNS_RECORDW {
        let mut record = DNS_RECORDW {
            wType: DNS_TYPE_PTR.0,
            wDataLength: size_of::<DNS_PTR_DATAW>() as u16,
            dwTtl: life,
            ..DNS_RECORDW::default()
        };
        record.Data.PTR = DNS_PTR_DATAW {
            pNameHost: PWSTR(name.as_mut_ptr()),
        };
        record
    }

    fn read(records: &mut [DNS_RECORDW]) -> Vec<(String, u32)> {
        let base = records.as_mut_ptr();
        for at in 1..records.len() {
            records[at - 1].pNext = base.wrapping_add(at);
        }
        // SAFETY: The list is the slice, and every name in it ends with a zero or
        // is longer than what is read.
        unsafe { services(records.as_ptr()) }
    }

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain([0]).collect()
    }

    #[test]
    fn only_whole_pointer_records_with_a_name_are_read() {
        let mut good = wide("Studio._rfb._tcp.local");
        let mut endless = vec![u16::from(b'a'); MAX_WIDE + 1];
        let mut unpaired = vec![0xd800, 0];
        let mut other = pointer(&mut good, 1);
        other.wType = DNS_TYPE_PTR.0 + 1;
        let mut short = pointer(&mut good, 2);
        short.wDataLength -= 1;
        let mut nameless = pointer(&mut good, 3);
        nameless.Data.PTR = DNS_PTR_DATAW {
            pNameHost: PWSTR::null(),
        };
        let mut records = [
            other,
            short,
            nameless,
            pointer(&mut endless, 4),
            pointer(&mut unpaired, 5),
            pointer(&mut good, 120),
        ];
        assert_eq!(
            read(&mut records),
            [("Studio._rfb._tcp.local".to_owned(), 120)]
        );
    }

    #[test]
    fn a_long_record_list_is_cut_off() {
        let mut name = wide("Studio._rfb._tcp.local");
        let mut records = vec![pointer(&mut name, 120); MAX_RECORDS + 3];
        assert_eq!(read(&mut records).len(), MAX_RECORDS);
    }

    /// It sends a query on the network, but nothing here looks at what answers.
    #[test]
    fn a_search_starts_and_stops_and_frees_everything() {
        let searches: Vec<_> = (0..3)
            .map(|round| {
                let (wake, events) = mpsc::sync_channel(super::super::QUEUE);
                let (out, found) = async_channel::bounded(1);
                let stop = Arc::new(AtomicBool::new(false));
                let (stopped, sender) = (Arc::clone(&stop), wake.clone());
                let thread =
                    thread::spawn(move || work(Bonjour::new(sender), &events, &stopped, &out));
                thread::sleep(Duration::from_millis(round * 150));
                stop.store(true, Ordering::Release);
                let _ = wake.try_send(Event::Wake);
                (thread, found)
            })
            .collect();
        let until = Instant::now() + Duration::from_secs(20);
        for (thread, _found) in searches {
            while !thread.is_finished() {
                assert!(Instant::now() < until, "a search did not stop");
                thread::sleep(Duration::from_millis(50));
            }
            assert_eq!(thread.join().unwrap(), 0, "queries that never ended");
        }
    }

    #[test]
    fn dropping_a_search_does_not_wait() {
        let (search, found) = Browse::start();
        let started = Instant::now();
        drop(search);
        assert!(started.elapsed() < Duration::from_millis(500));
        // The thread lets go of the other end when it is done.
        let until = Instant::now() + Duration::from_secs(20);
        while !found.is_closed() {
            assert!(Instant::now() < until, "the search did not stop");
            thread::sleep(Duration::from_millis(50));
            let _ = found.try_recv();
        }
    }
}

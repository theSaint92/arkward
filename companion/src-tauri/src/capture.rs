//! Reads nineveh's stream passively, by capturing loopback packets with Npcap.
//!
//! nineveh (LOA Logs' capture process) accepts only one IPC client, LOA Logs itself, so Arkward
//! never connects to it. Instead a background thread captures, on Npcap's loopback adapter, the
//! packets nineveh sends to LOA Logs, rebuilds the stream ([`arkward_core::tap`]) and feeds the
//! login collector. Capturing is receive-only: nothing is sent, and neither nineveh nor LOA Logs
//! can notice it.
//!
//! Npcap is loaded at runtime from its install folder, so the app starts without it and can tell
//! the user to install it. Whether LOA Logs is connected to nineveh is read from Windows' table
//! of TCP connections, also without connecting to anything.

use std::time::{Duration, Instant};

use arkward_core::ipc::ServerMessage;
use arkward_core::session::{LoginCollector, LoginSnapshot};
use arkward_core::tap::{parse_frame, Tap};

/// How long to wait before trying again after Npcap couldn't be opened.
const RETRY_DELAY: Duration = Duration::from_secs(10);
/// Read timeout: how often the loop wakes up without packets.
const READ_TIMEOUT_MS: i32 = 250;
/// How often to look at the TCP table.
const STATE_INTERVAL: Duration = Duration::from_secs(2);
/// The game counts as running while nineveh forwarded a game packet this recently.
const GAME_IDLE: Duration = Duration::from_secs(120);
/// How often to log capture counters (only when they changed).
const DIAG_INTERVAL: Duration = Duration::from_secs(60);

/// What the capture loop has seen, for the log.
#[derive(Default, Clone, PartialEq, Eq)]
struct Counters {
    captured: u64,
    segments: u64,
    frames: u64,
    game_packets: u64,
    logins: u64,
}

/// Whether nineveh and LOA Logs are running, from the TCP table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(clippy::enum_variant_names)]
pub enum Nineveh {
    /// Nothing listens on the port: LOA Logs isn't running.
    NotRunning,
    /// nineveh listens, but LOA Logs isn't connected (yet).
    Starting,
    /// LOA Logs is connected to nineveh: packet copies flow, and we capture them.
    LoaLogsConnected,
}

#[derive(Debug)]
pub enum Event {
    /// Npcap isn't installed.
    NpcapMissing,
    /// Npcap is there but capturing doesn't work; the text says why and what to do.
    CaptureFailed(String),
    /// Capturing works.
    Capturing,
    Nineveh(Nineveh),
    GameActive(bool),
    /// A character login's achievement list arrived.
    Login(Box<LoginSnapshot>),
    /// A line for the log file only: what the capture saw, to diagnose a missed login.
    Diag(String),
}

/// Starts the capture thread. `on_event` is called from that thread.
pub fn spawn(port: u16, on_event: impl Fn(Event) + Send + 'static) {
    std::thread::Builder::new()
        .name("capture".into())
        .spawn(move || run(port, &on_event))
        .expect("failed to start the capture thread");
}

fn run(port: u16, on_event: &dyn Fn(Event)) {
    loop {
        match npcap::Capture::open_loopback(port, READ_TIMEOUT_MS) {
            Err(npcap::OpenError::Missing) => on_event(Event::NpcapMissing),
            Err(npcap::OpenError::Failed(reason)) => on_event(Event::CaptureFailed(reason)),
            Ok(capture) => {
                on_event(Event::Diag(format!(
                    "capturing on the loopback adapter, link type {}",
                    capture.link_type()
                )));
                on_event(Event::Capturing);
                let reason = capture_loop(capture, port, on_event);
                on_event(Event::CaptureFailed(reason));
            }
        }
        std::thread::sleep(RETRY_DELAY);
    }
}

/// Where captured frames come from: Npcap, or a capture file in tests.
trait PacketSource {
    fn link_type(&self) -> u32;
    /// The next frame, `Ok(None)` after the read timeout, `Err` when capturing stopped.
    fn next(&mut self) -> Result<Option<&[u8]>, String>;
    /// Packets the capture driver received and dropped (buffer full), if it can tell.
    fn drops(&self) -> Option<(u32, u32)> {
        None
    }
}

impl PacketSource for npcap::Capture {
    fn link_type(&self) -> u32 {
        npcap::Capture::link_type(self)
    }
    fn next(&mut self) -> Result<Option<&[u8]>, String> {
        npcap::Capture::next(self)
    }
    fn drops(&self) -> Option<(u32, u32)> {
        npcap::Capture::stats(self)
    }
}

/// Runs until capturing fails; returns why.
fn capture_loop(mut capture: impl PacketSource, port: u16, on_event: &dyn Fn(Event)) -> String {
    let started = Instant::now();
    let now_ms = || started.elapsed().as_millis() as u64;
    let link_type = capture.link_type();
    let mut tap = Tap::new(port);
    let mut collector = LoginCollector::new();
    let mut frames = Vec::new();
    let mut nineveh = None;
    let mut last_state_check: Option<Instant> = None;
    let mut last_game_packet: Option<Instant> = None;
    let mut game_active = false;
    let mut count = Counters::default();
    let mut logged = Counters::default();
    let mut last_diag = Instant::now();
    let mut was_synced = false;

    loop {
        match capture.next() {
            Ok(Some(data)) => {
                count.captured += 1;
                if let Some(seg) = parse_frame(link_type, data) {
                    count.segments += 1;
                    tap.push(&seg, &mut frames);
                }
                for payload in frames.drain(..) {
                    count.frames += 1;
                    if ServerMessage::of(&payload) == Some(ServerMessage::PacketReceived) {
                        count.game_packets += 1;
                        last_game_packet = Some(Instant::now());
                    }
                    if let Some(s) = collector.push(now_ms(), &payload) {
                        count.logins += 1;
                        on_event(Event::Login(Box::new(s)));
                    }
                }
                if tap.synced() != was_synced {
                    was_synced = tap.synced();
                    on_event(Event::Diag(
                        if was_synced {
                            "stream: in sync"
                        } else {
                            "stream: lost sync"
                        }
                        .into(),
                    ));
                }
            }
            Ok(None) => {}
            Err(e) => return e,
        }

        if last_state_check.is_none_or(|t| t.elapsed() >= STATE_INTERVAL) {
            last_state_check = Some(Instant::now());
            if let Some(s) = collector.poll(now_ms()) {
                count.logins += 1;
                on_event(Event::Login(Box::new(s)));
            }
            let now = tcp_table::nineveh_state(port).unwrap_or(if tap.synced() {
                Nineveh::LoaLogsConnected
            } else {
                Nineveh::NotRunning
            });
            if nineveh != Some(now) {
                nineveh = Some(now);
                on_event(Event::Diag(format!("nineveh: {now:?}")));
                on_event(Event::Nineveh(now));
            }
            let active = now == Nineveh::LoaLogsConnected
                && last_game_packet.is_some_and(|t| t.elapsed() < GAME_IDLE);
            if active != game_active {
                game_active = active;
                on_event(Event::GameActive(active));
            }
        }

        if last_diag.elapsed() >= DIAG_INTERVAL && count != logged {
            last_diag = Instant::now();
            logged = count.clone();
            let drops = capture.drops().map_or(String::new(), |(r, d)| {
                format!(", driver received {r} dropped {d}")
            });
            on_event(Event::Diag(format!(
                "captured {} packets, {} TCP segments, {} nineveh messages ({} game packets), \
                 {} logins, {} resyncs, in sync: {}{drops}",
                count.captured,
                count.segments,
                count.frames,
                count.game_packets,
                count.logins,
                tap.resyncs(),
                tap.synced(),
            )));
        }
    }
}

/// Minimal runtime binding to Npcap's `wpcap.dll` (libpcap API).
mod npcap {
    use std::ffi::{c_char, c_int, c_long, c_void, CStr, CString};
    use std::ptr;

    use libloading::Library;

    const ERRBUF_SIZE: usize = 256;
    const PCAP_ERROR_PERM_DENIED: c_int = -8;
    const NETMASK_UNKNOWN: u32 = 0xffff_ffff;

    #[repr(C)]
    struct PcapIf {
        next: *mut PcapIf,
        name: *const c_char,
        description: *const c_char,
        addresses: *mut c_void,
        flags: u32,
    }

    #[repr(C)]
    struct BpfProgram {
        bf_len: u32,
        bf_insns: *mut c_void,
    }

    #[repr(C)]
    #[derive(Default)]
    struct PcapStat {
        ps_recv: u32,
        ps_drop: u32,
        ps_ifdrop: u32,
    }

    #[repr(C)]
    struct PktHdr {
        ts_sec: c_long,
        ts_usec: c_long,
        caplen: u32,
        len: u32,
    }

    type Pcap = c_void;

    struct Api {
        findalldevs: unsafe extern "C" fn(*mut *mut PcapIf, *mut c_char) -> c_int,
        freealldevs: unsafe extern "C" fn(*mut PcapIf),
        create: unsafe extern "C" fn(*const c_char, *mut c_char) -> *mut Pcap,
        set_snaplen: unsafe extern "C" fn(*mut Pcap, c_int) -> c_int,
        set_timeout: unsafe extern "C" fn(*mut Pcap, c_int) -> c_int,
        set_buffer_size: unsafe extern "C" fn(*mut Pcap, c_int) -> c_int,
        set_immediate_mode: unsafe extern "C" fn(*mut Pcap, c_int) -> c_int,
        activate: unsafe extern "C" fn(*mut Pcap) -> c_int,
        geterr: unsafe extern "C" fn(*mut Pcap) -> *const c_char,
        compile:
            unsafe extern "C" fn(*mut Pcap, *mut BpfProgram, *const c_char, c_int, u32) -> c_int,
        setfilter: unsafe extern "C" fn(*mut Pcap, *mut BpfProgram) -> c_int,
        freecode: unsafe extern "C" fn(*mut BpfProgram),
        datalink: unsafe extern "C" fn(*mut Pcap) -> c_int,
        next_ex: unsafe extern "C" fn(*mut Pcap, *mut *mut PktHdr, *mut *const u8) -> c_int,
        close: unsafe extern "C" fn(*mut Pcap),
        stats: unsafe extern "C" fn(*mut Pcap, *mut PcapStat) -> c_int,
    }

    pub enum OpenError {
        Missing,
        Failed(String),
    }

    pub struct Capture {
        api: Api,
        handle: *mut Pcap,
        link_type: u32,
        // Keeps the DLL loaded while the function pointers are in use; dropped last.
        _lib: Library,
    }

    // The handle is only ever used from the capture thread that owns the Capture.
    unsafe impl Send for Capture {}

    #[cfg(windows)]
    fn load() -> Option<Library> {
        use libloading::os::windows::{Library as WinLibrary, LOAD_WITH_ALTERED_SEARCH_PATH};
        let root = std::env::var_os("SystemRoot")?;
        let path = std::path::Path::new(&root).join(r"System32\Npcap\wpcap.dll");
        // Loads Packet.dll from the same folder, not from wherever the app runs.
        let lib = unsafe { WinLibrary::load_with_flags(path, LOAD_WITH_ALTERED_SEARCH_PATH) };
        lib.ok().map(Into::into)
    }

    #[cfg(not(windows))]
    fn load() -> Option<Library> {
        unsafe { Library::new("libpcap.so.1") }.ok()
    }

    fn api(lib: &Library) -> Result<Api, libloading::Error> {
        unsafe {
            Ok(Api {
                findalldevs: *lib.get(b"pcap_findalldevs\0")?,
                freealldevs: *lib.get(b"pcap_freealldevs\0")?,
                create: *lib.get(b"pcap_create\0")?,
                set_snaplen: *lib.get(b"pcap_set_snaplen\0")?,
                set_timeout: *lib.get(b"pcap_set_timeout\0")?,
                set_buffer_size: *lib.get(b"pcap_set_buffer_size\0")?,
                set_immediate_mode: *lib.get(b"pcap_set_immediate_mode\0")?,
                activate: *lib.get(b"pcap_activate\0")?,
                geterr: *lib.get(b"pcap_geterr\0")?,
                compile: *lib.get(b"pcap_compile\0")?,
                setfilter: *lib.get(b"pcap_setfilter\0")?,
                freecode: *lib.get(b"pcap_freecode\0")?,
                datalink: *lib.get(b"pcap_datalink\0")?,
                next_ex: *lib.get(b"pcap_next_ex\0")?,
                close: *lib.get(b"pcap_close\0")?,
                stats: *lib.get(b"pcap_stats\0")?,
            })
        }
    }

    fn text(p: *const c_char) -> String {
        if p.is_null() {
            String::new()
        } else {
            unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned()
        }
    }

    /// Name of Npcap's loopback adapter, if Npcap was installed with loopback support.
    fn loopback_device(api: &Api) -> Result<Option<CString>, String> {
        let mut errbuf = [0 as c_char; ERRBUF_SIZE];
        let mut devs: *mut PcapIf = ptr::null_mut();
        if unsafe { (api.findalldevs)(&mut devs, errbuf.as_mut_ptr()) } != 0 {
            return Err(text(errbuf.as_ptr()));
        }
        let mut found = None;
        let mut d = devs;
        while !d.is_null() {
            let dev = unsafe { &*d };
            let name = text(dev.name);
            let loopback = name.to_ascii_lowercase().contains("npf_loopback")
                || (cfg!(not(windows)) && name == "lo");
            if loopback {
                found = CString::new(name).ok();
                break;
            }
            d = dev.next;
        }
        if !devs.is_null() {
            unsafe { (api.freealldevs)(devs) };
        }
        Ok(found)
    }

    impl Capture {
        /// Opens Npcap's loopback adapter, receiving only TCP packets of `port`.
        pub fn open_loopback(port: u16, timeout_ms: i32) -> Result<Self, OpenError> {
            let lib = load().ok_or(OpenError::Missing)?;
            let api = api(&lib).map_err(|e| {
                OpenError::Failed(format!(
                    "Npcap's wpcap.dll is missing functions ({e}). Reinstall Npcap."
                ))
            })?;
            let device = loopback_device(&api)
                .map_err(|e| OpenError::Failed(format!("Npcap couldn't list its adapters: {e}")))?
                .ok_or_else(|| {
                    OpenError::Failed(
                        "Npcap is installed without loopback support. Reinstall Npcap with \
                         \"Support loopback traffic\" ticked."
                            .into(),
                    )
                })?;

            let mut errbuf = [0 as c_char; ERRBUF_SIZE];
            let handle = unsafe { (api.create)(device.as_ptr(), errbuf.as_mut_ptr()) };
            if handle.is_null() {
                return Err(OpenError::Failed(format!(
                    "Npcap couldn't open the loopback adapter: {}",
                    text(errbuf.as_ptr())
                )));
            }
            let mut capture = Capture {
                api,
                handle,
                link_type: 0,
                _lib: lib,
            };
            // On error, dropping `capture` closes the handle.
            capture.link_type = capture.configure(port, timeout_ms)?;
            Ok(capture)
        }

        fn configure(&self, port: u16, timeout_ms: i32) -> Result<u32, OpenError> {
            let a = &self.api;
            let h = self.handle;
            unsafe {
                (a.set_snaplen)(h, 65_535);
                (a.set_timeout)(h, timeout_ms);
                (a.set_buffer_size)(h, 16 * 1024 * 1024);
                // Deliver packets as they arrive rather than in batches.
                (a.set_immediate_mode)(h, 1);
                let r = (a.activate)(h);
                if r == PCAP_ERROR_PERM_DENIED {
                    return Err(OpenError::Failed(
                        "Npcap only allows administrators to capture. Reinstall Npcap without \
                         \"Restrict Npcap driver's access to Administrators only\"."
                            .into(),
                    ));
                }
                if r < 0 {
                    return Err(OpenError::Failed(format!(
                        "Npcap couldn't start capturing: {}",
                        text((a.geterr)(h))
                    )));
                }
                let filter = CString::new(format!("tcp port {port}")).unwrap();
                let mut prog = BpfProgram {
                    bf_len: 0,
                    bf_insns: ptr::null_mut(),
                };
                if (a.compile)(h, &mut prog, filter.as_ptr(), 1, NETMASK_UNKNOWN) != 0 {
                    return Err(OpenError::Failed(format!(
                        "capture filter: {}",
                        text((a.geterr)(h))
                    )));
                }
                let set = (a.setfilter)(h, &mut prog);
                (a.freecode)(&mut prog);
                if set != 0 {
                    return Err(OpenError::Failed(format!(
                        "capture filter: {}",
                        text((a.geterr)(h))
                    )));
                }
                Ok((a.datalink)(h).max(0) as u32)
            }
        }

        pub fn link_type(&self) -> u32 {
            self.link_type
        }

        /// (received, dropped) packets, as the driver counts them.
        pub fn stats(&self) -> Option<(u32, u32)> {
            let mut st = PcapStat::default();
            let ok = unsafe { (self.api.stats)(self.handle, &mut st) } == 0;
            ok.then_some((st.ps_recv, st.ps_drop.saturating_add(st.ps_ifdrop)))
        }

        /// The next captured frame, `Ok(None)` after the read timeout. `Err` means capturing
        /// stopped (e.g. Npcap was uninstalled or its driver restarted).
        pub fn next(&mut self) -> Result<Option<&[u8]>, String> {
            let mut hdr: *mut PktHdr = ptr::null_mut();
            let mut data: *const u8 = ptr::null();
            match unsafe { (self.api.next_ex)(self.handle, &mut hdr, &mut data) } {
                1 if !hdr.is_null() && !data.is_null() => {
                    let len = unsafe { (*hdr).caplen } as usize;
                    // Valid until the next call; the borrow of self enforces that.
                    Ok(Some(unsafe { std::slice::from_raw_parts(data, len) }))
                }
                0 | 1 => Ok(None),
                _ => Err(format!(
                    "Capturing stopped: {}",
                    text(unsafe { (self.api.geterr)(self.handle) })
                )),
            }
        }
    }

    impl Drop for Capture {
        fn drop(&mut self) {
            unsafe { (self.api.close)(self.handle) };
        }
    }
}

/// Reads Windows' table of IPv4 TCP connections (like `netstat`), without connecting anywhere.
mod tcp_table {
    use super::Nineveh;

    #[cfg(windows)]
    pub fn nineveh_state(port: u16) -> Option<Nineveh> {
        #[link(name = "iphlpapi")]
        extern "system" {
            fn GetTcpTable(table: *mut u32, size: *mut u32, order: i32) -> u32;
        }
        const ERROR_INSUFFICIENT_BUFFER: u32 = 122;
        const LISTEN: u32 = 2;
        const ESTABLISHED: u32 = 5;

        // MIB_TCPTABLE: entry count, then rows of five u32s: state, local address, local port,
        // remote address, remote port (ports in network byte order, low 16 bits).
        let mut buf: Vec<u32> = vec![0; 1024];
        loop {
            let mut size = (buf.len() * 4) as u32;
            match unsafe { GetTcpTable(buf.as_mut_ptr(), &mut size, 0) } {
                0 => break,
                ERROR_INSUFFICIENT_BUFFER => buf.resize((size as usize).div_ceil(4) + 64, 0),
                _ => return None,
            }
        }
        let count = (buf[0] as usize).min((buf.len() - 1) / 5);
        let mut listening = false;
        let mut connected = false;
        for row in buf[1..1 + count * 5].as_chunks::<5>().0 {
            let local_port = (row[2] as u16).swap_bytes();
            if local_port != port {
                continue;
            }
            match row[0] {
                LISTEN => listening = true,
                ESTABLISHED => connected = true,
                _ => {}
            }
        }
        Some(if connected {
            Nineveh::LoaLogsConnected
        } else if listening {
            Nineveh::Starting
        } else {
            Nineveh::NotRunning
        })
    }

    #[cfg(not(windows))]
    pub fn nineveh_state(_port: u16) -> Option<Nineveh> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use arkward_core::pcapng::packets;

    struct FileSource {
        frames: Vec<(u32, Vec<u8>)>,
        at: usize,
        current: Vec<u8>,
    }

    impl PacketSource for FileSource {
        fn link_type(&self) -> u32 {
            self.frames.first().map_or(0, |f| f.0)
        }
        fn next(&mut self) -> Result<Option<&[u8]>, String> {
            let Some((_, f)) = self.frames.get(self.at) else {
                return Err("end of capture".into());
            };
            self.at += 1;
            self.current = f.clone();
            Ok(Some(&self.current))
        }
    }

    /// Feeds a real capture (ARKWARD_TEST_CAPTURE, kept outside the repo) through the loop the
    /// app runs, starting mid-stream as the app usually does.
    #[test]
    fn capture_loop_reads_login_from_real_capture() {
        let Ok(path) = std::env::var("ARKWARD_TEST_CAPTURE") else {
            eprintln!("skipped: ARKWARD_TEST_CAPTURE not set");
            return;
        };
        let bytes = std::fs::read(path).unwrap();
        let frames: Vec<(u32, Vec<u8>)> = packets(&bytes)
            .unwrap()
            .into_iter()
            .map(|p| (u32::from(p.link_type), p.data.to_vec()))
            .skip(50)
            .collect();
        let source = FileSource {
            frames,
            at: 0,
            current: Vec::new(),
        };
        let logins = std::cell::RefCell::new(Vec::new());
        let reason = capture_loop(source, 6971, &|e| {
            if let Event::Login(s) = e {
                logins.borrow_mut().push(s.completed.len());
            }
        });
        assert_eq!(reason, "end of capture");
        let logins = logins.into_inner();
        eprintln!("logins: {logins:?}");
        assert!(!logins.is_empty() && logins.iter().all(|&n| n > 0));
    }
}

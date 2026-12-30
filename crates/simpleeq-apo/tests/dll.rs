//! Drives the built DLL the way the Windows audio engine does, without installing it.
#![cfg(debug_assertions)] // the private test namespace exists only in debug builds

use simpleeq_apo::CLSID_SIMPLEEQ;
use simpleeq_apo::abi::*;
use simpleeq_core::biquad::FilterKind;
use simpleeq_core::bus::{AppPort, BUS_NAME, Bus, DONE_PREFIX, EVENT_PREFIX, Kind};
use simpleeq_core::model::{PluginEntry, PluginFormat, Settings};
use std::ffi::c_void;
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicU32, Ordering::*};
use std::sync::{Mutex, MutexGuard};
use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0};
use windows_sys::Win32::System::Com::CoTaskMemFree;
use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
use windows_sys::Win32::System::Memory::*;
use windows_sys::Win32::System::SystemInformation::GetTickCount;
use windows_sys::Win32::System::Threading::{OpenEventW, SetEvent, WaitForSingleObject};

const FRAMES: usize = 480;

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

/// Tests share one process, so one at a time.
static ONE: Mutex<()> = Mutex::new(());

/// Newest DLL next to this test, in the old (`deps/`) or new (`build/<crate>/<hash>/out/`)
/// layout of cargo's target folder.
fn built_dll() -> std::path::PathBuf {
    let exe = std::env::current_exe().unwrap();
    let mut found = Vec::new();
    for dir in exe.ancestors().skip(1).take(2) {
        found.push(dir.join("simpleeq_apo.dll"));
    }
    for hash in exe.ancestors().nth(3).and_then(|d| d.read_dir().ok()).into_iter().flatten().flatten() {
        found.push(hash.path().join("out").join("simpleeq_apo.dll"));
    }
    found
        .into_iter()
        .filter_map(|p| Some((p.metadata().ok()?.modified().ok()?, p)))
        .max()
        .expect("simpleeq_apo.dll is built together with this test")
        .1
}

struct Env {
    _one: MutexGuard<'static, ()>,
    get: unsafe extern "system" fn(*const GUID, *const GUID, *mut *mut c_void) -> HRESULT,
    unload: unsafe extern "system" fn() -> HRESULT,
    prefix: String,
}

impl Env {
    fn new() -> Self {
        let one = ONE.lock().unwrap_or_else(|e| e.into_inner());
        let id = std::process::id();
        let prefix = format!("Local\\SimpleEQTest{id}.");
        let dll = built_dll();
        unsafe {
            std::env::set_var("SIMPLEEQ_TEST_NAMESPACE", &prefix);
            let lib = LoadLibraryW(wide(dll.to_str().unwrap()).as_ptr());
            assert!(!lib.is_null(), "LoadLibrary failed");
            let get = GetProcAddress(lib, c"DllGetClassObject".as_ptr().cast()).expect("export");
            let unload = GetProcAddress(lib, c"DllCanUnloadNow".as_ptr().cast()).expect("export");
            #[allow(clippy::missing_transmute_annotations)]
            Self { _one: one, get: std::mem::transmute(get), unload: std::mem::transmute(unload), prefix }
        }
    }

    fn create(&self, outer: *mut c_void, iid: &GUID) -> Result<Com, HRESULT> {
        unsafe {
            let mut factory = null_mut();
            assert_eq!((self.get)(&CLSID_SIMPLEEQ, &IID_ICLASS_FACTORY, &mut factory), S_OK);
            let vt = &**(factory as *mut *const FactoryVtbl);
            let mut p = null_mut();
            let hr = (vt.create)(factory, outer, iid, &mut p);
            (vt.base.release)(factory);
            if hr < 0 { Err(hr) } else { Ok(Com(p)) }
        }
    }
}

impl Drop for Env {
    fn drop(&mut self) {
        if !std::thread::panicking() {
            assert_eq!(unsafe { (self.unload)() }, S_OK, "an object leaked");
        }
    }
}

struct Com(*mut c_void);

impl Com {
    fn vt<T>(&self) -> &T {
        unsafe { &**(self.0 as *mut *const T) }
    }
    fn query(&self, iid: &GUID) -> Result<Com, HRESULT> {
        let mut p = null_mut();
        let hr = unsafe { (self.vt::<UnknownVtbl>().query_interface)(self.0, iid, &mut p) };
        if hr < 0 { Err(hr) } else { Ok(Com(p)) }
    }
    fn count(&self) -> u32 {
        unsafe {
            (self.vt::<UnknownVtbl>().add_ref)(self.0);
            (self.vt::<UnknownVtbl>().release)(self.0)
        }
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        unsafe { (self.vt::<UnknownVtbl>().release)(self.0) };
    }
}

// ---- stand-ins for objects the engine provides ----------------------------

#[repr(C)]
struct Media {
    vt: &'static MediaTypeVtbl,
    refs: AtomicU32,
    format: UncompressedFormat,
}

unsafe extern "system" fn no_query(_: *mut c_void, _: *const GUID, out: *mut *mut c_void) -> HRESULT {
    unsafe { *out = null_mut() };
    E_NOINTERFACE
}
unsafe extern "system" fn media_add(p: *mut c_void) -> u32 {
    unsafe { &*(p as *const Media) }.refs.fetch_add(1, SeqCst) + 1
}
unsafe extern "system" fn media_release(p: *mut c_void) -> u32 {
    unsafe { &*(p as *const Media) }.refs.fetch_sub(1, SeqCst) - 1
}
unsafe extern "system" fn unused_flag(_: *mut c_void, _: *mut i32) -> HRESULT {
    E_UNEXPECTED
}
unsafe extern "system" fn unused_equal(_: *mut c_void, _: *mut c_void, _: *mut u32) -> HRESULT {
    E_UNEXPECTED
}
unsafe extern "system" fn unused_format(_: *mut c_void) -> *const c_void {
    null()
}
unsafe extern "system" fn media_uncompressed(p: *mut c_void, out: *mut UncompressedFormat) -> HRESULT {
    unsafe { *out = (*(p as *const Media)).format };
    S_OK
}
static MEDIA_VT: MediaTypeVtbl = MediaTypeVtbl {
    base: UnknownVtbl { query_interface: no_query, add_ref: media_add, release: media_release },
    is_compressed: unused_flag,
    is_equal: unused_equal,
    audio_format: unused_format,
    uncompressed: media_uncompressed,
};

impl Media {
    fn new(channels: u32, sample_rate: f32) -> Self {
        Media {
            vt: &MEDIA_VT,
            refs: AtomicU32::new(1),
            format: UncompressedFormat {
                subtype: SUBTYPE_FLOAT,
                channels,
                bytes_per_sample: 4,
                valid_bits: 32,
                sample_rate,
                channel_mask: 3,
            },
        }
    }
    fn ptr(&self) -> *mut c_void {
        self as *const Media as *mut c_void
    }
}

/// Property store that knows only the friendly name.
#[repr(C)]
struct Store(&'static PropertyStoreVtbl);

unsafe extern "system" fn one(_: *mut c_void) -> u32 {
    1
}
unsafe extern "system" fn store_count(_: *mut c_void, _: *mut u32) -> HRESULT {
    E_UNEXPECTED
}
unsafe extern "system" fn store_at(_: *mut c_void, _: u32, _: *mut c_void) -> HRESULT {
    E_UNEXPECTED
}
unsafe extern "system" fn store_get(_: *mut c_void, key: *const PropertyKey, out: *mut c_void) -> HRESULT {
    unsafe {
        let text = wide(if (*key).pid == 14 { "Динаміки (Тест)" } else { "{test-endpoint}" });
        let mem = windows_sys::Win32::System::Com::CoTaskMemAlloc(text.len() * 2) as *mut u16;
        mem.copy_from(text.as_ptr(), text.len());
        *(out as *mut [u64; 3]) = [31, mem as u64, 0];
    }
    S_OK
}
static STORE_VT: PropertyStoreVtbl = PropertyStoreVtbl {
    base: UnknownVtbl { query_interface: no_query, add_ref: one, release: one },
    get_count: store_count,
    get_at: store_at,
    get_value: store_get,
};

/// Aggregating object, like the one inside the audio engine.
#[repr(C)]
struct Outer {
    vt: &'static UnknownVtbl,
    refs: AtomicU32,
    inner: *mut c_void,
}
unsafe extern "system" fn outer_query(p: *mut c_void, iid: *const GUID, out: *mut *mut c_void) -> HRESULT {
    unsafe {
        if same(&*iid, &IID_IUNKNOWN) {
            outer_add(p);
            *out = p;
            return S_OK;
        }
        let inner = (*(p as *const Outer)).inner;
        ((**(inner as *mut *const UnknownVtbl)).query_interface)(inner, iid, out)
    }
}
unsafe extern "system" fn outer_add(p: *mut c_void) -> u32 {
    unsafe { &*(p as *const Outer) }.refs.fetch_add(1, SeqCst) + 1
}
unsafe extern "system" fn outer_release(p: *mut c_void) -> u32 {
    unsafe { &*(p as *const Outer) }.refs.fetch_sub(1, SeqCst) - 1
}
static OUTER_VT: UnknownVtbl = UnknownVtbl { query_interface: outer_query, add_ref: outer_add, release: outer_release };

// ---- engine steps ----------------------------------------------------------

fn init(apo: &Com) -> HRESULT {
    let store = Store(&STORE_VT);
    // APOInitSystemEffects2 is 80 bytes; the rest stays zero.
    let mut data = [0u64; 10];
    unsafe {
        *(data.as_mut_ptr() as *mut InitData) =
            InitData { size: 80, clsid: CLSID_SIMPLEEQ, endpoint_properties: &store as *const Store as *mut c_void };
        (apo.vt::<ApoVtbl>().initialize)(apo.0, 80, data.as_ptr().cast())
    }
}

fn lock(apo: &Com, media: &Media) -> HRESULT {
    let d = ConnectionDescriptor {
        kind: 0,
        buffer: 0,
        max_frames: FRAMES as u32,
        format: media.ptr(),
        signature: u32::from_be_bytes(*b"ACDS"),
    };
    let cfg = apo.query(&IID_APO_CONFIG).unwrap();
    let list = [&d as *const ConnectionDescriptor];
    unsafe { (cfg.vt::<ConfigVtbl>().lock)(cfg.0, 1, list.as_ptr(), 1, list.as_ptr()) }
}

fn unlock(apo: &Com) -> HRESULT {
    let cfg = apo.query(&IID_APO_CONFIG).unwrap();
    unsafe { (cfg.vt::<ConfigVtbl>().unlock)(cfg.0) }
}

/// Returns the output flags. `separate` uses different input and output buffers.
fn run(rt: &Com, buf: &mut [f32], channels: usize, flags: u32, separate: bool) -> u32 {
    let src = buf.to_vec();
    let frames = (buf.len() / channels) as u32;
    let input = if separate { src.as_ptr() } else { buf.as_ptr() };
    let i = ConnectionProperty { buffer: input as usize, frames, flags, signature: 0 };
    let mut o = ConnectionProperty { buffer: buf.as_mut_ptr() as usize, frames: 0, flags: 0, signature: 0 };
    let (ins, outs) = ([&i as *const _], [&mut o as *mut _]);
    unsafe { (rt.vt::<RtVtbl>().process)(rt.0, 1, ins.as_ptr(), 1, outs.as_ptr()) };
    assert_eq!(o.frames, frames);
    o.flags
}

fn sine(block: usize) -> Vec<f32> {
    (0..FRAMES)
        .flat_map(|i| {
            let t = (block * FRAMES + i) as f32 / 48_000.0;
            [(t * 1000.0 * std::f32::consts::TAU).sin() * 0.1; 2]
        })
        .collect()
}

fn peak(b: &[f32]) -> f32 {
    b.iter().fold(0.0, |m, s| m.max(s.abs()))
}

fn settings(gain: f32) -> Settings {
    let mut s = Settings::default();
    s.output.profile_mut().auto_preamp = false;
    s.output.profile_mut().add_band(FilterKind::Peak, 1_000.0, gain, 1.0);
    s
}

/// The app's end of the shared memory.
struct AppSide {
    mapping: HANDLE,
    view: MEMORY_MAPPED_VIEW_ADDRESS,
    event: HANDLE,
    done: HANDLE,
}
// SAFETY: kernel handles and memory made of atomics only.
unsafe impl Sync for AppSide {}

impl AppSide {
    fn open(env: &Env) -> Self {
        let name = |s: &str| wide(&s.replace("Global\\", &env.prefix));
        unsafe {
            let access = FILE_MAP_READ | FILE_MAP_WRITE;
            let mapping = OpenFileMappingW(access, 0, name(BUS_NAME).as_ptr());
            assert!(!mapping.is_null(), "the user cannot open the bus");
            let view = MapViewOfFile(mapping, access, 0, 0, size_of::<Bus>());
            assert!(!view.Value.is_null());
            // SYNCHRONIZE | EVENT_MODIFY_STATE
            let event = OpenEventW(0x10_0002, 0, name(&format!("{EVENT_PREFIX}0")).as_ptr());
            let done = OpenEventW(0x10_0002, 0, name(&format!("{DONE_PREFIX}0")).as_ptr());
            assert!(!event.is_null() && !done.is_null(), "the user cannot open the events");
            Self { mapping, view, event, done }
        }
    }
    /// What the running app does: settings and a sign of life.
    fn play(&self, s: &Settings) {
        for kind in Kind::ALL {
            self.bus().write_params(kind, &s[kind].to_rt());
        }
        self.bus().beat(unsafe { GetTickCount() });
    }
    fn handles(&self) -> (HANDLE, HANDLE) {
        (self.event, self.done)
    }
    fn bus(&self) -> &Bus {
        unsafe { &*(self.view.Value as *const Bus) }
    }
}

impl Drop for AppSide {
    fn drop(&mut self) {
        unsafe {
            UnmapViewOfFile(self.view);
            CloseHandle(self.mapping);
            CloseHandle(self.event);
            CloseHandle(self.done);
        }
    }
}

// ---- tests -----------------------------------------------------------------

/// Whole life of a stream, with +6 dB at 1 kHz from the app.
fn play_with_eq(env: &Env, apo: &Com) {
    let media = Media::new(2, 48_000.0);
    assert_eq!(lock(apo, &media), APOERR_NOT_INITIALIZED);
    assert_eq!(init(apo), S_OK);
    assert_eq!(init(apo), APOERR_ALREADY_INITIALIZED);

    let mut got = null_mut();
    let check = apo.vt::<ApoVtbl>().is_input_ok;
    assert_eq!(unsafe { check(apo.0, media.ptr(), media.ptr(), &mut got) }, S_OK);
    assert_eq!(got, media.ptr());
    assert_eq!(media.refs.fetch_sub(1, SeqCst), 2, "the result carries a reference");

    assert_eq!(lock(apo, &media), S_OK);
    assert_eq!(lock(apo, &media), APOERR_APO_LOCKED);
    let app = AppSide::open(env);
    app.play(&settings(6.0));
    let mut channels = 0;
    let mut latency = 0;
    unsafe {
        assert_eq!((apo.vt::<ApoVtbl>().input_channels)(apo.0, &mut channels), S_OK);
        assert_eq!((apo.vt::<ApoVtbl>().get_latency)(apo.0, &mut latency), S_OK);
    }
    assert_eq!(channels, 2);
    assert_eq!(latency, 0);

    let rt = apo.query(&IID_APO_RT).unwrap();
    let mut buf = Vec::new();
    for b in 0..50 {
        buf = sine(b);
        assert_eq!(run(&rt, &mut buf, 2, BUFFER_VALID, b % 2 == 0), BUFFER_VALID);
    }
    let gain = 20.0 * (peak(&buf) / 0.1).log10();
    assert!((gain - 6.0).abs() < 0.05, "gain {gain}");

    // Silence: the tail rings out first, then the buffer is marked silent.
    let mut flags = Vec::new();
    for b in 0..100 {
        let mut junk = vec![9.0; FRAMES * 2];
        flags.push(run(&rt, &mut junk, 2, BUFFER_SILENT, false));
        assert!(peak(&junk) < 0.3, "junk in a silent buffer leaked out, block {b}");
        if flags[b] == BUFFER_SILENT {
            assert_eq!(peak(&junk), 0.0);
        }
    }
    assert_eq!(flags[0], BUFFER_VALID);
    assert_eq!(*flags.last().unwrap(), BUFFER_SILENT);

    assert_eq!(unlock(apo), S_OK);
    assert_eq!(unlock(apo), APOERR_ALREADY_UNLOCKED);
    assert_eq!(run(&rt, &mut [0.0; 0], 2, BUFFER_VALID, false), BUFFER_INVALID);
    assert_eq!(lock(apo, &media), S_OK, "can be locked again");
    assert_eq!(unlock(apo), S_OK);
    assert_eq!(media.refs.load(SeqCst), 1);
}

#[test]
fn plain_object() {
    let env = Env::new();
    let unk = env.create(null_mut(), &IID_IUNKNOWN).unwrap();
    for iid in [IID_APO, IID_APO_RT, IID_APO_CONFIG, IID_EFFECTS, IID_EFFECTS2] {
        let p = unk.query(&iid).unwrap();
        assert_eq!(p.count(), 2);
        assert_eq!(p.query(&IID_IUNKNOWN).unwrap().0, unk.0, "one identity");
    }
    assert_eq!(unk.query(&GUID::from_u128(1)).err(), Some(E_NOINTERFACE));
    assert_eq!(unk.count(), 1);
    assert_eq!(unsafe { (env.unload)() }, S_FALSE);
    play_with_eq(&env, &unk.query(&IID_APO).unwrap());
}

#[test]
fn aggregated_object() {
    let env = Env::new();
    let mut outer = Outer { vt: &OUTER_VT, refs: AtomicU32::new(1), inner: null_mut() };
    let outer_ptr = &mut outer as *mut Outer as *mut c_void;
    assert_eq!(env.create(outer_ptr, &IID_APO).err(), Some(E_NOINTERFACE));
    let inner = env.create(outer_ptr, &IID_IUNKNOWN).unwrap();
    unsafe { (*(outer_ptr as *mut Outer)).inner = inner.0 };
    {
        let apo = inner.query(&IID_APO).unwrap();
        assert_eq!(outer.refs.load(SeqCst), 2, "counted on the outer object");
        assert_eq!(inner.count(), 1, "and not on the inner one");
        assert_eq!(apo.query(&IID_IUNKNOWN).unwrap().0, outer_ptr, "identity is the outer's");
        play_with_eq(&env, &apo);
    }
    assert_eq!(outer.refs.load(SeqCst), 1);
}

#[test]
fn formats() {
    let env = Env::new();
    let apo = env.create(null_mut(), &IID_APO).unwrap();
    let ask = |opposite: *mut c_void, media: &Media| {
        let mut got = null_mut();
        let hr = unsafe { (apo.vt::<ApoVtbl>().is_output_ok)(apo.0, opposite, media.ptr(), &mut got) };
        (hr, got)
    };
    let (a, b) = (Media::new(2, 48_000.0), Media::new(2, 44_100.0));
    let mut int = Media::new(2, 48_000.0);
    int.format.valid_bits = 24;
    assert_eq!(ask(null_mut(), &a), (S_OK, a.ptr()));
    assert_eq!(ask(null_mut(), &int), (APOERR_FORMAT_NOT_SUPPORTED, null_mut()));
    assert_eq!(ask(a.ptr(), &b), (S_FALSE, a.ptr()));
    assert_eq!(ask(a.ptr(), &int), (S_FALSE, a.ptr()));
    assert_eq!(init(&apo), S_OK);
    assert_eq!(lock(&apo, &int), APOERR_INVALID_CONNECTION_FORMAT);
}

#[test]
fn a_microphone_uses_its_own_settings() {
    let mut saved = settings(12.0);
    saved.input.profile_mut().auto_preamp = false;
    saved.input.profile_mut().add_band(FilterKind::Peak, 1_000.0, -6.0, 1.0);
    let env = Env::new();
    unsafe { std::env::set_var("SIMPLEEQ_TEST_INPUT", "{test-endpoint}") };
    let apo = env.create(null_mut(), &IID_APO).unwrap();
    assert_eq!(init(&apo), S_OK);
    unsafe { std::env::remove_var("SIMPLEEQ_TEST_INPUT") };
    assert_eq!(lock(&apo, &Media::new(1, 48_000.0)), S_OK);
    let app = AppSide::open(&env);
    app.play(&saved);
    assert_eq!(app.bus().slots[0].kind(), Kind::Input);
    let rt = apo.query(&IID_APO_RT).unwrap();
    let mut buf = Vec::new();
    for b in 0..50 {
        buf = sine(b).into_iter().step_by(2).collect();
        run(&rt, &mut buf, 1, BUFFER_VALID, false);
    }
    let gain = 20.0 * (peak(&buf) / 0.1).log10();
    assert!((gain + 6.0).abs() < 0.05, "gain {gain}");
    assert_eq!(unlock(&apo), S_OK);
}

#[test]
fn without_a_living_app_nothing_changes() {
    let env = Env::new();
    let apo = env.create(null_mut(), &IID_APO).unwrap();
    assert_eq!(init(&apo), S_OK);
    assert_eq!(lock(&apo, &Media::new(2, 48_000.0)), S_OK);
    let rt = apo.query(&IID_APO_RT).unwrap();
    let app = AppSide::open(&env);
    let untouched = |blocks: usize| {
        (0..blocks)
            .map(|b| {
                let mut buf = sine(b);
                run(&rt, &mut buf, 2, BUFFER_VALID, false);
                buf == sine(b)
            })
            .fold(false, |_, same| same) // every block has to run, the last one counts
    };
    assert!(untouched(10), "no app at all");
    app.play(&settings(12.0));
    assert!(!untouched(20), "the app runs");
    std::thread::sleep(std::time::Duration::from_millis(1_700));
    assert!(untouched(200), "the app was killed");
    assert_eq!(unlock(&apo), S_OK);
}
#[test]
fn more_than_eight_channels_pass_through() {
    let env = Env::new();
    let apo = env.create(null_mut(), &IID_APO).unwrap();
    init(&apo);
    assert_eq!(lock(&apo, &Media::new(12, 48_000.0)), S_OK);
    let rt = apo.query(&IID_APO_RT).unwrap();
    let input: Vec<f32> = (0..FRAMES * 12).map(|i| (i % 97) as f32 / 200.0).collect();
    let mut buf = input.clone();
    assert_eq!(run(&rt, &mut buf, 12, BUFFER_VALID, true), BUFFER_VALID);
    assert_eq!(buf, input);
    assert_eq!(unlock(&apo), S_OK);
}

#[test]
fn app_round_trip_through_shared_memory() {
    let mut saved = settings(0.0);
    saved.output.profile_mut().plugins.push(PluginEntry {
        id: 1,
        format: PluginFormat::Vst2,
        path: String::new(),
        class_id: String::new(),
        name: String::new(),
        vendor: String::new(),
        enabled: true,
        state: Vec::new(),
    });
    let env = Env::new();
    let apo = env.create(null_mut(), &IID_APO).unwrap();
    init(&apo);
    assert_eq!(lock(&apo, &Media::new(2, 48_000.0)), S_OK);
    let rt = apo.query(&IID_APO_RT).unwrap();

    let app = AppSide::open(&env);
    let slot = &app.bus().slots[0];
    assert!(app.bus().is_valid());
    assert!(slot.is_live(unsafe { GetTickCount() }));
    assert_eq!(slot.name(), "Динаміки (Тест)");

    // Until the app speaks up plugins stay out, and nobody is woken up.
    run(&rt, &mut sine(0), 2, BUFFER_VALID, false);
    assert_ne!(unsafe { WaitForSingleObject(app.event, 0) }, WAIT_OBJECT_0);

    // The app answers from its own thread within the same block: no delay at all.
    app.play(&saved);
    let stop = std::sync::atomic::AtomicBool::new(false);
    std::thread::scope(|scope| {
        scope.spawn(|| {
            let mut port = AppPort::new();
            let (event, done) = app.handles();
            while !stop.load(SeqCst) {
                unsafe { WaitForSingleObject(event, 50) };
                if port.pump(slot, |a, _, _| a.iter_mut().for_each(|s| *s *= 0.5)) > 0 {
                    unsafe { SetEvent(done) };
                }
            }
        });
        for b in 0..200 {
            let mut buf = sine(b);
            run(&rt, &mut buf, 2, BUFFER_VALID, false);
            let want = sine(b);
            if b > 10 && slot.missed.load(Relaxed) == 0 {
                assert!(buf.iter().zip(&want).all(|(a, w)| (a - w * 0.5).abs() < 1e-4), "block {b}");
            }
        }
        stop.store(true, SeqCst);
    });
    assert!(slot.missed.load(Relaxed) <= 2, "missed {}", slot.missed.load(Relaxed));

    // The app dies: sound goes on without plugins, and nobody waits for long.
    let started = std::time::Instant::now();
    let mut buf = Vec::new();
    for b in 200..300 {
        buf = sine(b);
        run(&rt, &mut buf, 2, BUFFER_VALID, false);
    }
    assert!((peak(&buf) - 0.1).abs() < 1e-3);
    assert!(started.elapsed().as_millis() < 120, "took {:?}", started.elapsed());
    assert_eq!(unlock(&apo), S_OK);
    assert!(!slot.is_live(unsafe { GetTickCount() }), "the slot is free again");
}

#[test]
fn registration_and_effects() {
    let env = Env::new();
    let apo = env.create(null_mut(), &IID_APO).unwrap();
    unsafe {
        let mut reg = null_mut();
        assert_eq!((apo.vt::<ApoVtbl>().get_registration)(apo.0, &mut reg), S_OK);
        assert!(same(&(*reg).clsid, &CLSID_SIMPLEEQ));
        assert_eq!((*reg).flags, 15);
        CoTaskMemFree(reg.cast());

        let fx = apo.query(&IID_EFFECTS2).unwrap();
        let (mut ids, mut n) = (null_mut(), 0);
        assert_eq!((fx.vt::<EffectsVtbl>().effects_list)(fx.0, &mut ids, &mut n, null_mut()), S_OK);
        assert_eq!(n, 1);
        assert!(same(&*ids, &EFFECT_TYPE_EQUALIZER));
        CoTaskMemFree(ids.cast());

        let mut p = null_mut();
        let hr = (env.get)(&GUID::from_u128(5), &IID_ICLASS_FACTORY, &mut p);
        assert_eq!(hr, CLASS_E_CLASSNOTAVAILABLE);
        // Init data for some other object is refused.
        let mut data = [0u8; 20];
        data[0] = 20;
        let hr = (apo.vt::<ApoVtbl>().initialize)(apo.0, 20, data.as_ptr());
        assert_eq!(hr, APOERR_INVALID_APO_CLSID);
    }
}

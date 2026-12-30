//! The audio processing object itself.
//!
//! One allocation holds one vtable pointer per COM interface, so an interface
//! pointer is the address of the matching field and `K` below is its index.
//! The audio engine may aggregate the object: then every interface except the
//! private `IUnknown` (index 0) hands reference counting to the outer object.

use crate::abi::*;
use crate::shared::{Shared, kind_of};
use simpleeq_core::MAX_CHANNELS;
use simpleeq_core::bus::{Kind, ModulePort};
use std::cell::UnsafeCell;
use std::ffi::c_void;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::ptr::{null_mut, slice_from_raw_parts_mut};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU32, Ordering::*};
use std::time::Duration;
use windows_sys::Win32::System::Com::CoTaskMemAlloc;
use windows_sys::Win32::System::Com::StructuredStorage::PropVariantClear;
use windows_sys::Win32::System::SystemInformation::GetTickCount;
use windows_sys::Win32::System::Threading::GetCurrentProcessId;

/// SimpleEQ's class id. `simpleeq-setup` registers the same one.
pub const CLSID_SIMPLEEQ: GUID = GUID::from_u128(0xD203FA76_DC99_4021_8808_01DB24E350BB);

/// Objects alive plus server locks; the DLL may unload at zero.
pub static ALIVE: AtomicI32 = AtomicI32::new(0);
static STREAMS: AtomicU32 = AtomicU32::new(0);

const APO: usize = 1;
const RT: usize = 2;
const CONFIG: usize = 3;
const EFFECTS: usize = 4;

/// Below this (-160 dBFS) a filter tail counts as silence.
const SILENCE: f32 = 1e-8;

#[repr(C)]
pub struct Apo {
    unknown: &'static UnknownVtbl,
    apo: &'static ApoVtbl,
    rt: &'static RtVtbl,
    config: &'static ConfigVtbl,
    effects: &'static EffectsVtbl,
    /// The aggregating object, or our own private IUnknown.
    outer: *mut c_void,
    refs: AtomicU32,
    locked: AtomicBool,
    channels: AtomicU32,
    setup: Mutex<Setup>,
    stream: UnsafeCell<Option<Stream>>,
}

#[derive(Default)]
struct Setup {
    initialized: bool,
    device: String,
    input: bool,
}

/// Exists between LockForProcess and UnlockForProcess.
struct Stream {
    port: ModulePort,
    shared: Option<Shared>,
    channels: usize,
    max_frames: usize,
    sample_rate: f32,
    /// Set after a panic: from then on audio passes through untouched.
    broken: bool,
}

impl Drop for Stream {
    fn drop(&mut self) {
        if let Some(s) = &self.shared {
            self.port.detach(s.bus());
        }
    }
}

const fn unknown<const K: usize>() -> UnknownVtbl {
    UnknownVtbl { query_interface: query::<K>, add_ref: add_ref::<K>, release: release::<K> }
}

static UNKNOWN: UnknownVtbl =
    UnknownVtbl { query_interface: inner_query, add_ref: inner_add_ref, release: inner_release };
static APO_VT: ApoVtbl = ApoVtbl {
    base: unknown::<APO>(),
    reset,
    get_latency,
    get_registration,
    initialize,
    is_input_ok: is_format_ok,
    is_output_ok: is_format_ok,
    input_channels,
};
static RT_VT: RtVtbl = RtVtbl { base: unknown::<RT>(), process, input_frames: same_frames, output_frames: same_frames };
static CONFIG_VT: ConfigVtbl = ConfigVtbl { base: unknown::<CONFIG>(), lock, unlock };
static EFFECTS_VT: EffectsVtbl = EffectsVtbl { base: unknown::<EFFECTS>(), effects_list };

/// Runs `f`, turning a panic into an error code: unwinding into C++ is fatal.
fn guard(f: impl FnOnce() -> HRESULT) -> HRESULT {
    catch_unwind(AssertUnwindSafe(f)).unwrap_or(E_UNEXPECTED)
}

/// SAFETY: `this` must be interface pointer number `K` of a live object.
unsafe fn object<'a, const K: usize>(this: *mut c_void) -> &'a Apo {
    unsafe { &*(this as *mut *mut c_void).sub(K).cast::<Apo>() }
}

/// SAFETY: `p` must be a live COM object.
unsafe fn vtbl<'a>(p: *mut c_void) -> &'a UnknownVtbl {
    unsafe { &**(p as *mut *const UnknownVtbl) }
}

impl Apo {
    /// Makes an object with one reference and returns its private IUnknown.
    pub fn create(outer: *mut c_void) -> *mut c_void {
        let apo = Box::into_raw(Box::new(Apo {
            unknown: &UNKNOWN,
            apo: &APO_VT,
            rt: &RT_VT,
            config: &CONFIG_VT,
            effects: &EFFECTS_VT,
            outer,
            refs: AtomicU32::new(1),
            locked: AtomicBool::new(false),
            channels: AtomicU32::new(0),
            setup: Mutex::default(),
            stream: UnsafeCell::new(None),
        }));
        if outer.is_null() {
            // SAFETY: just allocated, nobody else has it yet.
            unsafe { (*apo).outer = apo.cast() };
        }
        ALIVE.fetch_add(1, AcqRel);
        apo.cast()
    }

    fn setup(&self) -> std::sync::MutexGuard<'_, Setup> {
        self.setup.lock().unwrap_or_else(|e| e.into_inner())
    }
}

// ---- IUnknown ------------------------------------------------------------

unsafe extern "system" fn inner_query(this: *mut c_void, iid: *const GUID, out: *mut *mut c_void) -> HRESULT {
    if out.is_null() {
        return E_POINTER;
    }
    // SAFETY: `out` was checked; the caller passes a valid iid and object.
    unsafe {
        *out = null_mut();
        let Some(iid) = iid.as_ref() else { return E_POINTER };
        let index = if same(iid, &IID_IUNKNOWN) {
            0
        } else if same(iid, &IID_APO) {
            APO
        } else if same(iid, &IID_APO_RT) {
            RT
        } else if same(iid, &IID_APO_CONFIG) {
            CONFIG
        } else if same(iid, &IID_EFFECTS) || same(iid, &IID_EFFECTS2) {
            EFFECTS
        } else {
            return E_NOINTERFACE;
        };
        let p = (this as *mut *mut c_void).add(index) as *mut c_void;
        // Counts on whoever owns that interface: us for index 0, the outer for the rest.
        (vtbl(p).add_ref)(p);
        *out = p;
        S_OK
    }
}

unsafe extern "system" fn inner_add_ref(this: *mut c_void) -> u32 {
    // SAFETY: called on interface 0.
    unsafe { object::<0>(this) }.refs.fetch_add(1, Relaxed) + 1
}

unsafe extern "system" fn inner_release(this: *mut c_void) -> u32 {
    // SAFETY: called on interface 0; the last reference frees the box made in `create`.
    unsafe {
        let left = object::<0>(this).refs.fetch_sub(1, AcqRel) - 1;
        if left == 0 {
            let _ = catch_unwind(AssertUnwindSafe(|| drop(Box::from_raw(this.cast::<Apo>()))));
            ALIVE.fetch_sub(1, AcqRel);
        }
        left
    }
}

unsafe extern "system" fn query<const K: usize>(this: *mut c_void, iid: *const GUID, out: *mut *mut c_void) -> HRESULT {
    // SAFETY: `outer` outlives us by the aggregation rules.
    unsafe {
        let outer = object::<K>(this).outer;
        (vtbl(outer).query_interface)(outer, iid, out)
    }
}

unsafe extern "system" fn add_ref<const K: usize>(this: *mut c_void) -> u32 {
    // SAFETY: as in `query`.
    unsafe {
        let outer = object::<K>(this).outer;
        (vtbl(outer).add_ref)(outer)
    }
}

unsafe extern "system" fn release<const K: usize>(this: *mut c_void) -> u32 {
    // SAFETY: as in `query`.
    unsafe {
        let outer = object::<K>(this).outer;
        (vtbl(outer).release)(outer)
    }
}

// ---- IAudioProcessingObject ----------------------------------------------

unsafe extern "system" fn reset(_this: *mut c_void) -> HRESULT {
    // A new LockForProcess always starts from clean filters.
    S_OK
}

unsafe extern "system" fn get_latency(_this: *mut c_void, out: *mut i64) -> HRESULT {
    if out.is_null() {
        return E_POINTER;
    }
    // SAFETY: checked pointer.
    unsafe { *out = 0 };
    S_OK
}

unsafe extern "system" fn get_registration(_this: *mut c_void, out: *mut *mut RegProperties) -> HRESULT {
    if out.is_null() {
        return E_POINTER;
    }
    let text = |s: &str| {
        let mut buf = [0u16; 256];
        s.encode_utf16().take(255).zip(&mut buf).for_each(|(c, b)| *b = c);
        buf
    };
    // SAFETY: fresh allocation of the right size; the caller frees it with CoTaskMemFree.
    unsafe {
        *out = null_mut();
        let p = CoTaskMemAlloc(size_of::<RegProperties>()) as *mut RegProperties;
        if p.is_null() {
            return E_OUTOFMEMORY;
        }
        p.write(RegProperties {
            clsid: CLSID_SIMPLEEQ,
            flags: APO_FLAGS,
            name: text("SimpleEQ"),
            copyright: text("SimpleEQ contributors"),
            major: 1,
            minor: 0,
            min_inputs: 1,
            max_inputs: 1,
            min_outputs: 1,
            max_outputs: 1,
            max_instances: u32::MAX,
            interface_count: 1,
            interfaces: [IID_APO],
        });
        *out = p;
    }
    S_OK
}

unsafe extern "system" fn initialize(this: *mut c_void, size: u32, data: *const u8) -> HRESULT {
    guard(|| {
        // SAFETY: live object.
        let me = unsafe { object::<APO>(this) };
        let mut setup = me.setup();
        if setup.initialized {
            return APOERR_ALREADY_INITIALIZED;
        }
        if data.is_null() != (size == 0) {
            return E_INVALIDARG;
        }
        if !data.is_null() {
            if (size as usize) < INIT_BASE_SIZE {
                return E_INVALIDARG;
            }
            // SAFETY: `data` has `size` readable bytes, and only that many are read.
            // The three known structures all start the same way.
            unsafe {
                let clsid = data.add(4).cast::<GUID>().read_unaligned();
                if !same(&clsid, &CLSID_SIMPLEEQ) {
                    return APOERR_INVALID_APO_CLSID;
                }
                if size as usize >= size_of::<InitData>() {
                    let init = data.cast::<InitData>().read_unaligned();
                    if !init.endpoint_properties.is_null() {
                        let store = init.endpoint_properties;
                        setup.device = device_text(store, &FRIENDLY_NAME).unwrap_or_default();
                        let id = device_text(store, &ENDPOINT_GUID).unwrap_or_default();
                        setup.input = kind_of(&id) == Kind::Input;
                    }
                }
            }
        }
        setup.initialized = true;
        S_OK
    })
}

/// PKEY_Device_FriendlyName, "Speakers (Some Card)"
const FRIENDLY_NAME: PropertyKey =
    PropertyKey { fmtid: GUID::from_u128(0xA45C254E_DF1C_4EFD_8020_67D146A850E0), pid: 14 };
/// PKEY_AudioEndpoint_GUID, "{...}"
const ENDPOINT_GUID: PropertyKey =
    PropertyKey { fmtid: GUID::from_u128(0x1DA5D803_D492_4EDD_8C23_E0C0FFEE7F0E), pid: 4 };

/// SAFETY: `store` must be a live IPropertyStore.
unsafe fn device_text(store: *mut c_void, key: &PropertyKey) -> Option<String> {
    const VT_LPWSTR: u16 = 31;
    // SAFETY: a zeroed PROPVARIANT is VT_EMPTY; 24 bytes, 8-aligned: type at 0, pointer at 8.
    unsafe {
        let vt = &**(store as *mut *const PropertyStoreVtbl);
        let mut value = [0u64; 3];
        if (vt.get_value)(store, key, value.as_mut_ptr().cast()) < 0 {
            return None;
        }
        let text = value[1] as *const u16;
        let name = (value[0] as u16 == VT_LPWSTR && !text.is_null()).then(|| {
            let len = (0..256).take_while(|i| *text.add(*i) != 0).count();
            String::from_utf16_lossy(std::slice::from_raw_parts(text, len))
        });
        PropVariantClear(value.as_mut_ptr().cast());
        name
    }
}

/// SAFETY: `media` must be null or a live IAudioMediaType.
unsafe fn read_format(media: *mut c_void) -> Option<UncompressedFormat> {
    if media.is_null() {
        return None;
    }
    // SAFETY: per the contract above; the structure is plain data.
    unsafe {
        let vt = &**(media as *mut *const MediaTypeVtbl);
        let mut f: UncompressedFormat = std::mem::zeroed();
        ((vt.uncompressed)(media, &mut f) >= 0).then_some(f)
    }
}

fn is_usable(f: &UncompressedFormat) -> bool {
    same(&f.subtype, &SUBTYPE_FLOAT)
        && f.bytes_per_sample == 4
        && f.valid_bits == 32
        && (1..=4096).contains(&f.channels)
        && (8_000.0..=768_000.0).contains(&f.sample_rate)
}

fn is_same_format(a: &UncompressedFormat, b: &UncompressedFormat) -> bool {
    a.channels == b.channels && a.sample_rate == b.sample_rate && same(&a.subtype, &b.subtype)
}

/// The same rule for input and output: 32-bit float, equal on both sides.
unsafe extern "system" fn is_format_ok(
    _this: *mut c_void,
    opposite: *mut c_void,
    requested: *mut c_void,
    supported: *mut *mut c_void,
) -> HRESULT {
    if requested.is_null() || supported.is_null() {
        return E_POINTER;
    }
    guard(|| {
        // SAFETY: the engine passes live media types; `supported` was checked.
        unsafe {
            *supported = null_mut();
            let accept = |media: *mut c_void, code| {
                (vtbl(media).add_ref)(media);
                *supported = media;
                code
            };
            let want = read_format(requested).filter(is_usable);
            if opposite.is_null() {
                return if want.is_some() { accept(requested, S_OK) } else { APOERR_FORMAT_NOT_SUPPORTED };
            }
            match (want, read_format(opposite).filter(is_usable)) {
                (Some(w), Some(o)) if is_same_format(&w, &o) => accept(requested, S_OK),
                // Not this one, but the format of the other side would do.
                (_, Some(_)) => accept(opposite, S_FALSE),
                _ => APOERR_FORMAT_NOT_SUPPORTED,
            }
        }
    })
}

unsafe extern "system" fn input_channels(this: *mut c_void, out: *mut u32) -> HRESULT {
    if out.is_null() {
        return E_POINTER;
    }
    // SAFETY: checked pointer, live object.
    let me = unsafe { object::<APO>(this) };
    match me.channels.load(Relaxed) {
        0 => APOERR_NOT_INITIALIZED,
        n => {
            unsafe { *out = n };
            S_OK
        }
    }
}

// ---- IAudioProcessingObjectConfiguration ---------------------------------

unsafe extern "system" fn lock(
    this: *mut c_void,
    inputs: u32,
    input: *const *const ConnectionDescriptor,
    outputs: u32,
    output: *const *const ConnectionDescriptor,
) -> HRESULT {
    guard(|| {
        if inputs != 1 || outputs != 1 {
            return APOERR_NUM_CONNECTIONS_INVALID;
        }
        if input.is_null() || output.is_null() {
            return E_POINTER;
        }
        // SAFETY: live object; the engine passes one valid descriptor for each side.
        unsafe {
            let me = object::<CONFIG>(this);
            let (Some(i), Some(o)) = ((*input).as_ref(), (*output).as_ref()) else { return E_POINTER };
            let setup = me.setup();
            if !setup.initialized {
                return APOERR_NOT_INITIALIZED;
            }
            if me.locked.load(Acquire) {
                return APOERR_APO_LOCKED;
            }
            let formats = (read_format(i.format).filter(is_usable), read_format(o.format).filter(is_usable));
            let (Some(fi), Some(fo)) = formats else { return APOERR_INVALID_CONNECTION_FORMAT };
            if !is_same_format(&fi, &fo) {
                return APOERR_INVALID_CONNECTION_FORMAT;
            }
            if o.max_frames < i.max_frames || i.max_frames == 0 {
                return APOERR_INVALID_OUTPUT_MAXFRAMECOUNT;
            }

            let channels = fi.channels as usize;
            let serial = STREAMS.fetch_add(1, Relaxed);
            let token = GetCurrentProcessId().rotate_left(12) ^ serial;
            let kind = if setup.input { Kind::Input } else { Kind::Output };
            let frames = i.max_frames as usize;
            let mut port = ModulePort::new(kind, token, fi.sample_rate, channels, frames);
            let shared = if channels <= MAX_CHANNELS { Shared::open() } else { None };
            if let Some(s) = &shared {
                port.attach(s.bus(), fi.sample_rate as u32, &setup.device, GetTickCount());
            }
            me.channels.store(fi.channels, Relaxed);
            // Not locked, so the audio thread does not touch the stream now.
            *me.stream.get() =
                Some(Stream { port, shared, channels, max_frames: frames, sample_rate: fi.sample_rate, broken: false });
            me.locked.store(true, Release);
            S_OK
        }
    })
}

unsafe extern "system" fn unlock(this: *mut c_void) -> HRESULT {
    guard(|| {
        // SAFETY: live object; the engine never unlocks while APOProcess runs.
        unsafe {
            let me = object::<CONFIG>(this);
            let _one_at_a_time = me.setup();
            if !me.locked.swap(false, AcqRel) {
                return APOERR_ALREADY_UNLOCKED;
            }
            *me.stream.get() = None;
        }
        S_OK
    })
}

// ---- IAudioProcessingObjectRT --------------------------------------------

unsafe extern "system" fn same_frames(_this: *mut c_void, frames: u32) -> u32 {
    frames
}

/// Real-time thread: no locks, no allocations, no waiting.
unsafe extern "system" fn process(
    this: *mut c_void,
    inputs: u32,
    input: *const *const ConnectionProperty,
    outputs: u32,
    output: *const *mut ConnectionProperty,
) {
    if inputs == 0 || outputs == 0 || input.is_null() || output.is_null() {
        return;
    }
    // SAFETY: the engine passes valid connections whose buffers hold the locked format
    // and at least max_frames frames, and calls this only between lock and unlock.
    unsafe {
        let me = object::<RT>(this);
        let (Some(i), Some(o)) = ((*input).as_ref(), (*output).as_mut()) else { return };
        let stream = if me.locked.load(Acquire) { (*me.stream.get()).as_mut() } else { None };
        let Some(s) = stream else {
            o.frames = 0;
            o.flags = BUFFER_INVALID;
            return;
        };
        let frames = (i.frames as usize).min(s.max_frames);
        let samples = frames * s.channels;
        let (src, dst) = (i.buffer as *const f32, o.buffer as *mut f32);
        o.frames = frames as u32;
        if frames == 0 || dst.is_null() || !dst.is_aligned() {
            o.flags = i.flags;
            return;
        }

        // Silent input still has to run: filters, limiter and plugins ring on.
        let quiet = i.flags != BUFFER_VALID || src.is_null();
        if quiet {
            dst.write_bytes(0, samples);
        } else if src != dst.cast_const() {
            std::ptr::copy(src, dst, samples);
        }
        if s.broken || s.channels > MAX_CHANNELS {
            o.flags = if quiet { BUFFER_SILENT } else { BUFFER_VALID };
            return;
        }

        let buf = &mut *slice_from_raw_parts_mut(dst, samples);
        let done = catch_unwind(AssertUnwindSafe(|| {
            let shared = s.shared.as_ref();
            // Plugins may use up to 40% of the time Windows gives for this block.
            let budget = Duration::from_secs_f32(frames as f32 / s.sample_rate * 0.4);
            s.port.process(shared.map(Shared::bus), buf, GetTickCount(), &mut |slot, ready| {
                if let Some(shared) = shared {
                    shared.wake(slot, ready, budget);
                }
            });
        }));
        if done.is_err() {
            s.broken = true;
            buf.fill(0.0);
        }
        if quiet && buf.iter().all(|v| v.abs() < SILENCE) {
            buf.fill(0.0);
            o.flags = BUFFER_SILENT;
        } else {
            o.flags = BUFFER_VALID;
        }
    }
}

// ---- IAudioSystemEffects2 ------------------------------------------------

unsafe extern "system" fn effects_list(
    _this: *mut c_void,
    ids: *mut *mut GUID,
    count: *mut u32,
    _changed: *mut c_void,
) -> HRESULT {
    if ids.is_null() || count.is_null() {
        return E_POINTER;
    }
    // SAFETY: checked pointers; the caller frees the list with CoTaskMemFree.
    unsafe {
        *ids = null_mut();
        *count = 0;
        let p = CoTaskMemAlloc(size_of::<GUID>()) as *mut GUID;
        if p.is_null() {
            return E_OUTOFMEMORY;
        }
        p.write(EFFECT_TYPE_EQUALIZER);
        *ids = p;
        *count = 1;
    }
    S_OK
}

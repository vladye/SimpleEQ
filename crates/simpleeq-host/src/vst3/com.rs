//! The objects a VST3 plugin expects its host to provide.

use super::{arg, borrowed};
use crate::window::set_client_size;
use std::collections::HashMap;
use std::ffi::{CString, c_void};
use std::sync::atomic::{AtomicI32, AtomicU32, AtomicU64, AtomicUsize, Ordering::*};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use vst3::Steinberg::Vst::IAttributeList_::AttrID;
use vst3::Steinberg::Vst::*;
use vst3::Steinberg::*;
use vst3::{Class, ComPtr, ComWrapper, Interface};
use windows_sys::Win32::Foundation::HWND;

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Parameter changes on their way between editor and audio thread.
pub struct Link {
    edits: Mutex<Vec<(ParamID, f64)>>,
    outputs: Mutex<Vec<(ParamID, f64)>>,
    pub restart: AtomicI32,
}

impl Default for Link {
    fn default() -> Self {
        Self {
            edits: Mutex::new(Vec::with_capacity(QUEUES * 4)),
            outputs: Mutex::new(Vec::with_capacity(QUEUES * 4)),
            restart: AtomicI32::new(0),
        }
    }
}

/// Keeps only the newest value per parameter.
fn put(list: &mut Vec<(ParamID, f64)>, id: ParamID, value: f64) {
    match list.iter_mut().find(|e| e.0 == id) {
        Some(e) => e.1 = value,
        None => list.push((id, value)),
    }
}

impl Link {
    pub fn has_edits(&self) -> bool {
        !lock(&self.edits).is_empty()
    }

    /// Audio thread. If the editor is writing right now, the next block gets them.
    pub fn take_edits(&self, to: &Changes) {
        let Ok(mut edits) = self.edits.try_lock() else { return };
        let n = edits.len().min(QUEUES);
        for (id, value) in edits.drain(..n) {
            to.push(id, value);
        }
    }

    /// Audio thread: meters and the like, for the editor to show.
    pub fn give_outputs(&self, from: &Changes) {
        let used = from.used.load(Relaxed).min(QUEUES);
        if used == 0 {
            return;
        }
        let Ok(mut out) = self.outputs.try_lock() else { return };
        for (q, _) in &from.queues[..used] {
            // Never grow the list here: that would allocate.
            if out.len() < out.capacity()
                && let Some(v) = q.last()
            {
                put(&mut out, q.id.load(Relaxed), v);
            }
        }
    }

    pub fn drain_outputs(&self, mut f: impl FnMut(ParamID, f64)) {
        // Copied out first, so the audio thread is not kept waiting.
        let list: Vec<_> = lock(&self.outputs).drain(..).collect();
        list.into_iter().for_each(|(id, v)| f(id, v));
    }
}

/// Receives what the user does in the plugin's editor.
pub struct Handler(pub Arc<Link>);

impl Class for Handler {
    type Interfaces = (IComponentHandler, IComponentHandler2);
}

impl IComponentHandlerTrait for Handler {
    unsafe fn beginEdit(&self, _: ParamID) -> tresult {
        kResultOk
    }
    unsafe fn performEdit(&self, id: ParamID, value: ParamValue) -> tresult {
        if !value.is_finite() {
            return kInvalidArgument;
        }
        put(&mut lock(&self.0.edits), id, value.clamp(0.0, 1.0));
        kResultOk
    }
    unsafe fn endEdit(&self, _: ParamID) -> tresult {
        kResultOk
    }
    unsafe fn restartComponent(&self, flags: int32) -> tresult {
        // Done on the next idle: restarting inside this call upsets many plugins.
        self.0.restart.fetch_or(flags, AcqRel);
        kResultOk
    }
}

impl IComponentHandler2Trait for Handler {
    unsafe fn setDirty(&self, _: TBool) -> tresult {
        kResultOk
    }
    unsafe fn requestOpenEditor(&self, _: FIDString) -> tresult {
        kNotImplemented
    }
    unsafe fn startGroupEdit(&self) -> tresult {
        kResultOk
    }
    unsafe fn finishGroupEdit(&self) -> tresult {
        kResultOk
    }
}

/// Most parameters that can change within one block; the rest wait for the next.
const QUEUES: usize = 256;
const POINTS: usize = 16;

/// All values for one parameter within a block. Fixed size, so it never allocates.
pub struct Queue {
    id: AtomicU32,
    len: AtomicUsize,
    points: [(AtomicI32, AtomicU64); POINTS],
}

impl Queue {
    fn last(&self) -> Option<f64> {
        let n = self.len.load(Relaxed).min(POINTS);
        Some(f64::from_bits(self.points[n.checked_sub(1)?].1.load(Relaxed)))
    }
}

impl Class for Queue {
    type Interfaces = (IParamValueQueue,);
}

impl IParamValueQueueTrait for Queue {
    unsafe fn getParameterId(&self) -> ParamID {
        self.id.load(Relaxed)
    }
    unsafe fn getPointCount(&self) -> int32 {
        self.len.load(Relaxed) as int32
    }
    unsafe fn getPoint(&self, index: int32, offset: *mut int32, value: *mut ParamValue) -> tresult {
        if index < 0 || index as usize >= self.len.load(Relaxed) || offset.is_null() || value.is_null() {
            return kInvalidArgument;
        }
        let p = &self.points[index as usize];
        *offset = p.0.load(Relaxed);
        *value = f64::from_bits(p.1.load(Relaxed));
        kResultOk
    }
    unsafe fn addPoint(&self, offset: int32, value: ParamValue, index: *mut int32) -> tresult {
        // When full, the last point is replaced: the final value is what counts.
        let at = self.len.load(Relaxed).min(POINTS - 1);
        self.points[at].0.store(offset, Relaxed);
        self.points[at].1.store(value.to_bits(), Relaxed);
        self.len.store(at + 1, Relaxed);
        if !index.is_null() {
            *index = at as int32;
        }
        kResultOk
    }
}

pub struct Changes {
    queues: Vec<(ComWrapper<Queue>, ComPtr<IParamValueQueue>)>,
    used: AtomicUsize,
}

impl Class for Changes {
    type Interfaces = (IParameterChanges,);
}

impl Changes {
    pub fn new() -> Self {
        let queue = || {
            let q = ComWrapper::new(Queue {
                id: AtomicU32::new(0),
                len: AtomicUsize::new(0),
                points: std::array::from_fn(|_| (AtomicI32::new(0), AtomicU64::new(0))),
            });
            let ptr = q.to_com_ptr().expect("Queue has IParamValueQueue");
            (q, ptr)
        };
        Self { queues: (0..QUEUES).map(|_| queue()).collect(), used: AtomicUsize::new(0) }
    }

    pub fn clear(&self) {
        self.used.store(0, Relaxed);
    }

    fn push(&self, id: ParamID, value: f64) {
        // SAFETY: plain calls on our own objects.
        unsafe {
            if let Some(q) = borrowed(self.addParameterData(&id, std::ptr::null_mut())) {
                q.addPoint(0, value, std::ptr::null_mut());
            }
        }
    }
}

impl IParameterChangesTrait for Changes {
    unsafe fn getParameterCount(&self) -> int32 {
        self.used.load(Relaxed) as int32
    }
    unsafe fn getParameterData(&self, index: int32) -> *mut IParamValueQueue {
        if index < 0 || index as usize >= self.used.load(Relaxed) {
            return std::ptr::null_mut();
        }
        self.queues[index as usize].1.as_ptr()
    }
    unsafe fn addParameterData(&self, id: *const ParamID, index: *mut int32) -> *mut IParamValueQueue {
        if id.is_null() {
            return std::ptr::null_mut();
        }
        let used = self.used.load(Relaxed);
        let at = self.queues[..used].iter().position(|q| q.0.id.load(Relaxed) == *id).unwrap_or(used);
        let Some((queue, ptr)) = self.queues.get(at) else { return std::ptr::null_mut() };
        if at == used {
            queue.id.store(*id, Relaxed);
            queue.len.store(0, Relaxed);
            self.used.store(used + 1, Relaxed);
        }
        if !index.is_null() {
            *index = at as int32;
        }
        ptr.as_ptr()
    }
}

/// SimpleEQ has no notes to send.
pub struct NoEvents;

impl Class for NoEvents {
    type Interfaces = (IEventList,);
}

impl IEventListTrait for NoEvents {
    unsafe fn getEventCount(&self) -> int32 {
        0
    }
    unsafe fn getEvent(&self, _: int32, _: *mut Event) -> tresult {
        kInvalidArgument
    }
    unsafe fn addEvent(&self, _: *mut Event) -> tresult {
        kResultOk
    }
}

/// Lets the plugin resize the window it sits in.
pub struct Frame(pub HWND);

impl Class for Frame {
    type Interfaces = (IPlugFrame,);
}

impl IPlugFrameTrait for Frame {
    unsafe fn resizeView(&self, view: *mut IPlugView, size: *mut ViewRect) -> tresult {
        let (Some(view), Some(r)) = (borrowed(view), size.as_mut()) else { return kInvalidArgument };
        if r.right <= r.left || r.bottom <= r.top {
            return kInvalidArgument;
        }
        set_client_size(self.0, r.right - r.left, r.bottom - r.top);
        view.onSize(r);
        kResultOk
    }
}

/// Saved settings in memory.
#[derive(Default)]
pub struct Stream(Mutex<(Vec<u8>, usize)>);

impl Stream {
    pub fn with(data: &[u8]) -> ComPtr<IBStream> {
        ComWrapper::new(Self(Mutex::new((data.to_vec(), 0)))).to_com_ptr().expect("Stream has IBStream")
    }
    pub fn rewind(&self) {
        lock(&self.0).1 = 0;
    }
    pub fn take(&self) -> Vec<u8> {
        std::mem::take(&mut lock(&self.0).0)
    }
}

impl Class for Stream {
    type Interfaces = (IBStream,);
}

const MAX_STREAM: usize = 1 << 28;

impl IBStreamTrait for Stream {
    unsafe fn read(&self, buffer: *mut c_void, len: int32, done: *mut int32) -> tresult {
        if buffer.is_null() || len < 0 {
            return kInvalidArgument;
        }
        let mut s = lock(&self.0);
        let (data, pos) = &mut *s;
        let n = data.len().saturating_sub(*pos).min(len as usize);
        if n > 0 {
            std::ptr::copy_nonoverlapping(data.as_ptr().add(*pos), buffer.cast(), n);
        }
        *pos += n;
        if !done.is_null() {
            *done = n as int32;
        }
        kResultOk
    }
    unsafe fn write(&self, buffer: *mut c_void, len: int32, done: *mut int32) -> tresult {
        if buffer.is_null() || len < 0 {
            return kInvalidArgument;
        }
        let mut s = lock(&self.0);
        let (data, pos) = &mut *s;
        let end = *pos + len as usize;
        if end > MAX_STREAM {
            return kOutOfMemory;
        }
        if data.len() < end {
            data.resize(end, 0);
        }
        std::ptr::copy_nonoverlapping(buffer.cast(), data.as_mut_ptr().add(*pos), len as usize);
        *pos = end;
        if !done.is_null() {
            *done = len;
        }
        kResultOk
    }
    unsafe fn seek(&self, pos: int64, mode: int32, result: *mut int64) -> tresult {
        let mut s = lock(&self.0);
        let base = match mode as IBStream_::IStreamSeekMode {
            IBStream_::IStreamSeekMode_::kIBSeekSet => 0,
            IBStream_::IStreamSeekMode_::kIBSeekCur => s.1 as i64,
            IBStream_::IStreamSeekMode_::kIBSeekEnd => s.0.len() as i64,
            _ => return kInvalidArgument,
        };
        s.1 = base.saturating_add(pos).clamp(0, MAX_STREAM as i64) as usize;
        if !result.is_null() {
            *result = s.1 as i64;
        }
        kResultOk
    }
    unsafe fn tell(&self, pos: *mut int64) -> tresult {
        if pos.is_null() {
            return kInvalidArgument;
        }
        *pos = lock(&self.0).1 as i64;
        kResultOk
    }
}

pub struct HostApp;

impl Class for HostApp {
    type Interfaces = (IHostApplication,);
}

impl IHostApplicationTrait for HostApp {
    unsafe fn getName(&self, name: *mut String128) -> tresult {
        let Some(name) = name.as_mut() else { return kInvalidArgument };
        name.fill(0);
        for (d, s) in name.iter_mut().zip("SimpleEQ".encode_utf16()) {
            *d = s as _;
        }
        kResultOk
    }
    unsafe fn createInstance(&self, cid: *mut TUID, iid: *mut TUID, obj: *mut *mut c_void) -> tresult {
        if cid.is_null() || iid.is_null() || obj.is_null() {
            return kInvalidArgument;
        }
        *obj = std::ptr::null_mut();
        let (cid, iid) = (*(cid as *const [u8; 16]), *(iid as *const [u8; 16]));
        if cid == IMessage::IID && iid == IMessage::IID {
            *obj = ComWrapper::new(Message::default()).to_com_ptr::<IMessage>().expect("same class").into_raw().cast();
        } else if cid == IAttributeList::IID && iid == IAttributeList::IID {
            *obj = attributes().into_raw().cast();
        } else {
            return kNoInterface;
        }
        kResultOk
    }
}

struct Message {
    id: Mutex<CString>,
    attributes: ComPtr<IAttributeList>,
}

impl Default for Message {
    fn default() -> Self {
        Self { id: Mutex::default(), attributes: attributes() }
    }
}

// The pointers returned below stay valid until the same value is set again,
// which is what the interface promises.
impl Class for Message {
    type Interfaces = (IMessage,);
}

impl IMessageTrait for Message {
    unsafe fn getMessageID(&self) -> FIDString {
        lock(&self.id).as_ptr().cast()
    }
    unsafe fn setMessageID(&self, id: FIDString) {
        *lock(&self.id) = arg(id).map(Into::into).unwrap_or_default();
    }
    unsafe fn getAttributes(&self) -> *mut IAttributeList {
        self.attributes.as_ptr()
    }
}

enum Value {
    Int(i64),
    Float(f64),
    Text(Vec<TChar>),
    Bytes(Box<[u8]>),
}

#[derive(Default)]
struct Attributes(Mutex<HashMap<CString, Value>>);

fn attributes() -> ComPtr<IAttributeList> {
    ComWrapper::new(Attributes::default()).to_com_ptr().expect("Attributes has IAttributeList")
}

impl Attributes {
    unsafe fn set(&self, id: AttrID, value: Value) -> tresult {
        let Some(id) = arg(id) else { return kInvalidArgument };
        lock(&self.0).insert(id.into(), value);
        kResultOk
    }
    unsafe fn get(&self, id: AttrID, f: impl FnOnce(&Value) -> bool) -> tresult {
        let Some(id) = arg(id) else { return kInvalidArgument };
        if lock(&self.0).get(id).is_some_and(f) { kResultOk } else { kResultFalse }
    }
}

impl Class for Attributes {
    type Interfaces = (IAttributeList,);
}

impl IAttributeListTrait for Attributes {
    unsafe fn setInt(&self, id: AttrID, value: int64) -> tresult {
        self.set(id, Value::Int(value))
    }
    unsafe fn getInt(&self, id: AttrID, value: *mut int64) -> tresult {
        self.get(id, |v| match v {
            Value::Int(i) if !value.is_null() => {
                *value = *i;
                true
            }
            _ => false,
        })
    }
    unsafe fn setFloat(&self, id: AttrID, value: f64) -> tresult {
        self.set(id, Value::Float(value))
    }
    unsafe fn getFloat(&self, id: AttrID, value: *mut f64) -> tresult {
        self.get(id, |v| match v {
            Value::Float(f) if !value.is_null() => {
                *value = *f;
                true
            }
            _ => false,
        })
    }
    unsafe fn setString(&self, id: AttrID, string: *const TChar) -> tresult {
        if string.is_null() {
            return kInvalidArgument;
        }
        let len = (0..).take_while(|i| *string.add(*i) != 0).count();
        self.set(id, Value::Text(std::slice::from_raw_parts(string, len).to_vec()))
    }
    unsafe fn getString(&self, id: AttrID, string: *mut TChar, bytes: uint32) -> tresult {
        let room = bytes as usize / size_of::<TChar>();
        self.get(id, |v| match v {
            Value::Text(t) if !string.is_null() && room > 0 => {
                let n = t.len().min(room - 1);
                std::ptr::copy_nonoverlapping(t.as_ptr(), string, n);
                *string.add(n) = 0;
                true
            }
            _ => false,
        })
    }
    unsafe fn setBinary(&self, id: AttrID, data: *const c_void, bytes: uint32) -> tresult {
        if data.is_null() && bytes > 0 {
            return kInvalidArgument;
        }
        let bytes = if bytes == 0 { &[][..] } else { std::slice::from_raw_parts(data as *const u8, bytes as usize) };
        self.set(id, Value::Bytes(bytes.into()))
    }
    unsafe fn getBinary(&self, id: AttrID, data: *mut *const c_void, bytes: *mut uint32) -> tresult {
        self.get(id, |v| match v {
            Value::Bytes(b) if !data.is_null() && !bytes.is_null() => {
                *data = b.as_ptr().cast();
                *bytes = b.len() as uint32;
                true
            }
            _ => false,
        })
    }
}

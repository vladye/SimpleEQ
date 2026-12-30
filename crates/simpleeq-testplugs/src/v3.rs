//! The VST3 face: one effect with a separate controller and one where a single
//! object is both.
#![allow(unsafe_op_in_unsafe_fn, non_snake_case, non_upper_case_globals)]

use crate::{EDITOR_SIZE, Editor, LATENCY, NEW_LATENCY, RESIZE, SET_GAIN, VENDOR, VST3_NAME, VST3_SINGLE_NAME};
use std::cell::{Cell, RefCell};
use std::ffi::{CStr, c_void};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::Relaxed};
use vst3::Steinberg::Vst::*;
use vst3::Steinberg::*;
use vst3::{Class, ComPtr, ComRef, ComWrapper, Interface, uid};

const COMPONENT: TUID = uid(0x4D69636B, 0x65790001, 0x54657374, 0x00000001);
const CONTROLLER: TUID = uid(0x4D69636B, 0x65790001, 0x54657374, 0x00000002);
const SINGLE: TUID = uid(0x4D69636B, 0x65790001, 0x54657374, 0x00000003);

fn put_text(s: &str, to: &mut [char8]) {
    to.fill(0);
    to.iter_mut().zip(s.bytes()).for_each(|(d, b)| *d = b as _);
}

unsafe fn read_value(stream: *mut IBStream) -> Option<f64> {
    let (mut buf, mut n) = ([0u8; 8], 0);
    ComRef::from_raw(stream)?.read(buf.as_mut_ptr().cast(), 8, &mut n);
    (n == 8).then(|| f64::from_le_bytes(buf))
}

unsafe fn write_value(stream: *mut IBStream, v: f64) -> tresult {
    let (mut buf, mut n) = (v.to_le_bytes(), 0);
    ComRef::from_raw(stream).map_or(kInvalidArgument, |s| s.write(buf.as_mut_ptr().cast(), 8, &mut n))
}

struct Dsp {
    gain: AtomicU64,
    latency: AtomicU32,
    active: AtomicBool,
}

impl Dsp {
    fn new() -> Self {
        Self { gain: AtomicU64::new(0.5f64.to_bits()), latency: AtomicU32::new(0), active: AtomicBool::new(false) }
    }

    unsafe fn process(&self, d: &mut ProcessData) -> tresult {
        if let Some(changes) = ComRef::from_raw(d.inputParameterChanges) {
            for i in 0..changes.getParameterCount() {
                let q = ComRef::from_raw(changes.getParameterData(i)).expect("queue");
                let (mut at, mut v) = (0, 0.0);
                if q.getParameterId() == 0 && q.getPoint(q.getPointCount() - 1, &mut at, &mut v) == kResultOk {
                    self.gain.store(v.to_bits(), Relaxed);
                }
            }
        }
        if d.numSamples == 0 {
            return kResultOk;
        }
        assert!(!d.processContext.is_null() && (*d.processContext).sampleRate == 48_000.0);
        let gain = if self.active.load(Relaxed) { f64::from_bits(self.gain.load(Relaxed)) as f32 * 2.0 } else { 0.0 };
        let (i, o) = (&*d.inputs, &*d.outputs);
        for c in 0..2 {
            let (i, o) = (*i.__field0.channelBuffers32.add(c), *o.__field0.channelBuffers32.add(c));
            for n in 0..d.numSamples as usize {
                *o.add(n) = *i.add(n) * gain;
            }
        }
        // An output parameter, as a meter would send it.
        if let Some(out) = ComRef::from_raw(d.outputParameterChanges)
            && let Some(q) = ComRef::from_raw(out.addParameterData(&1, std::ptr::null_mut()))
        {
            q.addPoint(0, 0.25, std::ptr::null_mut());
        }
        kResultOk
    }
}

/// `IComponent` and `IAudioProcessor`, the same for both effects.
macro_rules! component {
    ($t:ty, $controller:expr) => {
        impl IComponentTrait for $t {
            unsafe fn getControllerClassId(&self, id: *mut TUID) -> tresult {
                match $controller {
                    Some(c) => {
                        *id = c;
                        kResultOk
                    }
                    None => kNotImplemented,
                }
            }
            unsafe fn setIoMode(&self, _: IoMode) -> tresult {
                kResultOk
            }
            unsafe fn getBusCount(&self, media: MediaType, _: BusDirection) -> int32 {
                (media == MediaTypes_::kAudio as MediaType) as int32
            }
            unsafe fn getBusInfo(&self, _: MediaType, dir: BusDirection, _: int32, info: *mut BusInfo) -> tresult {
                (*info).direction = dir;
                (*info).channelCount = 2;
                kResultOk
            }
            unsafe fn getRoutingInfo(&self, _: *mut RoutingInfo, _: *mut RoutingInfo) -> tresult {
                kNotImplemented
            }
            unsafe fn activateBus(&self, _: MediaType, _: BusDirection, _: int32, _: TBool) -> tresult {
                kResultOk
            }
            unsafe fn setActive(&self, on: TBool) -> tresult {
                self.dsp.active.store(on != 0, Relaxed);
                kResultOk
            }
            unsafe fn setState(&self, s: *mut IBStream) -> tresult {
                let v = read_value(s).expect("damaged settings reached the plugin");
                self.dsp.gain.store(v.to_bits(), Relaxed);
                kResultOk
            }
            unsafe fn getState(&self, s: *mut IBStream) -> tresult {
                write_value(s, f64::from_bits(self.dsp.gain.load(Relaxed)))
            }
        }
        impl IAudioProcessorTrait for $t {
            unsafe fn setBusArrangements(
                &self,
                i: *mut SpeakerArrangement,
                ni: int32,
                o: *mut SpeakerArrangement,
                no: int32,
            ) -> tresult {
                assert!(ni == 1 && no == 1 && *i == SpeakerArr::kStereo && *o == SpeakerArr::kStereo);
                kResultTrue
            }
            unsafe fn getBusArrangement(&self, _: BusDirection, _: int32, a: *mut SpeakerArrangement) -> tresult {
                *a = SpeakerArr::kStereo;
                kResultOk
            }
            unsafe fn canProcessSampleSize(&self, size: int32) -> tresult {
                if size == 0 { kResultOk } else { kResultFalse }
            }
            unsafe fn getLatencySamples(&self) -> uint32 {
                self.dsp.latency.load(Relaxed)
            }
            unsafe fn setupProcessing(&self, _: *mut ProcessSetup) -> tresult {
                assert!(!self.dsp.active.load(Relaxed), "setup while active");
                kResultOk
            }
            unsafe fn setProcessing(&self, _: TBool) -> tresult {
                kNotImplemented
            }
            unsafe fn process(&self, data: *mut ProcessData) -> tresult {
                self.dsp.process(&mut *data)
            }
            unsafe fn getTailSamples(&self) -> uint32 {
                0
            }
        }
    };
}

/// What the controller side knows. Shared with the view.
struct Panel {
    gain: Cell<f64>,
    handler: RefCell<Option<ComPtr<IComponentHandler>>>,
    host: RefCell<Option<ComPtr<IHostApplication>>>,
    peer: RefCell<Option<ComPtr<IConnectionPoint>>>,
}

impl Panel {
    fn new() -> Rc<Self> {
        Rc::new(Self {
            gain: Cell::new(0.5),
            handler: RefCell::default(),
            host: RefCell::default(),
            peer: RefCell::default(),
        })
    }

    /// Sends a number to the component through the host's message objects.
    unsafe fn send_latency(&self, frames: i64) {
        let (Some(host), Some(peer)) = (&*self.host.borrow(), &*self.peer.borrow()) else { return };
        let mut obj: *mut c_void = std::ptr::null_mut();
        let mut id: TUID = std::mem::transmute(IMessage::IID);
        let mut iid = id;
        assert_eq!(host.createInstance(&mut id, &mut iid, &mut obj), kResultOk);
        let m = ComPtr::from_raw(obj as *mut IMessage).expect("message");
        m.setMessageID(c"latency".as_ptr().cast());
        ComRef::from_raw(m.getAttributes()).expect("attributes").setInt(c"frames".as_ptr().cast(), frames);
        peer.notify(m.as_ptr());
    }
}

macro_rules! controller {
    ($t:ty) => {
        impl IEditControllerTrait for $t {
            unsafe fn setComponentState(&self, s: *mut IBStream) -> tresult {
                self.panel.gain.set(read_value(s).expect("component state"));
                self.panel.send_latency(LATENCY as i64);
                kResultOk
            }
            unsafe fn setState(&self, s: *mut IBStream) -> tresult {
                assert_eq!(read_value(s), Some(77.0), "controller state");
                kResultOk
            }
            unsafe fn getState(&self, s: *mut IBStream) -> tresult {
                write_value(s, 77.0)
            }
            unsafe fn getParameterCount(&self) -> int32 {
                1
            }
            unsafe fn getParameterInfo(&self, _: int32, _: *mut ParameterInfo) -> tresult {
                kNotImplemented
            }
            unsafe fn getParamStringByValue(&self, _: ParamID, _: f64, _: *mut String128) -> tresult {
                kNotImplemented
            }
            unsafe fn getParamValueByString(&self, _: ParamID, _: *mut TChar, _: *mut f64) -> tresult {
                kNotImplemented
            }
            unsafe fn normalizedParamToPlain(&self, _: ParamID, v: f64) -> f64 {
                v
            }
            unsafe fn plainParamToNormalized(&self, _: ParamID, v: f64) -> f64 {
                v
            }
            unsafe fn getParamNormalized(&self, _: ParamID) -> f64 {
                self.panel.gain.get()
            }
            unsafe fn setParamNormalized(&self, id: ParamID, v: f64) -> tresult {
                if id == 0 {
                    self.panel.gain.set(v);
                } else {
                    assert_eq!((id, v), (1, 0.25), "meter value");
                }
                kResultOk
            }
            unsafe fn setComponentHandler(&self, h: *mut IComponentHandler) -> tresult {
                *self.panel.handler.borrow_mut() = ComRef::from_raw(h).map(|h| h.to_com_ptr());
                kResultOk
            }
            unsafe fn createView(&self, name: FIDString) -> *mut IPlugView {
                assert_eq!(CStr::from_ptr(name.cast()), c"editor");
                let view = View {
                    panel: self.panel.clone(),
                    frame: Rc::default(),
                    size: Rc::new(Cell::new(EDITOR_SIZE)),
                    editor: RefCell::default(),
                };
                ComWrapper::new(view).to_com_ptr::<IPlugView>().expect("view").into_raw()
            }
        }
    };
}

struct View {
    panel: Rc<Panel>,
    frame: Rc<Cell<*mut IPlugFrame>>,
    size: Rc<Cell<(i32, i32)>>,
    editor: RefCell<Option<Editor>>,
}

impl Class for View {
    type Interfaces = (IPlugView,);
}

impl IPlugViewTrait for View {
    unsafe fn isPlatformTypeSupported(&self, t: FIDString) -> tresult {
        if CStr::from_ptr(t.cast()) == c"HWND" { kResultTrue } else { kResultFalse }
    }
    unsafe fn attached(&self, parent: *mut c_void, _: FIDString) -> tresult {
        let (panel, frame, me) = (self.panel.clone(), self.frame.clone(), self as *const View);
        *self.editor.borrow_mut() = Editor::open(
            parent,
            Box::new(move |msg, wp, lp| {
                let handler = panel.handler.borrow().clone().expect("handler");
                match msg {
                    SET_GAIN => {
                        let v = wp as f64 / 1000.0;
                        panel.gain.set(v);
                        handler.beginEdit(0);
                        handler.performEdit(0, v);
                        handler.endEdit(0);
                    }
                    RESIZE => {
                        let view = ComWrapper::new(Alias(me)).to_com_ptr::<IPlugView>().expect("view");
                        let mut r = ViewRect { left: 0, top: 0, right: wp as i32, bottom: lp as i32 };
                        ComRef::from_raw(frame.get()).expect("frame").resizeView(view.as_ptr(), &mut r);
                    }
                    NEW_LATENCY => {
                        panel.send_latency(wp as i64);
                        handler.restartComponent(RestartFlags_::kLatencyChanged);
                    }
                    _ => {}
                }
            }),
        );
        kResultOk
    }
    unsafe fn removed(&self) -> tresult {
        *self.editor.borrow_mut() = None;
        kResultOk
    }
    unsafe fn onWheel(&self, _: f32) -> tresult {
        kResultFalse
    }
    unsafe fn onKeyDown(&self, _: char16, _: int16, _: int16) -> tresult {
        kResultFalse
    }
    unsafe fn onKeyUp(&self, _: char16, _: int16, _: int16) -> tresult {
        kResultFalse
    }
    unsafe fn getSize(&self, r: *mut ViewRect) -> tresult {
        let (right, bottom) = self.size.get();
        *r = ViewRect { left: 0, top: 0, right, bottom };
        kResultOk
    }
    unsafe fn onSize(&self, r: *mut ViewRect) -> tresult {
        self.size.set(((*r).right, (*r).bottom));
        kResultOk
    }
    unsafe fn onFocus(&self, _: TBool) -> tresult {
        kResultOk
    }
    unsafe fn setFrame(&self, f: *mut IPlugFrame) -> tresult {
        self.frame.set(f);
        kResultOk
    }
    unsafe fn canResize(&self) -> tresult {
        kResultTrue
    }
    unsafe fn checkSizeConstraint(&self, r: *mut ViewRect) -> tresult {
        (*r).right = (*r).right.max(200);
        kResultTrue
    }
}

/// `ComWrapper` offers no way from `&self` to the interface pointer, so the
/// resize request passes this stand-in, which forwards the one call that matters.
struct Alias(*const View);

impl Class for Alias {
    type Interfaces = (IPlugView,);
}

impl IPlugViewTrait for Alias {
    unsafe fn isPlatformTypeSupported(&self, _: FIDString) -> tresult {
        kResultFalse
    }
    unsafe fn attached(&self, _: *mut c_void, _: FIDString) -> tresult {
        kResultFalse
    }
    unsafe fn removed(&self) -> tresult {
        kResultFalse
    }
    unsafe fn onWheel(&self, _: f32) -> tresult {
        kResultFalse
    }
    unsafe fn onKeyDown(&self, _: char16, _: int16, _: int16) -> tresult {
        kResultFalse
    }
    unsafe fn onKeyUp(&self, _: char16, _: int16, _: int16) -> tresult {
        kResultFalse
    }
    unsafe fn getSize(&self, r: *mut ViewRect) -> tresult {
        (*self.0).getSize(r)
    }
    unsafe fn onSize(&self, r: *mut ViewRect) -> tresult {
        (*self.0).onSize(r)
    }
    unsafe fn onFocus(&self, _: TBool) -> tresult {
        kResultFalse
    }
    unsafe fn setFrame(&self, _: *mut IPlugFrame) -> tresult {
        kResultFalse
    }
    unsafe fn canResize(&self) -> tresult {
        kResultTrue
    }
    unsafe fn checkSizeConstraint(&self, _: *mut ViewRect) -> tresult {
        kResultTrue
    }
}

struct Component {
    dsp: Dsp,
}

impl Class for Component {
    type Interfaces = (IComponent, IAudioProcessor, IConnectionPoint);
}

impl IPluginBaseTrait for Component {
    unsafe fn initialize(&self, _: *mut FUnknown) -> tresult {
        kResultOk
    }
    unsafe fn terminate(&self) -> tresult {
        assert!(!self.dsp.active.load(Relaxed), "terminated while active");
        kResultOk
    }
}

component!(Component, Some(CONTROLLER));

impl IConnectionPointTrait for Component {
    unsafe fn connect(&self, _: *mut IConnectionPoint) -> tresult {
        kResultOk
    }
    unsafe fn disconnect(&self, _: *mut IConnectionPoint) -> tresult {
        kResultOk
    }
    unsafe fn notify(&self, m: *mut IMessage) -> tresult {
        let m = ComRef::from_raw(m).expect("message");
        let mut v = 0;
        if CStr::from_ptr(m.getMessageID().cast()) == c"latency" {
            let list = ComRef::from_raw(m.getAttributes()).expect("attributes");
            assert_eq!(list.getInt(c"frames".as_ptr().cast(), &mut v), kResultOk);
            self.dsp.latency.store(v as u32, Relaxed);
        }
        kResultOk
    }
}

struct Controller {
    panel: Rc<Panel>,
}

impl Class for Controller {
    type Interfaces = (IEditController, IConnectionPoint);
}

impl IPluginBaseTrait for Controller {
    unsafe fn initialize(&self, host: *mut FUnknown) -> tresult {
        *self.panel.host.borrow_mut() = ComRef::from_raw(host).and_then(|h| h.cast());
        kResultOk
    }
    unsafe fn terminate(&self) -> tresult {
        assert!(self.panel.peer.borrow().is_none() && self.panel.handler.borrow().is_none());
        *self.panel.host.borrow_mut() = None;
        kResultOk
    }
}

controller!(Controller);

impl IConnectionPointTrait for Controller {
    unsafe fn connect(&self, other: *mut IConnectionPoint) -> tresult {
        *self.panel.peer.borrow_mut() = ComRef::from_raw(other).map(|o| o.to_com_ptr());
        kResultOk
    }
    unsafe fn disconnect(&self, _: *mut IConnectionPoint) -> tresult {
        *self.panel.peer.borrow_mut() = None;
        kResultOk
    }
    unsafe fn notify(&self, _: *mut IMessage) -> tresult {
        kResultFalse
    }
}

struct Single {
    dsp: Dsp,
    panel: Rc<Panel>,
}

impl Class for Single {
    type Interfaces = (IComponent, IAudioProcessor, IEditController);
}

impl IPluginBaseTrait for Single {
    unsafe fn initialize(&self, _: *mut FUnknown) -> tresult {
        kResultOk
    }
    unsafe fn terminate(&self) -> tresult {
        kResultOk
    }
}

component!(Single, None::<TUID>);
controller!(Single);

struct Factory;

impl Class for Factory {
    type Interfaces = (IPluginFactory, IPluginFactory2);
}

impl IPluginFactoryTrait for Factory {
    unsafe fn getFactoryInfo(&self, info: *mut PFactoryInfo) -> tresult {
        put_text(VENDOR, &mut (*info).vendor);
        kResultOk
    }
    unsafe fn countClasses(&self) -> int32 {
        3
    }
    unsafe fn getClassInfo(&self, index: int32, info: *mut PClassInfo) -> tresult {
        let (id, category, name) = match index {
            0 => (COMPONENT, "Audio Module Class", VST3_NAME),
            1 => (CONTROLLER, "Component Controller Class", VST3_NAME),
            2 => (SINGLE, "Audio Module Class", VST3_SINGLE_NAME),
            _ => return kInvalidArgument,
        };
        (*info).cid = id;
        put_text(category, &mut (*info).category);
        put_text(name, &mut (*info).name);
        kResultOk
    }
    unsafe fn createInstance(&self, cid: FIDString, iid: FIDString, obj: *mut *mut c_void) -> tresult {
        let unknown = match *(cid as *const TUID) {
            COMPONENT => ComWrapper::new(Component { dsp: Dsp::new() }).to_com_ptr::<FUnknown>(),
            CONTROLLER => ComWrapper::new(Controller { panel: Panel::new() }).to_com_ptr::<FUnknown>(),
            SINGLE => ComWrapper::new(Single { dsp: Dsp::new(), panel: Panel::new() }).to_com_ptr::<FUnknown>(),
            _ => None,
        };
        let Some(u) = unknown else { return kInvalidArgument };
        ((*(*u.as_ptr()).vtbl).queryInterface)(u.as_ptr(), iid as *const TUID, obj)
    }
}

impl IPluginFactory2Trait for Factory {
    unsafe fn getClassInfo2(&self, index: int32, info: *mut PClassInfo2) -> tresult {
        // The second effect calls itself an instrument, to test the filter.
        put_text(if index == 2 { "Instrument|Synth" } else { "Fx|Dynamics" }, &mut (*info).subCategories);
        put_text(VENDOR, &mut (*info).vendor);
        kResultOk
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn InitDll() -> bool {
    true
}

#[unsafe(no_mangle)]
pub extern "system" fn ExitDll() -> bool {
    true
}

#[unsafe(no_mangle)]
pub extern "system" fn GetPluginFactory() -> *mut IPluginFactory {
    ComWrapper::new(Factory).to_com_ptr::<IPluginFactory>().expect("factory").into_raw()
}

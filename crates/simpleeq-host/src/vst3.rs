//! VST3 effects.
#![allow(unsafe_op_in_unsafe_fn, non_snake_case, non_upper_case_globals)]

mod com;

use crate::audio::{Buffers, Slot, Unit};
use crate::library::{Library, read_exports};
use crate::window::{EditorWindow, set_client_size};
use crate::{Control, PluginInfo, blob};
use com::{Changes, Frame, Handler, HostApp, Link, Stream};
use simpleeq_core::model::PluginFormat;
use std::cell::Cell;
use std::ffi::{CStr, c_void};
use std::path::{Path, PathBuf};
use std::ptr::null_mut;
use std::sync::Arc;
use std::sync::atomic::Ordering::*;
use vst3::Steinberg::Vst::*;
use vst3::Steinberg::*;
use vst3::{ComPtr, ComRef, ComWrapper, Interface};

const EFFECT_CATEGORY: &str = "Audio Module Class";

fn chars(s: &[char8]) -> String {
    let bytes: Vec<u8> = s.iter().map(|c| *c as u8).take_while(|c| *c != 0).collect();
    String::from_utf8_lossy(&bytes).trim().to_string()
}

fn wchars(s: &[char16]) -> String {
    let units: Vec<u16> = s.iter().copied().take_while(|c| *c != 0).collect();
    String::from_utf16_lossy(&units).trim().to_string()
}

fn to_hex(id: &TUID) -> String {
    id.iter().map(|b| format!("{:02X}", *b as u8)).collect()
}

fn from_hex(s: &str) -> Option<TUID> {
    if s.len() != 32 || !s.is_ascii() {
        return None;
    }
    let mut id: TUID = [0; 16];
    for (i, b) in id.iter_mut().enumerate() {
        *b = u8::from_str_radix(&s[i * 2..i * 2 + 2], 16).ok()? as _;
    }
    Some(id)
}

/// The DLL behind a `.vst3` path, which is either that DLL or a folder around it.
pub fn binary(path: &Path) -> Option<PathBuf> {
    if path.is_file() {
        return Some(path.into());
    }
    let dir = path.join("Contents\\x86_64-win");
    let same_name = dir.join(path.file_name()?);
    if same_name.is_file() {
        return Some(same_name);
    }
    let files = std::fs::read_dir(dir).ok()?.flatten().map(|e| e.path());
    files.filter(|p| p.is_file()).find(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("vst3")))
}

/// Runs the plugin's exit function before the library is unloaded.
struct Module {
    library: Library,
}

impl Module {
    fn open(path: &Path) -> Result<Self, String> {
        let file = binary(path).ok_or("there is no 64-bit Windows version in this plugin")?;
        let exports = read_exports(&file).ok_or("this file is not a Windows plugin")?;
        if !exports.has("GetPluginFactory") {
            return Err("this file is not a VST3 plugin".into());
        }
        if !exports.x64 {
            return Err("32-bit plugins are not supported".into());
        }
        let library = Library::open(&file)?;
        // SAFETY: documented signature; the function is optional.
        unsafe {
            if let Some(init) = library.get::<unsafe extern "system" fn() -> bool>(c"InitDll")
                && !init()
            {
                return Err("the plugin refused to start".into());
            }
        }
        Ok(Self { library })
    }
}

impl Drop for Module {
    fn drop(&mut self) {
        // SAFETY: everything from the plugin has been released by now.
        unsafe {
            if let Some(exit) = self.library.get::<unsafe extern "system" fn() -> bool>(c"ExitDll") {
                exit();
            }
        }
    }
}

struct Factory {
    factory: ComPtr<IPluginFactory>,
    host: ComPtr<FUnknown>,
    _module: Module,
}

impl Factory {
    fn open(path: &Path) -> Result<Self, String> {
        let module = Module::open(path)?;
        // SAFETY: documented signature; ownership of the reference comes to us.
        let factory = unsafe {
            let get = module.library.get::<unsafe extern "system" fn() -> *mut IPluginFactory>(c"GetPluginFactory");
            get.and_then(|g| ComPtr::from_raw(g()))
        }
        .ok_or("the plugin refused to start")?;
        let host = ComWrapper::new(HostApp).to_com_ptr::<FUnknown>().expect("HostApp has FUnknown");
        if let Some(f3) = factory.cast::<IPluginFactory3>() {
            // SAFETY: `host` lives as long as the factory.
            unsafe { f3.setHostContext(host.as_ptr()) };
        }
        Ok(Self { factory, host, _module: module })
    }

    fn create<I: Interface>(&self, class: &TUID) -> Option<ComPtr<I>> {
        let mut obj: *mut c_void = null_mut();
        // SAFETY: ids are 16 bytes as required; the result carries a reference.
        unsafe {
            let ok = self.factory.createInstance(class.as_ptr() as _, I::IID.as_ptr() as _, &mut obj);
            if ok == kResultOk { ComPtr::from_raw(obj as *mut I) } else { None }
        }
    }

    fn list(&self, path: &Path) -> Vec<PluginInfo> {
        let f2 = self.factory.cast::<IPluginFactory2>();
        let f3 = self.factory.cast::<IPluginFactory3>();
        // SAFETY: zeroed is valid for these plain structures, which the plugin fills in.
        unsafe {
            let mut maker: PFactoryInfo = std::mem::zeroed();
            self.factory.getFactoryInfo(&mut maker);
            let mut out = Vec::new();
            for i in 0..self.factory.countClasses().clamp(0, 4096) {
                let mut c: PClassInfo = std::mem::zeroed();
                if self.factory.getClassInfo(i, &mut c) != kResultOk || chars(&c.category) != EFFECT_CATEGORY {
                    continue;
                }
                let (mut name, mut vendor, mut kinds) = (chars(&c.name), String::new(), String::new());
                let mut c2: PClassInfo2 = std::mem::zeroed();
                if f2.as_ref().is_some_and(|f| f.getClassInfo2(i, &mut c2) == kResultOk) {
                    vendor = chars(&c2.vendor);
                    kinds = chars(&c2.subCategories);
                }
                let mut cw: PClassInfoW = std::mem::zeroed();
                if f3.as_ref().is_some_and(|f| f.getClassInfoUnicode(i, &mut cw) == kResultOk) {
                    name = wchars(&cw.name);
                    vendor = wchars(&cw.vendor);
                }
                if vendor.is_empty() {
                    vendor = chars(&maker.vendor);
                }
                let has = |k| kinds.split('|').any(|s| s.trim() == k);
                out.push(PluginInfo {
                    format: PluginFormat::Vst3,
                    path: path.to_string_lossy().into_owned(),
                    class_id: to_hex(&c.cid),
                    name,
                    vendor,
                    is_instrument: has("Instrument") && !has("Fx"),
                });
            }
            out
        }
    }
}

pub fn probe(path: &Path) -> Result<Vec<PluginInfo>, String> {
    let list = Factory::open(path)?.list(path);
    if list.is_empty() { Err("there are no effects in this file".into()) } else { Ok(list) }
}

struct Audio {
    processor: ComPtr<IAudioProcessor>,
    link: Arc<Link>,
    buffers: Buffers,
    in_buses: Vec<AudioBusBuffers>,
    out_buses: Vec<AudioBusBuffers>,
    context: ProcessContext,
    changes_in: ComWrapper<Changes>,
    changes_out: ComWrapper<Changes>,
    ptr_in: ComPtr<IParameterChanges>,
    ptr_out: ComPtr<IParameterChanges>,
    events: ComPtr<IEventList>,
}

// SAFETY: VST3 processes on another thread by design. The bus lists point into
// `buffers`, and the parameter queues are only touched while the slot is locked.
unsafe impl Send for Audio {}

impl Audio {
    fn process(&mut self, frames: usize) -> bool {
        // Frames 0 is the documented way to hand over parameters without audio.
        let silent = frames == 0;
        let (n_in, n_out) = if silent { (0, 0) } else { (self.in_buses.len(), self.out_buses.len()) };
        self.changes_in.clear();
        self.changes_out.clear();
        self.link.take_edits(&self.changes_in);
        for b in self.in_buses.iter_mut().chain(&mut self.out_buses) {
            b.silenceFlags = 0;
        }
        let beats = self.context.projectTimeSamples as f64 / self.context.sampleRate * self.context.tempo / 60.0;
        self.context.projectTimeMusic = beats;
        self.context.barPositionMusic = (beats / 4.0).floor() * 4.0;
        self.context.continousTimeSamples = self.context.projectTimeSamples;
        let mut data = ProcessData {
            processMode: ProcessModes_::kRealtime,
            symbolicSampleSize: SymbolicSampleSizes_::kSample32,
            numSamples: frames as i32,
            numInputs: n_in as i32,
            numOutputs: n_out as i32,
            inputs: self.in_buses.as_mut_ptr(),
            outputs: self.out_buses.as_mut_ptr(),
            inputParameterChanges: self.ptr_in.as_ptr(),
            outputParameterChanges: self.ptr_out.as_ptr(),
            inputEvents: self.events.as_ptr(),
            outputEvents: self.events.as_ptr(),
            processContext: &mut self.context,
        };
        // SAFETY: everything `data` points to is owned by self and outlives the call.
        let ok = unsafe { self.processor.process(&mut data) } == kResultOk;
        self.context.projectTimeSamples += frames as i64;
        self.link.give_outputs(&self.changes_out);
        ok
    }
}

impl Unit for Audio {
    fn buffers(&mut self) -> &mut Buffers {
        &mut self.buffers
    }
    fn run(&mut self, frames: usize) -> bool {
        self.process(frames)
    }
}

pub struct Vst3 {
    slot: Arc<Slot>,
    link: Arc<Link>,
    component: ComPtr<IComponent>,
    processor: ComPtr<IAudioProcessor>,
    controller: Option<ComPtr<IEditController>>,
    /// The controller is an object of its own and not another face of the component.
    separate: bool,
    joints: Option<(ComPtr<IConnectionPoint>, ComPtr<IConnectionPoint>)>,
    view: Option<(ComPtr<IPlugView>, ComPtr<IPlugFrame>)>,
    has_editor: bool,
    active: bool,
    latency: Cell<usize>,
    sample_rate: f32,
    max_block: usize,
    class: TUID,
    // Last: unloads the library.
    _factory: Factory,
}

pub fn load(
    path: &Path,
    class_id: &str,
    sample_rate: f32,
    max_block: usize,
    state: &[&[u8]],
) -> Result<(Vst3, Arc<Slot>), String> {
    let class = from_hex(class_id).ok_or("bad VST3 class id")?;
    let factory = Factory::open(path)?;
    let component = factory.create::<IComponent>(&class).ok_or("the plugin could not be created")?;
    // SAFETY: calls follow the order of the VST3 specification, on one thread.
    unsafe {
        if component.initialize(factory.host.as_ptr()) != kResultOk {
            return Err("the plugin refused to start".into());
        }
        let Some(processor) = component.cast::<IAudioProcessor>() else {
            component.terminate();
            return Err("this plugin does not process audio".into());
        };
        let mut controller = component.cast::<IEditController>();
        let separate = controller.is_none();
        if separate {
            let mut id: TUID = [0; 16];
            if component.getControllerClassId(&mut id) == kResultOk {
                controller = factory.create::<IEditController>(&id);
            }
            if controller.as_ref().is_some_and(|c| c.initialize(factory.host.as_ptr()) != kResultOk) {
                controller = None;
            }
        }
        // From here on dropping `me` shuts everything down in the right order.
        let mut me = Vst3 {
            slot: Arc::new(Slot::new(Box::new(Idle(Buffers::new(1, 1, 1, 1, 1))))),
            link: Arc::new(Link::default()),
            component,
            processor,
            controller,
            separate,
            joints: None,
            view: None,
            has_editor: false,
            active: false,
            latency: Cell::new(0),
            sample_rate,
            max_block,
            class,
            _factory: factory,
        };
        if let Some(c) = &me.controller {
            let handler = ComWrapper::new(Handler(me.link.clone())).to_com_ptr::<IComponentHandler>();
            c.setComponentHandler(handler.expect("Handler has IComponentHandler").as_ptr());
            if separate
                && let (Some(a), Some(b)) = (me.component.cast::<IConnectionPoint>(), c.cast::<IConnectionPoint>())
            {
                a.connect(b.as_ptr());
                b.connect(a.as_ptr());
                me.joints = Some((a, b));
            }
        }
        me.restore(state)?;
        me.start()?;
        // Whether there is an editor can only be found out by asking for it.
        me.has_editor = me.create_view().is_some();
        let slot = me.slot.clone();
        Ok((me, slot))
    }
}

/// Placeholder until the real processor is running.
struct Idle(Buffers);
impl Unit for Idle {
    fn buffers(&mut self) -> &mut Buffers {
        &mut self.0
    }
    fn run(&mut self, _: usize) -> bool {
        false
    }
}

const KIND: &[u8] = b"3";

impl Vst3 {
    unsafe fn restore(&self, parts: &[&[u8]]) -> Result<(), String> {
        if !parts.is_empty() {
            let &[KIND, id, comp, ctrl] = parts else { return Err("these settings are not for a VST3 plugin".into()) };
            if from_hex(&String::from_utf8_lossy(id)) != Some(self.class) {
                return Err("these settings belong to another plugin".into());
            }
            if !comp.is_empty() {
                self.component.setState(Stream::with(comp).as_ptr());
            }
            self.sync_controller();
            if let Some(c) = self.controller.as_ref().filter(|_| !ctrl.is_empty()) {
                c.setState(Stream::with(ctrl).as_ptr());
            }
        } else {
            self.sync_controller();
        }
        Ok(())
    }

    /// Tells a separate controller what the component is set to.
    unsafe fn sync_controller(&self) {
        let Some(c) = self.controller.as_ref().filter(|_| self.separate) else { return };
        let stream = ComWrapper::new(Stream::default());
        let ptr = stream.to_com_ptr::<IBStream>().expect("Stream has IBStream");
        if self.component.getState(ptr.as_ptr()) == kResultOk {
            stream.rewind();
            c.setComponentState(ptr.as_ptr());
        }
    }

    unsafe fn bus_channels(&self, dir: BusDirection) -> Vec<usize> {
        let audio = MediaTypes_::kAudio as MediaType;
        (0..self.component.getBusCount(audio, dir).clamp(0, 32))
            .map(|i| {
                let mut arr: SpeakerArrangement = 0;
                if self.processor.getBusArrangement(dir, i, &mut arr) == kResultOk && arr != 0 {
                    return (arr.count_ones() as usize).min(64);
                }
                let mut info: BusInfo = std::mem::zeroed();
                self.component.getBusInfo(audio, dir, i, &mut info);
                info.channelCount.clamp(0, 64) as usize
            })
            .collect()
    }

    /// Configures buses, switches the plugin on and gives it to the audio thread.
    unsafe fn start(&mut self) -> Result<(), String> {
        let (dir_in, dir_out) = (BusDirections_::kInput as BusDirection, BusDirections_::kOutput as BusDirection);
        let audio = MediaTypes_::kAudio as MediaType;
        if self.processor.canProcessSampleSize(SymbolicSampleSizes_::kSample32) != kResultOk {
            return Err("this plugin cannot process 32-bit audio".into());
        }
        // Ask for stereo in and out; side chains keep what they have.
        let wish = |dir| {
            let n = self.component.getBusCount(audio, dir).clamp(0, 32);
            (0..n)
                .map(|i| {
                    let mut arr = SpeakerArr::kStereo;
                    if i > 0 {
                        self.processor.getBusArrangement(dir, i, &mut arr);
                    }
                    arr
                })
                .collect::<Vec<SpeakerArrangement>>()
        };
        let (mut ins, mut outs) = (wish(dir_in), wish(dir_out));
        self.processor.setBusArrangements(ins.as_mut_ptr(), ins.len() as i32, outs.as_mut_ptr(), outs.len() as i32);
        let (ins, outs) = (self.bus_channels(dir_in), self.bus_channels(dir_out));
        if ins.first().is_none_or(|n| *n == 0) || outs.first().is_none_or(|n| *n == 0) {
            return Err("this plugin has no audio input or output".into());
        }
        let mut setup = ProcessSetup {
            processMode: ProcessModes_::kRealtime,
            symbolicSampleSize: SymbolicSampleSizes_::kSample32,
            maxSamplesPerBlock: self.max_block as i32,
            sampleRate: self.sample_rate as f64,
        };
        if self.processor.setupProcessing(&mut setup) != kResultOk {
            return Err("the plugin does not accept this sample rate".into());
        }
        for (dir, n) in [(dir_in, ins.len()), (dir_out, outs.len())] {
            for i in 0..n {
                self.component.activateBus(audio, dir, i as i32, (i == 0) as TBool);
            }
        }
        if self.component.setActive(1) != kResultOk {
            return Err("the plugin could not be switched on".into());
        }
        self.active = true;
        // Many plugins do not implement this one, so the answer does not matter.
        self.processor.setProcessing(1);
        self.latency.set(self.processor.getLatencySamples().min(1 << 24) as usize);

        let mut buffers = Buffers::new(ins.iter().sum(), outs.iter().sum(), ins[0], outs[0], self.max_block);
        let buses = |list: &mut Vec<*mut f32>, counts: &[usize]| {
            let mut at = 0;
            counts
                .iter()
                .map(|n| {
                    // The pointer list never grows, so this stays valid.
                    let first = list.as_mut_ptr().wrapping_add(at);
                    at += n;
                    AudioBusBuffers {
                        numChannels: *n as i32,
                        silenceFlags: 0,
                        __field0: AudioBusBuffers__type0 { channelBuffers32: first },
                    }
                })
                .collect::<Vec<_>>()
        };
        let in_buses = buses(&mut buffers.ins, &ins);
        let out_buses = buses(&mut buffers.outs, &outs);
        let mut context: ProcessContext = std::mem::zeroed();
        use ProcessContext_::StatesAndFlags_::*;
        context.state =
            (kPlaying | kTempoValid | kContTimeValid | kProjectTimeMusicValid | kBarPositionValid | kTimeSigValid)
                as u32;
        context.sampleRate = self.sample_rate as f64;
        context.tempo = 120.0;
        context.timeSigNumerator = 4;
        context.timeSigDenominator = 4;
        let (changes_in, changes_out) = (ComWrapper::new(Changes::new()), ComWrapper::new(Changes::new()));
        *self.slot.lock() = Some(Box::new(Audio {
            processor: self.processor.clone(),
            link: self.link.clone(),
            buffers,
            in_buses,
            out_buses,
            context,
            ptr_in: changes_in.to_com_ptr().expect("Changes has IParameterChanges"),
            ptr_out: changes_out.to_com_ptr().expect("Changes has IParameterChanges"),
            changes_in,
            changes_out,
            events: ComWrapper::new(com::NoEvents).to_com_ptr().expect("NoEvents has IEventList"),
        }));
        Ok(())
    }

    unsafe fn stop(&mut self) {
        // Taking it out waits for the audio thread; dropping it only releases references.
        let audio = self.slot.lock().take();
        if std::mem::take(&mut self.active) {
            self.processor.setProcessing(0);
            self.component.setActive(0);
        }
        drop(audio);
    }

    fn create_view(&self) -> Option<ComPtr<IPlugView>> {
        // SAFETY: the returned view carries a reference that becomes ours.
        unsafe {
            let view = ComPtr::from_raw(self.controller.as_ref()?.createView(ViewType::kEditor))?;
            (view.isPlatformTypeSupported(kPlatformTypeHWND) == kResultTrue).then_some(view)
        }
    }

    /// Edits normally travel with the audio. When none is playing they are
    /// handed over here, so that saved settings are never behind the editor.
    fn flush_edits(&self) {
        if !self.link.has_edits() {
            return;
        }
        if let Some(unit) = self.slot.lock().as_mut() {
            unit.run(0);
        }
    }
}

impl Control for Vst3 {
    fn state(&self) -> Vec<u8> {
        self.flush_edits();
        let read = |get: &dyn Fn(*mut IBStream) -> tresult| {
            let s = ComWrapper::new(Stream::default());
            let ok = get(s.to_com_ptr::<IBStream>().expect("Stream has IBStream").as_ptr()) == kResultOk;
            if ok { s.take() } else { Vec::new() }
        };
        // SAFETY: the stream outlives each call.
        let comp = read(&|s| unsafe { self.component.getState(s) });
        let ctrl = self.controller.as_ref().filter(|_| self.separate);
        let ctrl = ctrl.map(|c| read(&|s| unsafe { c.getState(s) })).unwrap_or_default();
        blob::pack(&[KIND, to_hex(&self.class).as_bytes(), &comp, &ctrl])
    }

    fn latency(&self) -> usize {
        self.latency.get()
    }

    fn has_editor(&self) -> bool {
        self.has_editor
    }

    fn attach(&mut self, window: &EditorWindow) -> Result<(), String> {
        let view = self.create_view().ok_or("the plugin did not open its window")?;
        let hwnd = window.hwnd();
        let frame = ComWrapper::new(Frame(hwnd)).to_com_ptr::<IPlugFrame>().expect("Frame has IPlugFrame");
        // SAFETY: the window outlives the view, see `Plugin::close_editor`.
        unsafe {
            view.setFrame(frame.as_ptr());
            let scale = view.cast::<IPlugViewContentScaleSupport>();
            if let Some(s) = &scale {
                s.setContentScaleFactor(window.scale());
            }
            let size = |v: &ComPtr<IPlugView>| {
                let mut r = ViewRect { left: 0, top: 0, right: 0, bottom: 0 };
                if v.getSize(&mut r) == kResultOk && r.right > r.left && r.bottom > r.top {
                    set_client_size(hwnd, r.right - r.left, r.bottom - r.top);
                }
            };
            if view.canResize() == kResultTrue {
                let (a, b) = (view.clone(), view.clone());
                window.make_resizable(
                    Box::new(move |w, h| {
                        let mut r = ViewRect { left: 0, top: 0, right: w.max(1), bottom: h.max(1) };
                        a.checkSizeConstraint(&mut r);
                        (r.right - r.left, r.bottom - r.top)
                    }),
                    Box::new(move |w, h| {
                        b.onSize(&mut ViewRect { left: 0, top: 0, right: w, bottom: h });
                    }),
                );
            }
            size(&view);
            if view.attached(hwnd.cast(), kPlatformTypeHWND) != kResultOk {
                view.setFrame(null_mut());
                return Err("the plugin did not open its window".into());
            }
            size(&view);
            if let Some(s) = scale {
                window.on_scale(Box::new(move |f| {
                    s.setContentScaleFactor(f);
                }));
            }
        }
        self.view = Some((view, frame));
        Ok(())
    }

    fn detach(&mut self) {
        if let Some((view, _frame)) = self.view.take() {
            // SAFETY: the parent window still exists.
            unsafe {
                view.removed();
                view.setFrame(null_mut());
            }
        }
    }

    fn idle(&mut self) {
        if let Some(c) = &self.controller {
            self.link.drain_outputs(|id, value| {
                // SAFETY: main thread, as the controller requires.
                unsafe { c.setParamNormalized(id, value) };
            });
        }
        let flags = self.link.restart.swap(0, AcqRel);
        use RestartFlags_::*;
        if flags & (kReloadComponent | kIoChanged | kLatencyChanged) != 0 {
            // SAFETY: same order as at load time.
            unsafe {
                self.stop();
                if self.start().is_err() {
                    self.stop();
                }
            }
        }
    }
}

impl Drop for Vst3 {
    fn drop(&mut self) {
        self.detach();
        // SAFETY: reverse order of `load`; the references go away with the fields.
        unsafe {
            self.stop();
            if let Some((a, b)) = self.joints.take() {
                a.disconnect(b.as_ptr());
                b.disconnect(a.as_ptr());
            }
            if let Some(c) = &self.controller {
                c.setComponentHandler(null_mut());
                if self.separate {
                    c.terminate();
                }
            }
            self.component.terminate();
        }
    }
}

/// Reads a C string argument of an interface method.
unsafe fn arg<'a>(p: *const char8) -> Option<&'a CStr> {
    (!p.is_null()).then(|| CStr::from_ptr(p.cast()))
}

unsafe fn borrowed<'a, I: Interface>(p: *mut I) -> Option<ComRef<'a, I>> {
    ComRef::from_raw(p)
}

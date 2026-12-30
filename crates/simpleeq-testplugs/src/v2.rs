//! The VST2 face. The interface is written down again on purpose instead of being
//! shared with the host, so a mistake in one of the two copies shows up in the tests.
#![allow(unsafe_op_in_unsafe_fn, clippy::missing_safety_doc)]

use crate::{EDITOR_SIZE, Editor, NEW_LATENCY, RESIZE, SET_GAIN, VENDOR, VST2_NAME};
use std::ffi::c_void;
use std::ptr::null_mut;

type Dispatch = unsafe extern "C" fn(*mut AEffect, i32, i32, isize, *mut c_void, f32) -> isize;

#[repr(C)]
pub struct AEffect {
    magic: [u8; 4],
    dispatcher: Dispatch,
    process: *mut c_void,
    set_parameter: unsafe extern "C" fn(*mut AEffect, i32, f32),
    get_parameter: unsafe extern "C" fn(*mut AEffect, i32) -> f32,
    num_programs: i32,
    num_params: i32,
    num_inputs: i32,
    num_outputs: i32,
    flags: i32,
    resvd1: isize,
    resvd2: isize,
    initial_delay: i32,
    real_qualities: i32,
    off_qualities: i32,
    io_ratio: f32,
    object: *mut State,
    user: *mut c_void,
    unique_id: i32,
    version: i32,
    process_replacing: unsafe extern "C" fn(*mut AEffect, *const *const f32, *const *mut f32, i32),
    process_double: *mut c_void,
    future: [u8; 56],
}

struct State {
    gain: f32,
    host: Dispatch,
    on: bool,
    rect: [i16; 4],
    chunk: Vec<u8>,
    editor: Option<Editor>,
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn VSTPluginMain(host: Dispatch) -> *mut AEffect {
    // audioMasterVersion must work before the plugin exists.
    if host(null_mut(), 1, 0, 0, null_mut(), 0.0) < 2400 {
        return null_mut();
    }
    let state = State {
        gain: 0.5,
        host,
        on: false,
        rect: [0, 0, EDITOR_SIZE.1 as i16, EDITOR_SIZE.0 as i16],
        chunk: Vec::new(),
        editor: None,
    };
    Box::into_raw(Box::new(AEffect {
        magic: *b"PtsV",
        dispatcher,
        process: null_mut(),
        set_parameter,
        get_parameter,
        num_programs: 1,
        num_params: 1,
        num_inputs: 2,
        num_outputs: 2,
        flags: 1 | 1 << 4 | 1 << 5, // editor, processReplacing, chunks
        resvd1: 0,
        resvd2: 0,
        initial_delay: 7,
        real_qualities: 0,
        off_qualities: 0,
        io_ratio: 1.0,
        object: Box::into_raw(Box::new(state)),
        user: null_mut(),
        unique_id: 0x4D6B5432,
        version: 1,
        process_replacing,
        process_double: null_mut(),
        future: [0; 56],
    }))
}

unsafe extern "C" fn set_parameter(fx: *mut AEffect, _: i32, v: f32) {
    (*(*fx).object).gain = v;
}

unsafe extern "C" fn get_parameter(fx: *mut AEffect, _: i32) -> f32 {
    (*(*fx).object).gain
}

/// Doubles the parameter, so 0.5 leaves the sound alone. Silent unless switched on.
unsafe extern "C" fn process_replacing(fx: *mut AEffect, ins: *const *const f32, outs: *const *mut f32, n: i32) {
    let s = &*(*fx).object;
    let gain = if s.on { s.gain * 2.0 } else { 0.0 };
    for c in 0..2 {
        for i in 0..n as usize {
            *(*outs.add(c)).add(i) = *(*ins.add(c)).add(i) * gain;
        }
    }
    let time = (s.host)(fx, 7, 0, 0, null_mut(), 0.0) as *const f64;
    assert!(!time.is_null() && *time.add(1) == 48_000.0, "wrong time info");
}

unsafe extern "C" fn dispatcher(fx: *mut AEffect, op: i32, _: i32, value: isize, ptr: *mut c_void, _: f32) -> isize {
    let s = (*fx).object;
    let text = |t: &str| {
        std::ptr::copy_nonoverlapping(t.as_ptr(), ptr.cast(), t.len());
        *(ptr as *mut u8).add(t.len()) = 0;
        1
    };
    match op {
        1 => {
            drop(Box::from_raw(s));
            drop(Box::from_raw(fx));
            1
        }
        12 => {
            (*s).on = value != 0;
            1
        }
        13 => {
            *(ptr as *mut *const i16) = (&raw const (*s).rect).cast();
            1
        }
        14 => {
            (*s).editor = Editor::open(
                ptr,
                Box::new(move |msg, wp, lp| {
                    let host = (*s).host;
                    match msg {
                        SET_GAIN => {
                            let v = wp as f32 / 1000.0;
                            (*s).gain = v;
                            host(fx, 0, 0, 0, null_mut(), v);
                        }
                        RESIZE => {
                            host(fx, 15, wp as i32, lp, null_mut(), 0.0);
                        }
                        NEW_LATENCY => {
                            (*fx).initial_delay = wp as i32;
                            host(fx, 13, 0, 0, null_mut(), 0.0);
                        }
                        _ => {}
                    }
                }),
            );
            0 // like many real plugins, even though it worked
        }
        15 => {
            (*s).editor = None;
            1
        }
        23 => {
            (*s).chunk = (*s).gain.to_le_bytes().to_vec();
            *(ptr as *mut *const u8) = (*s).chunk.as_ptr();
            4
        }
        24 => {
            assert_eq!(value, 4, "damaged settings reached the plugin");
            (*s).gain = f32::from_le_bytes(*(ptr as *const [u8; 4]));
            1
        }
        45 => text(VST2_NAME),
        47 => text(VENDOR),
        _ => 0,
    }
}

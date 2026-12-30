//! SimpleEQ's audio module: a DLL that the Windows audio engine loads and runs on
//! everything a device plays. It is registered as an *endpoint effect* (EFX):
//! one instance per device, after all programs are mixed and after the effects
//! the device already had, so there is one plugin chain and nothing runs twice.

// The linker would rather see the two DLL exports marked PRIVATE; that only matters
// for programs that link to the import library, and nobody does.
#![allow(linker_messages)]

pub mod abi;
mod apo;
mod shared;

pub use apo::CLSID_SIMPLEEQ;

use abi::*;
use apo::{ALIVE, Apo};
use std::ffi::c_void;
use std::ptr::null_mut;
use std::sync::atomic::Ordering::AcqRel;

#[repr(transparent)]
struct Factory(&'static FactoryVtbl);

static FACTORY_VT: FactoryVtbl = FactoryVtbl {
    base: UnknownVtbl { query_interface: factory_query, add_ref: factory_ref, release: factory_ref },
    create: factory_create,
    lock_server: factory_lock,
};
static FACTORY: Factory = Factory(&FACTORY_VT);

unsafe extern "system" fn factory_query(this: *mut c_void, iid: *const GUID, out: *mut *mut c_void) -> HRESULT {
    if out.is_null() || iid.is_null() {
        return E_POINTER;
    }
    // SAFETY: both pointers were checked.
    unsafe {
        let known = same(&*iid, &IID_IUNKNOWN) || same(&*iid, &IID_ICLASS_FACTORY);
        *out = if known { this } else { null_mut() };
        if known { S_OK } else { E_NOINTERFACE }
    }
}

/// The factory is a static, so it needs no counting.
unsafe extern "system" fn factory_ref(_this: *mut c_void) -> u32 {
    1
}

unsafe extern "system" fn factory_create(
    _this: *mut c_void,
    outer: *mut c_void,
    iid: *const GUID,
    out: *mut *mut c_void,
) -> HRESULT {
    if out.is_null() || iid.is_null() {
        return E_POINTER;
    }
    // SAFETY: checked pointers; `outer` is null or a live object by the COM contract.
    unsafe {
        *out = null_mut();
        // An aggregating object must take the private IUnknown first.
        if !outer.is_null() && !same(&*iid, &IID_IUNKNOWN) {
            return E_NOINTERFACE;
        }
        let object = Apo::create(outer);
        let vt = &**(object as *mut *const UnknownVtbl);
        let hr = (vt.query_interface)(object, iid, out);
        (vt.release)(object);
        hr
    }
}

unsafe extern "system" fn factory_lock(_this: *mut c_void, on: i32) -> HRESULT {
    ALIVE.fetch_add(if on != 0 { 1 } else { -1 }, AcqRel);
    S_OK
}

/// # Safety
/// Called by COM with valid pointers.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn DllGetClassObject(
    clsid: *const GUID,
    iid: *const GUID,
    out: *mut *mut c_void,
) -> HRESULT {
    if out.is_null() || clsid.is_null() {
        return E_POINTER;
    }
    // SAFETY: checked pointers.
    unsafe {
        *out = null_mut();
        if !same(&*clsid, &CLSID_SIMPLEEQ) {
            return CLASS_E_CLASSNOTAVAILABLE;
        }
        factory_query((&raw const FACTORY).cast_mut().cast(), iid, out)
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn DllCanUnloadNow() -> HRESULT {
    if ALIVE.load(std::sync::atomic::Ordering::Acquire) == 0 { S_OK } else { S_FALSE }
}

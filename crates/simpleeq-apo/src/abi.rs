//! COM layouts used by the Windows audio engine, written by hand from
//! `audioenginebaseapo.h`, `audioapotypes.h` and `audiomediatype.h` (SDK 10.0.26100).

use std::ffi::c_void;
pub use windows_sys::core::{GUID, HRESULT};

pub const S_OK: HRESULT = 0;
pub const S_FALSE: HRESULT = 1;
pub const E_POINTER: HRESULT = 0x8000_4003_u32 as i32;
pub const E_NOINTERFACE: HRESULT = 0x8000_4002_u32 as i32;
pub const E_INVALIDARG: HRESULT = 0x8007_0057_u32 as i32;
pub const E_OUTOFMEMORY: HRESULT = 0x8007_000E_u32 as i32;
pub const E_UNEXPECTED: HRESULT = 0x8000_FFFF_u32 as i32;
pub const CLASS_E_CLASSNOTAVAILABLE: HRESULT = 0x8004_0111_u32 as i32;
pub const APOERR_ALREADY_INITIALIZED: HRESULT = 0x887D_0001_u32 as i32;
pub const APOERR_NOT_INITIALIZED: HRESULT = 0x887D_0002_u32 as i32;
pub const APOERR_FORMAT_NOT_SUPPORTED: HRESULT = 0x887D_0003_u32 as i32;
pub const APOERR_INVALID_APO_CLSID: HRESULT = 0x887D_0004_u32 as i32;
pub const APOERR_ALREADY_UNLOCKED: HRESULT = 0x887D_0006_u32 as i32;
pub const APOERR_NUM_CONNECTIONS_INVALID: HRESULT = 0x887D_0007_u32 as i32;
pub const APOERR_INVALID_OUTPUT_MAXFRAMECOUNT: HRESULT = 0x887D_0008_u32 as i32;
pub const APOERR_INVALID_CONNECTION_FORMAT: HRESULT = 0x887D_0009_u32 as i32;
pub const APOERR_APO_LOCKED: HRESULT = 0x887D_000A_u32 as i32;

pub const IID_IUNKNOWN: GUID = GUID::from_u128(0x00000000_0000_0000_C000_000000000046);
pub const IID_ICLASS_FACTORY: GUID = GUID::from_u128(0x00000001_0000_0000_C000_000000000046);
pub const IID_APO: GUID = GUID::from_u128(0xFD7F2B29_24D0_4B5C_B177_592C39F9CA10);
pub const IID_APO_RT: GUID = GUID::from_u128(0x9E1D6A6D_DDBC_4E95_A4C7_AD64BA37846C);
pub const IID_APO_CONFIG: GUID = GUID::from_u128(0x0E5ED805_ABA6_49C3_8F9A_2B8C889C4FA8);
pub const IID_EFFECTS: GUID = GUID::from_u128(0x5FA00F27_ADD6_499A_8A9D_6B98521FA75B);
pub const IID_EFFECTS2: GUID = GUID::from_u128(0xBAFE99D2_7436_44CE_9E0E_4D89AFBFFF56);
pub const SUBTYPE_FLOAT: GUID = GUID::from_u128(0x00000003_0000_0010_8000_00AA00389B71);
pub const EFFECT_TYPE_EQUALIZER: GUID = GUID::from_u128(0x6F64ADC3_8211_11E2_8C70_2C27D7F001FA);

pub const BUFFER_INVALID: u32 = 0;
pub const BUFFER_VALID: u32 = 1;
pub const BUFFER_SILENT: u32 = 2;
/// INPLACE plus "rate, channels and sample size of input and output must match".
pub const APO_FLAGS: u32 = 0xF;

pub fn same(a: &GUID, b: &GUID) -> bool {
    a.data1 == b.data1 && a.data2 == b.data2 && a.data3 == b.data3 && a.data4 == b.data4
}

#[repr(C)]
pub struct UnknownVtbl {
    pub query_interface: unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> HRESULT,
    pub add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
    pub release: unsafe extern "system" fn(*mut c_void) -> u32,
}

#[repr(C)]
pub struct ApoVtbl {
    pub base: UnknownVtbl,
    pub reset: unsafe extern "system" fn(*mut c_void) -> HRESULT,
    pub get_latency: unsafe extern "system" fn(*mut c_void, *mut i64) -> HRESULT,
    pub get_registration: unsafe extern "system" fn(*mut c_void, *mut *mut RegProperties) -> HRESULT,
    pub initialize: unsafe extern "system" fn(*mut c_void, u32, *const u8) -> HRESULT,
    pub is_input_ok: FormatFn,
    pub is_output_ok: FormatFn,
    pub input_channels: unsafe extern "system" fn(*mut c_void, *mut u32) -> HRESULT,
}

/// (this, opposite format, requested format, supported format)
pub type FormatFn = unsafe extern "system" fn(*mut c_void, *mut c_void, *mut c_void, *mut *mut c_void) -> HRESULT;

#[repr(C)]
pub struct RtVtbl {
    pub base: UnknownVtbl,
    pub process: unsafe extern "system" fn(
        *mut c_void,
        u32,
        *const *const ConnectionProperty,
        u32,
        *const *mut ConnectionProperty,
    ),
    pub input_frames: unsafe extern "system" fn(*mut c_void, u32) -> u32,
    pub output_frames: unsafe extern "system" fn(*mut c_void, u32) -> u32,
}

#[repr(C)]
pub struct ConfigVtbl {
    pub base: UnknownVtbl,
    pub lock: unsafe extern "system" fn(
        *mut c_void,
        u32,
        *const *const ConnectionDescriptor,
        u32,
        *const *const ConnectionDescriptor,
    ) -> HRESULT,
    pub unlock: unsafe extern "system" fn(*mut c_void) -> HRESULT,
}

#[repr(C)]
pub struct EffectsVtbl {
    pub base: UnknownVtbl,
    pub effects_list: unsafe extern "system" fn(*mut c_void, *mut *mut GUID, *mut u32, *mut c_void) -> HRESULT,
}

#[repr(C)]
pub struct FactoryVtbl {
    pub base: UnknownVtbl,
    pub create: unsafe extern "system" fn(*mut c_void, *mut c_void, *const GUID, *mut *mut c_void) -> HRESULT,
    pub lock_server: unsafe extern "system" fn(*mut c_void, i32) -> HRESULT,
}

#[repr(C)]
pub struct MediaTypeVtbl {
    pub base: UnknownVtbl,
    pub is_compressed: unsafe extern "system" fn(*mut c_void, *mut i32) -> HRESULT,
    pub is_equal: unsafe extern "system" fn(*mut c_void, *mut c_void, *mut u32) -> HRESULT,
    pub audio_format: unsafe extern "system" fn(*mut c_void) -> *const c_void,
    pub uncompressed: unsafe extern "system" fn(*mut c_void, *mut UncompressedFormat) -> HRESULT,
}

/// The part of `IPropertyStore` that is needed here.
#[repr(C)]
pub struct PropertyStoreVtbl {
    pub base: UnknownVtbl,
    pub get_count: unsafe extern "system" fn(*mut c_void, *mut u32) -> HRESULT,
    pub get_at: unsafe extern "system" fn(*mut c_void, u32, *mut c_void) -> HRESULT,
    pub get_value: unsafe extern "system" fn(*mut c_void, *const PropertyKey, *mut c_void) -> HRESULT,
}

#[repr(C)]
pub struct PropertyKey {
    pub fmtid: GUID,
    pub pid: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct UncompressedFormat {
    pub subtype: GUID,
    pub channels: u32,
    pub bytes_per_sample: u32,
    pub valid_bits: u32,
    pub sample_rate: f32,
    pub channel_mask: u32,
}

#[repr(C)]
pub struct ConnectionDescriptor {
    pub kind: i32,
    pub buffer: usize,
    pub max_frames: u32,
    pub format: *mut c_void,
    pub signature: u32,
}

#[repr(C)]
pub struct ConnectionProperty {
    pub buffer: usize,
    pub frames: u32,
    pub flags: u32,
    pub signature: u32,
}

#[repr(C)]
pub struct RegProperties {
    pub clsid: GUID,
    pub flags: u32,
    pub name: [u16; 256],
    pub copyright: [u16; 256],
    pub major: u32,
    pub minor: u32,
    pub min_inputs: u32,
    pub max_inputs: u32,
    pub min_outputs: u32,
    pub max_outputs: u32,
    pub max_instances: u32,
    pub interface_count: u32,
    pub interfaces: [GUID; 1],
}

/// Common start of APOInitSystemEffects, ...2 and ...3.
#[repr(C)]
pub struct InitData {
    pub size: u32,
    pub clsid: GUID,
    pub endpoint_properties: *mut c_void,
}

/// Size of `APOInitBaseStruct`, the shortest init data there is.
pub const INIT_BASE_SIZE: usize = 20;

// The sizes a C compiler gives these structures on x64.
const _: () = {
    assert!(size_of::<ApoVtbl>() == 10 * 8);
    assert!(size_of::<RtVtbl>() == 6 * 8);
    assert!(size_of::<ConfigVtbl>() == 5 * 8);
    assert!(size_of::<EffectsVtbl>() == 4 * 8);
    assert!(size_of::<MediaTypeVtbl>() == 7 * 8);
    assert!(size_of::<UncompressedFormat>() == 36);
    assert!(size_of::<ConnectionDescriptor>() == 40);
    assert!(size_of::<ConnectionProperty>() == 24);
    assert!(size_of::<RegProperties>() == 1092);
    assert!(size_of::<InitData>() == 32);
};

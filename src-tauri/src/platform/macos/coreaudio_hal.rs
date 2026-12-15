//! Core Audio HAL 属性读取的最小 FFI 面（macOS 平台层共用）。
//!
//! 类型与常量对齐 `AudioHardware.h`；只放「读属性」这一组自古存在、可强链接的 API。
//! 系统音频采集（[`super::system_audio_tap`]）与输出设备查询（[`super::audio_output`]）
//! 共用这里，不各写一份。

use core_foundation::base::TCFType;
use core_foundation::string::{CFString, CFStringRef};
use std::ffi::c_void;

pub(crate) type AudioObjectId = u32;
pub(crate) type OsStatus = i32;

/// `kAudioObjectSystemObject`。
pub(crate) const SYSTEM_OBJECT: AudioObjectId = 1;

pub(crate) const fn fourcc(b: &[u8; 4]) -> u32 {
    u32::from_be_bytes(*b)
}

#[repr(C)]
pub(crate) struct AudioObjectPropertyAddress {
    pub(crate) selector: u32,
    pub(crate) scope: u32,
    pub(crate) element: u32,
}

impl AudioObjectPropertyAddress {
    /// 全局作用域 + 主元素（本模块用到的属性全部如此）。
    pub(crate) const fn global(selector: u32) -> Self {
        Self {
            selector,
            scope: fourcc(b"glob"), // kAudioObjectPropertyScopeGlobal
            element: 0,             // kAudioObjectPropertyElementMain
        }
    }

    /// 输出作用域 + 主元素。
    #[cfg(feature = "voice-clone")]
    pub(crate) const fn output(selector: u32) -> Self {
        Self {
            selector,
            scope: fourcc(b"outp"), // kAudioObjectPropertyScopeOutput
            element: 0,
        }
    }
}

#[link(name = "CoreAudio", kind = "framework")]
extern "C-unwind" {
    fn AudioObjectGetPropertyData(
        object: AudioObjectId,
        address: *const AudioObjectPropertyAddress,
        qualifier_size: u32,
        qualifier: *const c_void,
        io_size: *mut u32,
        out_data: *mut c_void,
    ) -> OsStatus;
    fn AudioObjectGetPropertyDataSize(
        object: AudioObjectId,
        address: *const AudioObjectPropertyAddress,
        qualifier_size: u32,
        qualifier: *const c_void,
        out_size: *mut u32,
    ) -> OsStatus;
}

/// 读定长 POD 属性。
pub(crate) fn get_prop<T: Copy + Default>(
    object: AudioObjectId,
    addr: &AudioObjectPropertyAddress,
) -> Result<T, OsStatus> {
    let mut value = T::default();
    let mut size = u32::try_from(std::mem::size_of::<T>()).unwrap_or(0);
    // Safety：out 缓冲为 T 大小；HAL 按 io_size 写入。
    let status = unsafe {
        AudioObjectGetPropertyData(
            object,
            addr,
            0,
            std::ptr::null(),
            &raw mut size,
            (&raw mut value).cast::<c_void>(),
        )
    };
    if status != 0 {
        return Err(status);
    }
    Ok(value)
}

/// 读 CFString 属性（全局作用域；Core Audio create 规则：调用方持有释放责任）。
pub(crate) fn read_cfstring_prop(
    object: AudioObjectId,
    selector: u32,
) -> Result<CFString, OsStatus> {
    let addr = AudioObjectPropertyAddress::global(selector);
    let mut string_ref: CFStringRef = std::ptr::null();
    let mut size = u32::try_from(std::mem::size_of::<CFStringRef>()).unwrap_or(0);
    // Safety：out 缓冲为 CFStringRef 大小。
    let status = unsafe {
        AudioObjectGetPropertyData(
            object,
            &addr,
            0,
            std::ptr::null(),
            &raw mut size,
            (&raw mut string_ref).cast::<c_void>(),
        )
    };
    if status != 0 || string_ref.is_null() {
        return Err(if status != 0 { status } else { -1 });
    }
    // Safety：create 规则返回 +1 引用，wrap_under_create_rule 接管释放。
    Ok(unsafe { CFString::wrap_under_create_rule(string_ref) })
}

/// 读变长属性到 8 字节对齐的存储（`AudioBufferList` / 流对象数组等含指针的 C 结构）。
///
/// 返回 `Vec<u64>` 而非 `Vec<u8>` 是为了对齐：`AudioBuffer` 含裸指针，按 `u8` 缓冲起头
/// 转指针是未定义行为的经典写法。
pub(crate) fn get_prop_var(
    object: AudioObjectId,
    addr: &AudioObjectPropertyAddress,
) -> Result<(Vec<u64>, usize), OsStatus> {
    let mut size: u32 = 0;
    // Safety：仅查询长度，不写出参缓冲。
    let status =
        unsafe { AudioObjectGetPropertyDataSize(object, addr, 0, std::ptr::null(), &raw mut size) };
    if status != 0 {
        return Err(status);
    }
    let bytes = size as usize;
    let mut storage = vec![0u64; bytes.div_ceil(std::mem::size_of::<u64>()).max(1)];
    // Safety：out 缓冲不小于 HAL 报告的长度，且 8 字节对齐。
    let status = unsafe {
        AudioObjectGetPropertyData(
            object,
            addr,
            0,
            std::ptr::null(),
            &raw mut size,
            storage.as_mut_ptr().cast::<c_void>(),
        )
    };
    if status != 0 {
        return Err(status);
    }
    Ok((storage, bytes))
}

/// 读 `AudioObjectID` 数组属性（设备列表、流列表）。
pub(crate) fn get_object_list(
    object: AudioObjectId,
    addr: &AudioObjectPropertyAddress,
) -> Result<Vec<AudioObjectId>, OsStatus> {
    let (storage, bytes) = get_prop_var(object, addr)?;
    let count = bytes / std::mem::size_of::<AudioObjectId>();
    // Safety：HAL 按 AudioObjectID 数组写入，长度取自其自报字节数；存储 8 字节对齐。
    let ids =
        unsafe { std::slice::from_raw_parts(storage.as_ptr().cast::<AudioObjectId>(), count) };
    Ok(ids.to_vec())
}

/// 读带限定符的 POD 属性（如以 PID 为限定符换进程对象）。返回 `OSStatus`。
pub(crate) fn get_prop_with_qualifier<Q: Copy, T: Copy>(
    object: AudioObjectId,
    addr: &AudioObjectPropertyAddress,
    qualifier: &Q,
    size: &mut u32,
    out: &mut T,
) -> OsStatus {
    // Safety：限定符与出参都是调用方给的定长 POD；HAL 按 size 写入不超过 T 的大小。
    unsafe {
        AudioObjectGetPropertyData(
            object,
            addr,
            u32::try_from(std::mem::size_of::<Q>()).unwrap_or(0),
            std::ptr::from_ref(qualifier).cast::<c_void>(),
            size,
            std::ptr::from_mut(out).cast::<c_void>(),
        )
    }
}

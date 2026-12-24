//! The shader compiler Windows ships, `d3dcompiler_47.dll`: the one wgpu uses.
//!
//! A tier R crate reaches `windows` only through wgpu (ADR-0081), which exports nothing of
//! its compiler, so the one function and the two methods called here are declared by hand.

use std::{
    ffi::{CStr, CString, c_char, c_void},
    ptr::{self, NonNull},
    sync::OnceLock,
};

use super::hlsl::Hlsl;

/// `D3DCOMPILE_ENABLE_STRICTNESS`, as wgpu asks. A debug build of wgpu asks for no optimization
/// and for debug information besides; bytecode is compiled once and drawn with for many runs, so
/// every build has it optimized.
const FLAGS: u32 = 1 << 11;

/// `LOAD_LIBRARY_SEARCH_SYSTEM32`: a file beside the application is not taken for the system's.
const FROM_SYSTEM: u32 = 0x800;

/// `D3DCompile` of `d3dcompiler.h`.
type D3DCompile = unsafe extern "system" fn(
    source: *const c_void,
    source_len: usize,
    source_name: *const c_char,
    defines: *const c_void,
    include: *mut c_void,
    entry_point: *const c_char,
    target: *const c_char,
    flags: u32,
    effect_flags: u32,
    code: *mut *mut RawBlob,
    errors: *mut *mut RawBlob,
) -> i32;

#[link(name = "kernel32")]
#[expect(unsafe_code, reason = "declares the loader functions of kernel32")]
unsafe extern "system" {
    fn LoadLibraryExW(name: *const u16, file: *mut c_void, flags: u32) -> *mut c_void;
    fn GetProcAddress(
        library: *mut c_void,
        name: *const c_char,
    ) -> Option<unsafe extern "system" fn() -> isize>;
}

/// An `ID3DBlob` as C sees it: a pointer to its functions.
#[repr(C)]
struct RawBlob {
    functions: NonNull<BlobFunctions>,
}

/// The functions of `ID3DBlob`, in the order `d3dcommon.h` declares them.
#[repr(C)]
struct BlobFunctions {
    query_interface: *const c_void,
    add_ref: *const c_void,
    release: unsafe extern "system" fn(*mut RawBlob) -> u32,
    buffer_pointer: unsafe extern "system" fn(*mut RawBlob) -> *const u8,
    buffer_size: unsafe extern "system" fn(*mut RawBlob) -> usize,
}

/// A blob the compiler answered with, released with this.
struct Blob(NonNull<RawBlob>);

#[expect(unsafe_code, reason = "calls the methods of a COM object")]
impl Blob {
    fn bytes(&self) -> &[u8] {
        // SAFETY: the compiler made the object and this holds its one reference, so it and its
        // table of functions live; a blob's buffer lives and stays as it is until its release,
        // and it is as long as the blob says.
        unsafe {
            let functions = self.0.as_ref().functions.as_ref();
            let start = (functions.buffer_pointer)(self.0.as_ptr());
            let len = (functions.buffer_size)(self.0.as_ptr());
            if start.is_null() {
                return &[];
            }
            std::slice::from_raw_parts(start, len)
        }
    }
}

#[expect(unsafe_code, reason = "calls a method of a COM object")]
impl Drop for Blob {
    fn drop(&mut self) {
        // SAFETY: the object lives until this, its one reference, is given back.
        unsafe { (self.0.as_ref().functions.as_ref().release)(self.0.as_ptr()) };
    }
}

/// Compiles `hlsl` to the bytecode Direct3D 12 creates a pipeline from.
pub(crate) fn compile(hlsl: &Hlsl) -> Result<Box<[u8]>, String> {
    static COMPILER: OnceLock<Option<D3DCompile>> = OnceLock::new();
    let compiler = COMPILER
        .get_or_init(load)
        .ok_or("the system has no d3dcompiler_47.dll")?;
    let c_text = |text: &str| CString::new(text).map_err(|error| error.to_string());
    let entry_point = c_text(&hlsl.entry_point)?;
    let profile = c_text(&hlsl.profile)?;
    let (result, code, errors) = call(compiler, &hlsl.source, &entry_point, &profile);
    match code {
        Some(code) if result >= 0 => Ok(code.bytes().into()),
        _ => Err(errors.map_or_else(
            || format!("D3DCompile answered {result:#010x}"),
            |errors| String::from_utf8_lossy(errors.bytes()).into_owned(),
        )),
    }
}

/// What the compiler answers, its code and its messages.
#[expect(unsafe_code, reason = "calls the system's shader compiler")]
fn call(
    compiler: D3DCompile,
    source: &str,
    entry_point: &CStr,
    profile: &CStr,
) -> (i32, Option<Blob>, Option<Blob>) {
    let mut code = ptr::null_mut();
    let mut errors = ptr::null_mut();
    // SAFETY: `compiler` is `D3DCompile`, which any thread may call. The source is given with
    // its length, the two names end with a zero byte, and what is optional is null. Each of the
    // two answers is null or a blob whose one reference is the caller's.
    let result = unsafe {
        compiler(
            source.as_ptr().cast(),
            source.len(),
            ptr::null(),
            ptr::null(),
            ptr::null_mut(),
            entry_point.as_ptr(),
            profile.as_ptr(),
            FLAGS,
            0,
            &raw mut code,
            &raw mut errors,
        )
    };
    (
        result,
        NonNull::new(code).map(Blob),
        NonNull::new(errors).map(Blob),
    )
}

/// `D3DCompile` of the system's library, which stays loaded.
#[expect(
    unsafe_code,
    reason = "loads a system library and takes a function of it"
)]
fn load() -> Option<D3DCompile> {
    let name: Vec<u16> = "d3dcompiler_47.dll\0".encode_utf16().collect();
    // SAFETY: the name ends with a zero, and the file handle is reserved and null. The library
    // is the system's, whose entry point has no conditions.
    let library = unsafe { LoadLibraryExW(name.as_ptr(), ptr::null_mut(), FROM_SYSTEM) };
    if library.is_null() {
        return None;
    }
    // SAFETY: the library is loaded, and the name ends with a zero.
    let function = unsafe { GetProcAddress(library, c"D3DCompile".as_ptr()) }?;
    // SAFETY: `D3DCompile` of version 47 has this signature (`d3dcompiler.h`), and the library
    // is never unloaded.
    Some(unsafe {
        std::mem::transmute::<unsafe extern "system" fn() -> isize, D3DCompile>(function)
    })
}

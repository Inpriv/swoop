//! Loading libraries GNOME always has, without making other desktops need them.

use anyhow::{bail, Result};
use std::ffi::{c_void, CStr};

pub struct Lib(*mut c_void);

impl Lib {
    pub fn open(name: &CStr) -> Result<Self> {
        // SAFETY: a valid C string; the library's own initialisers are trusted.
        let h = unsafe { libc::dlopen(name.as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL) };
        if h.is_null() {
            bail!("{} is missing", name.to_string_lossy());
        }
        Ok(Self(h))
    }

    /// # Safety
    /// `T` must be the function pointer type the symbol really has.
    pub unsafe fn get<T: Copy>(&self, name: &CStr) -> Result<T> {
        const { assert!(size_of::<T>() == size_of::<*mut c_void>()) };
        let p = libc::dlsym(self.0, name.as_ptr());
        if p.is_null() {
            bail!("{} was not found", name.to_string_lossy());
        }
        Ok(std::mem::transmute_copy(&p))
    }
}

/// Declares a struct of C functions and a `load` that fills it from a library.
macro_rules! c_functions {
    ($name:ident, $lib:literal, { $($f:ident: fn($($a:ty),*) $(-> $r:ty)?;)* }) => {
        #[allow(non_snake_case)]
        struct $name { $($f: unsafe extern "C" fn($($a),*) $(-> $r)?,)* }
        impl $name {
            /// Loaded once and kept for the life of the process.
            fn load() -> anyhow::Result<&'static Self> {
                static ONCE: std::sync::OnceLock<Result<$name, String>> = std::sync::OnceLock::new();
                ONCE.get_or_init(|| {
                    let l = $crate::desktop::gnome::dl::Lib::open($lib).map_err(|e| e.to_string())?;
                    let v = $name {
                        // SAFETY: the types are written from the library's headers.
                        $($f: unsafe { l.get(const {
                            match std::ffi::CStr::from_bytes_with_nul(concat!(stringify!($f), "\0").as_bytes()) { Ok(c) => c, Err(_) => panic!() }
                        }) }.map_err(|e| e.to_string())?,)*
                    };
                    Ok(v)
                })
                .as_ref()
                .map_err(|e| anyhow::anyhow!("{e}"))
            }
        }
    };
}
pub(super) use c_functions;

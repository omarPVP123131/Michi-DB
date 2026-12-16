use std::ffi::CStr;
use std::os::raw::c_char;
use std::path::Path;
use std::ptr;

use michi_storage::{Lsm, LsmConfig};

pub const MICHI_OK: i32 = 0;
pub const MICHI_NOT_FOUND: i32 = 1;
pub const MICHI_ERR_NULL: i32 = -1;
pub const MICHI_ERR_IO: i32 = -2;
pub const MICHI_ERR_UTF8: i32 = -3;

pub struct MichiDb {
    lsm: Lsm,
}

#[no_mangle]
pub extern "C" fn michi_abi_version() -> u32 {
    1
}

#[no_mangle]
pub unsafe extern "C" fn michi_open(dir_cstr: *const c_char) -> *mut MichiDb {
    if dir_cstr.is_null() {
        return ptr::null_mut();
    }
    let cstr = CStr::from_ptr(dir_cstr);
    let path_str = match cstr.to_str() {
        Ok(s) => s,
        Err(_) => return ptr::null_mut(),
    };
    let lsm = match Lsm::open(Path::new(path_str), LsmConfig::default()) {
        Ok(l) => l,
        Err(_) => return ptr::null_mut(),
    };
    Box::into_raw(Box::new(MichiDb { lsm }))
}

#[no_mangle]
pub unsafe extern "C" fn michi_close(db: *mut MichiDb) {
    if !db.is_null() {
        let _ = Box::from_raw(db);
    }
}

#[no_mangle]
pub unsafe extern "C" fn michi_put(
    db: *mut MichiDb,
    key: *const u8,
    klen: usize,
    val: *const u8,
    vlen: usize,
) -> i32 {
    if db.is_null() || (klen > 0 && key.is_null()) || (vlen > 0 && val.is_null()) {
        return MICHI_ERR_NULL;
    }
    let k = if klen == 0 {
        &[][..]
    } else {
        std::slice::from_raw_parts(key, klen)
    };
    let v = if vlen == 0 {
        &[][..]
    } else {
        std::slice::from_raw_parts(val, vlen)
    };
    match (*db).lsm.put(k.to_vec(), v.to_vec()) {
        Ok(_) => MICHI_OK,
        Err(_) => MICHI_ERR_IO,
    }
}

#[no_mangle]
pub unsafe extern "C" fn michi_get(
    db: *mut MichiDb,
    key: *const u8,
    klen: usize,
    out_val: *mut *mut u8,
    out_len: *mut usize,
) -> i32 {
    if db.is_null() || (klen > 0 && key.is_null()) || out_val.is_null() || out_len.is_null() {
        return MICHI_ERR_NULL;
    }
    let k = if klen == 0 {
        &[][..]
    } else {
        std::slice::from_raw_parts(key, klen)
    };
    match (*db).lsm.get(k) {
        Ok(Some(v)) => {
            let len = v.len();
            if len == 0 {
                *out_val = ptr::null_mut();
                *out_len = 0;
            } else {
                let boxed = v.into_boxed_slice();
                let raw = Box::into_raw(boxed) as *mut u8;
                *out_val = raw;
                *out_len = len;
            }
            MICHI_OK
        }
        Ok(None) => {
            *out_val = ptr::null_mut();
            *out_len = 0;
            MICHI_NOT_FOUND
        }
        Err(_) => MICHI_ERR_IO,
    }
}

#[no_mangle]
pub unsafe extern "C" fn michi_delete(db: *mut MichiDb, key: *const u8, klen: usize) -> i32 {
    if db.is_null() || (klen > 0 && key.is_null()) {
        return MICHI_ERR_NULL;
    }
    let k = if klen == 0 {
        &[][..]
    } else {
        std::slice::from_raw_parts(key, klen)
    };
    match (*db).lsm.delete(k.to_vec()) {
        Ok(_) => MICHI_OK,
        Err(_) => MICHI_ERR_IO,
    }
}

#[no_mangle]
pub unsafe extern "C" fn michi_flush(db: *mut MichiDb) -> i32 {
    if db.is_null() {
        return MICHI_ERR_NULL;
    }
    match (*db).lsm.flush() {
        Ok(()) => MICHI_OK,
        Err(_) => MICHI_ERR_IO,
    }
}

#[no_mangle]
pub unsafe extern "C" fn michi_free(ptr_val: *mut u8, len: usize) {
    if !ptr_val.is_null() && len > 0 {
        let slice_ptr = ptr::slice_from_raw_parts_mut(ptr_val, len);
        let _ = Box::from_raw(slice_ptr);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::CString;

    #[test]
    fn c_abi_full_lifecycle_persists_across_reopen() {
        let mut dir = std::env::temp_dir();
        dir.push(format!("michi-embed-unit-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let cdir = CString::new(dir.to_str().unwrap()).unwrap();

        unsafe {
            assert_eq!(michi_abi_version(), 1);
            let db = michi_open(cdir.as_ptr());
            assert!(!db.is_null());

            let k1 = b"user:1";
            let v1 = b"ada-lovelace";
            assert_eq!(michi_put(db, k1.as_ptr(), k1.len(), v1.as_ptr(), v1.len()), MICHI_OK);

            let k2 = b"user:2";
            let v2 = b"grace-hopper";
            assert_eq!(michi_put(db, k2.as_ptr(), k2.len(), v2.as_ptr(), v2.len()), MICHI_OK);
            assert_eq!(michi_delete(db, k2.as_ptr(), k2.len()), MICHI_OK);
            assert_eq!(michi_flush(db), MICHI_OK);
            michi_close(db);

            let db2 = michi_open(cdir.as_ptr());
            assert!(!db2.is_null());
            let mut out_ptr: *mut u8 = ptr::null_mut();
            let mut out_len: usize = 0;
            assert_eq!(
                michi_get(db2, k1.as_ptr(), k1.len(), &mut out_ptr, &mut out_len),
                MICHI_OK
            );
            let got = std::slice::from_raw_parts(out_ptr, out_len);
            assert_eq!(got, v1);
            michi_free(out_ptr, out_len);

            assert_eq!(
                michi_get(db2, k2.as_ptr(), k2.len(), &mut out_ptr, &mut out_len),
                MICHI_NOT_FOUND
            );
            michi_close(db2);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}

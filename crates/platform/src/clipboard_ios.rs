//! Shared iOS MIME clipboard provider (`UIPasteboard` + `UniformTypeIdentifiers`).
unsafe extern "C" {
    fn graffitty_ios_clipboard_write(
        mimes: *const *const std::ffi::c_char,
        datas: *const *const u8,
        sizes: *const usize,
        count: usize,
    ) -> bool;
    fn graffitty_ios_clipboard_get(mime: *const std::ffi::c_char, size: *mut usize) -> *mut u8;
    fn graffitty_ios_clipboard_free(data: *mut std::ffi::c_void);
}

pub fn get(mime: &str) -> Option<Vec<u8>> {
    let name = std::ffi::CString::new(mime).ok()?;
    let mut size = 0;
    unsafe {
        let ptr = graffitty_ios_clipboard_get(name.as_ptr(), &mut size);
        if ptr.is_null() {
            return None;
        }
        let bytes = std::slice::from_raw_parts(ptr, size).to_vec();
        graffitty_ios_clipboard_free(ptr.cast());
        Some(bytes)
    }
}

pub fn write(data: &crate::clipboard_core::Data) -> bool {
    let names: Option<Vec<_>> = data
        .keys()
        .map(|mime| std::ffi::CString::new(mime.as_str()).ok())
        .collect();
    let Some(names) = names else {
        return false;
    };
    let mime_ptrs: Vec<*const std::ffi::c_char> = names.iter().map(|s| s.as_ptr()).collect();
    let data_ptrs: Vec<*const u8> = data.values().map(|v| v.as_ptr()).collect();
    let sizes: Vec<usize> = data.values().map(|v| v.len()).collect();
    unsafe {
        graffitty_ios_clipboard_write(
            mime_ptrs.as_ptr(),
            data_ptrs.as_ptr(),
            sizes.as_ptr(),
            mime_ptrs.len(),
        )
    }
}

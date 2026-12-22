//! Small GVariant helpers.

use glib::Variant;

/// One entry of an a{sv} dictionary, unboxed.
pub(crate) fn lookup(dict: &Variant, key: &str) -> Option<Variant> {
    use glib::translate::*;
    if !dict.type_().as_str().starts_with("a{") {
        return None;
    }
    unsafe {
        from_glib_full(glib::ffi::g_variant_lookup_value(
            dict.to_glib_none().0,
            key.to_glib_none().0,
            std::ptr::null(),
        ))
    }
}

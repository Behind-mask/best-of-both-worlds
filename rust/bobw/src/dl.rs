//! Libraries opened at run time (dlopen), so a helper still starts when one is missing:
//! only the part that needs it is left out, as with the Python helpers' imports.

/// `dl_table!(Name, "libfoo.so.1", { foo_bar: fn(i32) -> i32; ... })` makes a struct of
/// function pointers with `Name::load() -> Option<Name>`.
#[macro_export]
macro_rules! dl_table {
    ($name:ident, $lib:expr, { $( $f:ident : fn($($a:ty),*) -> $r:ty ;)* }) => {
        #[allow(non_snake_case, dead_code)]
        pub struct $name { $( pub $f: unsafe extern "C" fn($($a),*) -> $r, )* }
        impl $name {
            pub fn load() -> Option<$name> {
                unsafe {
                    let h = libc::dlopen(concat!($lib, "\0").as_ptr().cast(), libc::RTLD_NOW);
                    if h.is_null() {
                        return None;
                    }
                    Some($name { $( $f: {
                        let p = libc::dlsym(h, concat!(stringify!($f), "\0").as_ptr().cast());
                        if p.is_null() {
                            return None;
                        }
                        std::mem::transmute::<*mut libc::c_void, unsafe extern "C" fn($($a),*) -> $r>(p)
                    }, )* })
                }
            }
        }
    };
}

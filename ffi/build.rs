//! Gives the shared library a name a program can find it by. Cargo records none on Linux, and on
//! macOS the path it was built at, which does not exist on another machine.

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    match std::env::var("CARGO_CFG_TARGET_OS").as_deref() {
        Ok("macos") => {
            println!("cargo:rustc-cdylib-link-arg=-Wl,-install_name,@rpath/libastroframe_ffi.dylib")
        }
        Ok("linux") => {
            println!("cargo:rustc-cdylib-link-arg=-Wl,-soname,libastroframe_ffi.so");
        }
        _ => {}
    }
}

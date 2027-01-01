fn main() {
    // Windows gives the main thread 1 MB, which large command futures overflow.
    // Give it the 8 MB that Linux and macOS have.
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        println!("cargo:rustc-link-arg-bins=/STACK:8388608");
    }
    tauri_build::build()
}

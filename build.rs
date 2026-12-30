//! Embeds the Stepon application icon into Windows executables.

fn main() {
    println!("cargo:rerun-if-changed=assets/logo/stepon.ico");
    if std::env::var_os("CARGO_CFG_WINDOWS").is_some() {
        winresource::WindowsResource::new()
            .set_icon("assets/logo/stepon.ico")
            .compile()
            .expect("embed Stepon Windows icon");
    }
}

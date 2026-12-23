fn main() {
    // The target decides, not the host, so that cross builds get the icon too
    if std::env::var_os("CARGO_CFG_WINDOWS").is_some() {
        println!("cargo:rerun-if-changed=assets/cornix-health.ico");
        let mut res = winresource::WindowsResource::new();
        res.set_icon("assets/cornix-health.ico");
        res.set("ProductName", "Cornix Health");
        res.set("FileDescription", "Cornix Split Keyboard Health Monitor");
        res.compile().expect("failed to embed Windows icon resource");
    }
}

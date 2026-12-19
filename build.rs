fn main() {
    #[cfg(windows)]
    {
        println!("cargo:rerun-if-changed=assets/cornix-health.ico");
        let mut res = winresource::WindowsResource::new();
        res.set_icon("assets/cornix-health.ico");
        res.set("ProductName", "Cornix Health");
        res.set("FileDescription", "Cornix Split Keyboard Health Monitor");
        res.compile().expect("failed to embed Windows icon resource");
    }
}

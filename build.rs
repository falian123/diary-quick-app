fn main() {
    println!("cargo:rerun-if-changed=assets/icon.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("assets/icon.ico");
        res.set("FileDescription", "速记 · 时间线日记");
        res.set("ProductName", "速记日记");
        res.set("OriginalFilename", "diary-quick.exe");
        res.compile().expect("compile Windows resources");
    }
}

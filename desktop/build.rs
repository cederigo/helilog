//! Build script for `helilog-desktop`: embeds the square HeliLog icon into the
//! Windows executable (`helilog.exe`) so Explorer, shortcuts, and the taskbar
//! display the app icon natively.

fn main() {
    println!("cargo:rerun-if-changed=assets/logo.ico");

    #[cfg(target_os = "windows")]
    {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("assets/logo.ico");
        res.set("ProductName", "HeliLog");
        res.set("FileDescription", "HeliLog RC Helicopter Flight Logbook");
        res.compile().expect("embed Windows icon resource");
    }
}

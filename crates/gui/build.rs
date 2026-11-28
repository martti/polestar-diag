//! Build script: embeds the app icon and product metadata on Windows.

fn main() {
    #[cfg(windows)]
    {
        let mut res = winres::WindowsResource::new();
        res.set_icon("icons/app.ico");
        res.set("ProductName", "Polestar Diagnostics");
        res.set("FileDescription", "Polestar 2 / Volvo CMA diagnostic tool");
        res.set("LegalCopyright", "2026");
        res.compile().expect("Failed to compile Windows resources");
    }
}

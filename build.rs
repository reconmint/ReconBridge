// Embed Windows VERSIONINFO so the exe carries ProductName/FileVersion
// metadata (required by SignPath artifact metadata restrictions and shown
// in Explorer > Properties > Details).
#[cfg(windows)]
fn main() {
    let mut res = winres::WindowsResource::new();
    res.set("ProductName", "ReconBridge");
    res.set("FileDescription", "ReconBridge - ReconMint TallyPrime helper");
    res.set("CompanyName", "ReconMint");
    res.set("LegalCopyright", "Copyright ReconMint. Apache-2.0.");
    res.set("FileVersion", env!("CARGO_PKG_VERSION"));
    res.set("ProductVersion", env!("CARGO_PKG_VERSION"));
    res.set("OriginalFilename", "ReconBridge.exe");
    if let Err(e) = res.compile() {
        println!("cargo:warning=winres failed: {e}");
    }
}

#[cfg(not(windows))]
fn main() {}

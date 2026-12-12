fn main() {
    println!("cargo:rerun-if-changed=../../assets/icons/miniglass.ico");
    #[cfg(target_os = "windows")]
    {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("../../assets/icons/miniglass.ico");
        if let Err(err) = res.compile() {
            panic!("failed to embed Windows application icon: {err}");
        }
    }
}

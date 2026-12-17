fn main() {
    #[cfg(target_os = "windows")]
    {
        println!("cargo:rerun-if-changed=assets/ringpulse.ico");
        println!("cargo:rerun-if-changed=assets/ringpulse.rc");
        let _ = embed_resource::compile("assets/ringpulse.rc", embed_resource::NONE);
    }
}

fn main() {
    #[cfg(windows)]
    {
        println!("cargo:rerun-if-changed=hyperclack.rc");
        println!("cargo:rerun-if-changed=assets/hyperclack.ico");
        let _ = embed_resource::compile("hyperclack.rc", embed_resource::NONE);
    }
}

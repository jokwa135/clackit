fn main() {
    #[cfg(windows)]
    {
        println!("cargo:rerun-if-changed=clackit.rc");
        println!("cargo:rerun-if-changed=assets/clackit.ico");
        let _ = embed_resource::compile("clackit.rc", embed_resource::NONE);
    }
}

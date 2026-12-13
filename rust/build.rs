fn main() {
    // Icon + manifest (PerMonitorV2 DPI, common controls v6) into the exe.
    embed_resource::compile("app.rc", embed_resource::NONE).manifest_required().unwrap();
    println!("cargo:rerun-if-changed=app.rc");
    println!("cargo:rerun-if-changed=app.manifest");
    println!("cargo:rerun-if-changed=app.ico");
    println!("cargo:rerun-if-env-changed=SNIPPRO_CHANNEL");
}

fn main() {
    println!("cargo:rerun-if-changed=src/render.c");
    cc::Build::new()
        .file("src/render.c")
        .opt_level(3)
        .compile("preview_render");
    println!("cargo:rustc-link-lib=epoxy");
    println!("cargo:rustc-link-lib=gbm");
    tauri_build::build()
}

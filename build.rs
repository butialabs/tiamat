fn main() {
    println!("cargo:rerun-if-changed=vips/vips.c");
    println!("cargo:rerun-if-changed=vips/vips.h");

    let lib = pkg_config::Config::new()
        .atleast_version("8.15")
        .probe("vips")
        .expect("libvips not found: install libvips-dev (build in the dev container, ./dev.sh cargo build)");

    let mut build = cc::Build::new();
    build
        .file("vips/vips.c")
        .std("c11")
        .warnings(true)
        .flag_if_supported("-Wno-unused-parameter");
    for path in &lib.include_paths {
        build.include(path);
    }
    build.compile("tiamatvips");
}

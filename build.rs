use std::path::Path;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=web/dist");

    if !Path::new("web/dist/index.html").exists() {
        println!(
            "cargo:warning=web/dist/index.html is missing — run ./build.sh (or `npm --prefix web run build`) \
             to embed the real frontend."
        );
    }

    // Optional native HEIC decoding through the system libheif.
    if std::env::var_os("CARGO_FEATURE_HEIF").is_some() {
        match pkg_config::Config::new().probe("libheif") {
            Ok(lib) => {
                for p in lib.link_paths {
                    println!("cargo:rustc-link-search=native={}", p.display());
                }
                for l in lib.libs {
                    println!("cargo:rustc-link-lib={l}");
                }
            }
            Err(e) => {
                println!("cargo:warning=libheif not found ({e}); HEIC will fall back to FFmpeg.");
                println!("cargo:rustc-link-lib=heif");
            }
        }
    }

    // Optional shrink-on-load JPEG decoding through libjpeg-turbo. Only enabled
    // when the *static* library is present, so the binary keeps its "copy it
    // anywhere" property (no libturbojpeg.so needed at runtime).
    println!("cargo:rerun-if-env-changed=PKG_CONFIG_PATH");
    println!("cargo:rustc-check-cfg=cfg(have_turbojpeg)");
    match pkg_config::Config::new().statik(true).probe("libturbojpeg") {
        Ok(lib) if lib.libs.iter().any(|l| l == "turbojpeg") => {
            let static_found = lib
                .link_paths
                .iter()
                .any(|p| p.join("libturbojpeg.a").exists())
                || ["/usr/lib/x86_64-linux-gnu", "/usr/lib64", "/usr/lib"]
                    .iter()
                    .any(|d| Path::new(d).join("libturbojpeg.a").exists());
            if static_found {
                println!("cargo:rustc-cfg=have_turbojpeg");
                println!("cargo:rustc-link-lib=static=turbojpeg");
            } else {
                println!(
                    "cargo:warning=libturbojpeg found but libturbojpeg.a is missing; JPEG \
                     shrink-on-load disabled (install libturbojpeg0-dev)."
                );
            }
        }
        Ok(_) => {}
        Err(e) => {
            println!(
                "cargo:warning=libturbojpeg not found ({e}); JPEG shrink-on-load disabled \
                 (install libturbojpeg0-dev for ~4x faster photo thumbnails)."
            );
        }
    }
}

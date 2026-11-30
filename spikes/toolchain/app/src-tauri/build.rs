// tauri-build refuses to compile if an `externalBin` is missing ("resource path ... doesn't exist").
// The real stub is built by `npm run build:stub` (tauri.conf.json beforeBuildCommand) before every
// `tauri build`. For plain debug builds (`cargo build --workspace`, `cargo test --workspace`) from a
// fresh checkout, drop a placeholder so the workspace still compiles without Node or a release stub.
use std::path::Path;

fn main() {
    let triple = std::env::var("TARGET").unwrap_or_default();
    let sidecar = format!("binaries/wintomac-stub-{triple}");
    println!("cargo:rerun-if-changed={sidecar}");
    if !Path::new(&sidecar).exists() {
        if std::env::var("PROFILE").as_deref() == Ok("release") {
            panic!("{sidecar} is missing: run `npm run build:stub` (or `npm run tauri build`) first");
        }
        std::fs::create_dir_all("binaries").unwrap();
        std::fs::write(&sidecar, "#!/bin/sh\necho 'placeholder wintomac-stub: run npm run build:stub' >&2\nexit 127\n")
            .unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&sidecar, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        println!("cargo:warning=wrote placeholder {sidecar}; run `npm run build:stub` for the real stub");
    }
    tauri_build::build()
}

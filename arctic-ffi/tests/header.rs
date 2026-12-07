//! Checks that `include/arctic.h` matches what cbindgen generates from `src/`.
//!
//! To update the header, run `ARCTIC_FFI_UPDATE_HEADER=1 cargo test -p arctic-ffi --test header`.

use std::path::Path;

#[test]
fn header_up_to_date() {
    let crate_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let config = cbindgen::Config::from_file(crate_dir.join("cbindgen.toml")).unwrap();
    let mut generated = Vec::new();
    cbindgen::Builder::new()
        .with_crate(crate_dir)
        .with_config(config)
        .generate()
        .expect("Generate header")
        .write(&mut generated);

    let path = crate_dir.join("include/arctic.h");
    if std::env::var_os("ARCTIC_FFI_UPDATE_HEADER").is_some() {
        std::fs::write(&path, &generated).unwrap();
        return;
    }

    let committed = std::fs::read(&path).unwrap_or_default();
    assert!(
        committed == generated,
        "{} is out of date; rerun with ARCTIC_FFI_UPDATE_HEADER=1 to regenerate it",
        path.display(),
    );
}

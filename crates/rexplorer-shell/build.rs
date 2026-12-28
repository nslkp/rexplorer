//! Puts the icon in the program. Made by `cargo run -p rexplorer-ui --example icons`.

fn main() {
    println!("cargo:rerun-if-changed=assets/icon.res");
    println!(
        "cargo:rustc-link-arg-bins={}/assets/icon.res",
        env!("CARGO_MANIFEST_DIR")
    );
}

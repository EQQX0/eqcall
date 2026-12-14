// SPDX-License-Identifier: GPL-3.0-or-later
//! Gives the .exe its icon. `eqcall.res` is `eqcall.rc` compiled with the Windows SDK's rc.exe.

fn main() {
    let dir = std::env::var("CARGO_MANIFEST_DIR").unwrap_or_default();
    println!("cargo:rustc-link-arg-bins={dir}/eqcall.res");
    println!("cargo:rerun-if-changed=eqcall.res");
}

//! Gives vm-gui.exe the icon that vm.exe has.

use std::env::var;

fn main() {
    let icon = "../icon_windows_amd64.syso";
    println!("cargo::rerun-if-changed={icon}");
    if var("CARGO_CFG_TARGET_OS").unwrap() == "windows" {
        // The linker wants a name that ends like this.
        let object = format!("{}/icon.o", var("OUT_DIR").unwrap());
        std::fs::copy(icon, &object).unwrap();
        println!("cargo::rustc-link-arg-bins={object}");
    }
}

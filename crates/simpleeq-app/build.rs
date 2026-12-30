//! Puts the icon, the version and the audio module into the program.

use std::path::PathBuf;

fn main() {
    // The release script builds the module first and says where it is.
    println!("cargo:rerun-if-env-changed=SIMPLEEQ_MODULE");
    println!("cargo:rerun-if-changed=../../assets/simpleeq.ico");
    let module = match std::env::var("SIMPLEEQ_MODULE") {
        Ok(path) => {
            println!("cargo:rerun-if-changed={path}");
            // Copied, so the program does not remember where it was built.
            let copy = PathBuf::from(std::env::var("OUT_DIR").unwrap()).join("simpleeq_apo.dll");
            std::fs::copy(&path, copy).expect("SIMPLEEQ_MODULE must point to simpleeq_apo.dll");
            "Some(include_bytes!(concat!(env!(\"OUT_DIR\"), \"/simpleeq_apo.dll\")))"
        }
        Err(_) => "None",
    };
    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap()).join("module.rs");
    std::fs::write(out, format!("static MODULE: Option<&[u8]> = {module};\n")).unwrap();

    let mut resource = winresource::WindowsResource::new();
    resource
        .set_icon("../../assets/simpleeq.ico")
        .set("ProductName", "SimpleEQ")
        .set("FileDescription", "SimpleEQ")
        .set("LegalCopyright", "SimpleEQ contributors, MIT license");
    resource.compile().expect("the Windows SDK is needed for the icon");
}

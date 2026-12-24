//! Gives the Windows program its manifest. `superedit.manifest` says why it needs its own.

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    #[cfg(windows)]
    {
        println!("cargo:rerun-if-changed=windows");
        embed_resource::compile("windows/superedit.rc", embed_resource::NONE).manifest_required().unwrap();
    }
}

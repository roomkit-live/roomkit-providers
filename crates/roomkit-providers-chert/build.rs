//! Transitional switch until the workspace pins a core with RFC A.19.
fn main() {
    println!("cargo::rustc-check-cfg=cfg(roomkit_imessage)");
    println!("cargo::rerun-if-env-changed=ROOMKIT_IMESSAGE");
    if std::env::var("ROOMKIT_IMESSAGE").as_deref() == Ok("1") {
        println!("cargo::rustc-cfg=roomkit_imessage");
    }
}

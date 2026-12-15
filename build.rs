#[path = "build/settings.rs"]
mod settings;

fn main() {
    settings::main();
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        println!("cargo:rerun-if-changed=resources/midulive.rc");
        println!("cargo:rerun-if-changed=web/favicon.ico");
        embed_resource::compile_for("resources/midulive.rc", &["midulive"], embed_resource::NONE)
            .manifest_required()
            .expect("Failed to embed the Midulive Windows icon");
    }
}

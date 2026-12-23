#[cfg(target_os = "windows")]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    println!("cargo:rerun-if-changed=packaging/icons/pixiview.ico");
    println!("cargo:rerun-if-changed=packaging/icons/pixiview.rc");
    embed_resource::compile(
        "packaging/icons/pixiview.rc",
        embed_resource::ParamsIncludeDirs(["."]),
    )
    .manifest_required()
    .map_err(|error| format!("Failed to embed Windows application icon: {error:?}"))?;
    Ok(())
}

#[cfg(not(target_os = "windows"))]
const fn main() {}

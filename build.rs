#[cfg(target_os = "windows")]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    updater_public_key();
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
fn main() {
    updater_public_key();
}

fn updater_public_key() {
    println!("cargo:rerun-if-changed=scripts/updates/public-key.txt");
    println!("cargo:rerun-if-env-changed=PIXIVIEW_UPDATER_PUBKEY");
    let file_key = include_str!("scripts/updates/public-key.txt")
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty() && !line.starts_with('#'))
        .unwrap_or("");
    let key = if std::env::var("PROFILE").as_deref() == Ok("debug") {
        std::env::var("PIXIVIEW_UPDATER_PUBKEY").unwrap_or_else(|_| file_key.to_owned())
    } else {
        file_key.to_owned()
    };
    println!("cargo:rustc-env=PIXIVIEW_UPDATER_PUBKEY={key}");
}

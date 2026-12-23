#[path = "src/registry/address.rs"]
mod address;

fn main() -> Result<(), &'static str> {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=src/registry/address.rs");
    println!("cargo:rerun-if-env-changed=DEPBOLT_DEFAULT_REGISTRY");

    if let Some(value) = std::env::var_os("DEPBOLT_DEFAULT_REGISTRY") {
        let url = value
            .to_str()
            .ok_or("DEPBOLT_DEFAULT_REGISTRY must be UTF-8")?;
        address::registry_url(url).map_err(|_| {
            "DEPBOLT_DEFAULT_REGISTRY must be a canonical HTTPS registry URL with a repository prefix"
        })?;
    }

    Ok(())
}

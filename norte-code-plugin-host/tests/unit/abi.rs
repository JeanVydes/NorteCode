use super::{PLUGIN_ABI_VERSION, validate_abi};

#[test]
fn accepts_plugins_built_for_the_current_interface() {
    assert!(validate_abi(PLUGIN_ABI_VERSION).is_ok());
}

#[test]
fn rejects_the_native_tool_interface_with_schemars_schema() {
    let older = 15;
    let error = validate_abi(older).expect_err("older ABI must be rejected");
    assert!(error.contains(&format!("plugin interface {older}")));
    assert!(error.contains(&format!("host speaks {PLUGIN_ABI_VERSION}")));
}

#[test]
fn rejects_the_interface_with_transport_owned_turn_and_job_types() {
    let error = validate_abi(16).expect_err("transport-owned types require a rebuild");
    assert!(error.contains("plugin interface 16"));
    assert!(error.contains(&format!("host speaks {PLUGIN_ABI_VERSION}")));
}

#[test]
fn a_loaded_library_resolves_to_its_declared_plugin_name() {
    use std::path::Path;

    let file = "libidentity_test_plugin.so";
    super::identity::remember(Path::new(file), "different-plugin-name", None);
    assert_eq!(
        super::loaded_plugin_name(file).as_deref(),
        Some("different-plugin-name")
    );
}

// The marker has no factory. Opening a library may still execute native
// initializers; this test checks the order of validation and factory lookup.
#[cfg(target_os = "linux")]
#[test]
fn native_loader_rejects_abi_16_before_factory_lookup() -> Result<(), Box<dyn std::error::Error>> {
    use std::{fs, os::unix::fs::DirBuilderExt, path::Path, process::Command};

    let source = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../benchmarks/extensions/bookmark-fixture/legacy_abi.c");
    let directory = std::env::temp_dir().join(format!("norte-abi-{}", uuid::Uuid::new_v4()));
    fs::DirBuilder::new().mode(0o700).create(&directory)?;
    for version in [16, PLUGIN_ABI_VERSION] {
        let path = directory.join(format!("marker-{version}.so"));
        let status = Command::new("cc")
            .args(["-shared", "-fPIC"])
            .arg(format!("-DSTALE_ABI={version}"))
            .arg(&source)
            .arg("-o")
            .arg(&path)
            .status()?;
        assert!(status.success(), "could not build ABI marker {version}");
        let error = super::load_one(&path).err().ok_or("marker was accepted")?;
        fs::remove_file(path)?;
        if version == 16 {
            assert_eq!(
                error,
                format!("was built against plugin interface 16, host speaks {PLUGIN_ABI_VERSION}")
            );
        } else {
            // Positive control: the same fixture with a matching version
            // must reach factory lookup, but cannot construct a plugin.
            assert!(
                error.starts_with("does not export create_plugin:"),
                "{error}"
            );
        }
    }
    fs::remove_dir(directory)?;
    Ok(())
}

//! The Herdr plugin manifest is read from the repository by Herdr itself, so
//! nothing else would notice it falling behind a release.

use std::path::Path;

fn manifest() -> toml::Table {
    include_str!("../herdr-plugin.toml")
        .parse()
        .expect("herdr-plugin.toml is valid TOML")
}

/// herdr/fetch.sh downloads the release named by the manifest version.
#[test]
fn plugin_version_follows_the_crate() {
    assert_eq!(
        manifest()["version"].as_str(),
        Some(env!("CARGO_PKG_VERSION"))
    );
}

#[test]
fn every_command_points_at_a_script_and_a_declared_pane() {
    let manifest = manifest();
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let argv = |entry: &toml::Value| -> Vec<String> {
        let words = entry["command"].as_array().unwrap();
        words
            .iter()
            .map(|w| w.as_str().unwrap().to_owned())
            .collect()
    };
    let section = |name: &str| manifest[name].as_array().unwrap().clone();
    let panes: Vec<String> = section("panes")
        .iter()
        .map(|p| p["id"].as_str().unwrap().to_owned())
        .collect();
    for name in ["build", "panes", "actions"] {
        for entry in section(name) {
            let argv = argv(&entry);
            assert!(root.join(&argv[1]).is_file(), "{} is missing", argv[1]);
            if name == "actions" {
                assert!(panes.contains(&argv[2]), "no pane called {}", argv[2]);
            }
        }
    }
}

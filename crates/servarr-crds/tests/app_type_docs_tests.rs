//! Each `AppType` has a README table row and an example file (#865).

use std::path::Path;

use servarr_crds::AppType;

#[test]
fn every_app_type_has_a_readme_row_and_an_example() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let readme = std::fs::read_to_string(root.join("README.md"))
        .expect("README.md")
        .to_lowercase();
    for app in AppType::ALL {
        let row = format!("| {app:?} |").to_lowercase();
        assert!(
            readme.contains(&row),
            "README.md has no table row for {app:?}"
        );
        let example = root.join(format!("docs/examples/{}.yaml", app.as_str()));
        assert!(
            example.is_file(),
            "{} has no example file",
            example.display()
        );
    }
}

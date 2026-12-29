use std::fs;
use std::path::{Path, PathBuf};

use fleet_api::secret_text::{SecretText, refuse_new};
use serde_json::json;

fn text_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(dir).expect("a directory").flatten() {
        let path = entry.path();
        if path.is_dir() {
            text_files(&path, out);
        } else {
            out.push(path);
        }
    }
}

#[test]
fn this_repositorys_documents_and_fleet_code_raise_no_alarm() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut files = vec![root.join("Cargo.lock"), root.join("package-lock.json")];
    for dir in ["docs", ".agents", "crates/fleet-api", "crates/fleet-cli"] {
        text_files(&root.join(dir), &mut files);
    }
    let alarms: Vec<String> = files
        .iter()
        .filter(|path| !path.ends_with("secret_text/shapes.rs"))
        .filter_map(|path| {
            let text = fs::read_to_string(path).ok()?;
            let subject = path.display().to_string();
            refuse_new(SecretText::Refuse, &subject, &json!(text), None).err()
        })
        .map(|e| e.to_string())
        .collect();
    assert_eq!(alarms, Vec::<String>::new());
}

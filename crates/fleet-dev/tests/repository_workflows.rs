use serde_json::Value;
use std::fs;
use std::path::Path;

const JOBS_THAT_WRITE: [(&str, &str, &[&str]); 3] = [
    ("cd.yml", "create-tag", &["contents"]),
    ("cd.yml", "publish", &["contents"]),
    ("pages.yml", "deploy", &["pages", "id-token"]),
];
const JOB_THAT_PUSHES: (&str, &str) = ("cd.yml", "create-tag");

fn workflows() -> Vec<(String, Value)> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.github/workflows");
    let found: Vec<_> = fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| {
            path.extension()
                .is_some_and(|ext| ext == "yml" || ext == "yaml")
        })
        .map(|path| {
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            let text = fs::read_to_string(&path).unwrap();
            (name, serde_saphyr::from_str(&text).unwrap())
        })
        .collect();
    assert!(!found.is_empty());
    found
}

fn is_pinned(action: &str) -> bool {
    action.starts_with("./")
        || action
            .rsplit_once('@')
            .is_some_and(|(_, sha)| sha.len() == 40 && sha.bytes().all(|b| b.is_ascii_hexdigit()))
}

fn writable(rights: &Value) -> impl Iterator<Item = &str> {
    rights
        .as_object()
        .into_iter()
        .flatten()
        .filter(|(_, access)| *access != "read" && *access != "none")
        .map(|(scope, _)| scope.as_str())
}

fn violations(name: &str, workflow: &Value) -> Vec<String> {
    let mut found = Vec::new();
    if !workflow["permissions"].is_object() {
        found.push(format!("{name}: no top-level permissions map"));
    }
    for scope in writable(&workflow["permissions"]) {
        found.push(format!("{name}: {scope} is writable by every job"));
    }
    for (id, job) in workflow["jobs"].as_object().unwrap() {
        if job.get("permissions").is_some_and(|p| !p.is_object()) {
            found.push(format!("{name}/{id}: permissions must name each right"));
        }
        let allowed = JOBS_THAT_WRITE
            .iter()
            .find(|(file, writer, _)| (*file, *writer) == (name, id))
            .map_or(&[][..], |(_, _, scopes)| scopes);
        for scope in writable(&job["permissions"]).filter(|scope| !allowed.contains(scope)) {
            found.push(format!("{name}/{id}: {scope} is not in JOBS_THAT_WRITE"));
        }
        let steps = job["steps"].as_array().into_iter().flatten();
        for step in steps.chain([job]) {
            let Some(action) = step["uses"].as_str() else {
                continue;
            };
            if !is_pinned(action) {
                found.push(format!("{name}/{id}: {action} is not pinned to a commit"));
            }
            if action.starts_with("actions/checkout@")
                && (name, id.as_str()) != JOB_THAT_PUSHES
                && step["with"]["persist-credentials"] != false
            {
                found.push(format!("{name}/{id}: checkout keeps credentials"));
            }
        }
    }
    found
}

#[test]
fn every_job_names_only_the_rights_it_needs() {
    let found: Vec<_> = workflows()
        .iter()
        .flat_map(|(name, workflow)| violations(name, workflow))
        .collect();
    assert!(found.is_empty(), "{}", found.join("\n"));
}

#[test]
fn a_workflow_that_relies_on_defaults_is_refused() {
    let sha = "3d3c42e5aac5ba805825da76410c181273ba90b1";
    let least = format!(
        "permissions: {{contents: read}}\njobs:\n  a:\n    steps: [{{uses: 'actions/checkout@{sha}', with: {{persist-credentials: false}}}}]\n"
    );
    let check = |text: &str| violations("w.yml", &serde_saphyr::from_str(text).unwrap());
    assert!(check(&least).is_empty());
    for (from, to, why) in [
        ("permissions: {contents: read}\n", "", "no top-level"),
        ("{contents: read}", "write-all", "no top-level"),
        ("contents: read", "contents: write", "writable by every job"),
        (
            "    steps:",
            "    permissions: write-all\n    steps:",
            "name each right",
        ),
        (
            "    steps:",
            "    permissions: {contents: write}\n    steps:",
            "not in JOBS_THAT_WRITE",
        ),
        (
            "jobs:\n",
            "jobs:\n  b: {uses: 'o/r/.github/workflows/w.yml@main'}\n",
            "not pinned",
        ),
        (sha, "v7", "not pinned"),
        (
            "persist-credentials: false",
            "fetch-depth: 0",
            "keeps credentials",
        ),
    ] {
        let found = check(&least.replace(from, to));
        assert!(found.iter().any(|v| v.contains(why)), "{why}: {found:?}");
    }
}

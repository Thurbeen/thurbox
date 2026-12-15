mod support;

use serde_json::{Value, json};
use support::Env;

fn child_of(name: &str, parent: &str, parent_uid: &str) -> Value {
    let mut t = support::task(name, true);
    t["metadata"]["labels"]["gateway.fleet.dev/parent"] = json!(parent);
    t["metadata"]["labels"]["gateway.fleet.dev/parent-uid"] = json!(parent_uid);
    t
}

fn parent_and_child(name: &str) -> Env {
    let mut env = Env::new(name);
    env.set_var("USER", "tester");
    env.apply(support::task("p", true)).ok();
    env.reconcile().ok();
    let p_uid = env.get("p")["metadata"]["uid"]
        .as_str()
        .unwrap()
        .to_string();
    env.apply(child_of("c", "p", &p_uid)).ok();
    env.reconcile().ok();
    assert_eq!(env.status("c")["phase"], "Briefed");
    env
}

fn texts(env: &Env, task: &str) -> Vec<String> {
    env.host()
        .session(&env.session_key(task))
        .unwrap()
        .expect("a session")
        .texts
}

fn declare(env: &Env, item: Value) -> support::Run {
    env.fleet(&["declare", "c", "--json", &item.to_string()])
}

fn artifact(revision: u64) -> Value {
    json!({
        "kind": "Artifact",
        "id": "design",
        "type": "design",
        "title": "Export pipeline design",
        "revision": revision,
        "summary": format!("revision {revision} of the design"),
        "source": {"path": "design.md", "media": "text/markdown"},
        "renders": [{"renderer": "page", "url": format!("https://example.test/design/r{revision}")}]
    })
}

fn thread(env: &Env, id: &str) -> Value {
    env.get("c")["status"]["threads"][id].clone()
}

#[test]
fn each_revision_of_an_artifact_is_kept_and_relayed_to_the_parent_with_its_url() {
    let env = parent_and_child("artifact-revisions");
    declare(&env, artifact(1)).ok();
    env.reconcile().ok();
    declare(&env, artifact(2)).ok();
    env.reconcile().ok();

    let declared = env.get("c")["status"]["declared"].clone();
    let revisions: Vec<u64> = declared
        .as_array()
        .unwrap()
        .iter()
        .filter(|d| d["kind"] == "Artifact")
        .map(|d| d["revision"].as_u64().unwrap())
        .collect();
    assert_eq!(revisions, vec![1, 2], "{declared:#}");

    let relayed: Vec<String> = texts(&env, "p")
        .into_iter()
        .filter(|t| t.contains("declared an Artifact"))
        .collect();
    assert_eq!(relayed.len(), 2, "{relayed:#?}");
    assert!(
        relayed[0].contains("(design, revision 1)")
            && relayed[0].contains("Export pipeline design")
            && relayed[0].contains("> revision 1 of the design")
            && relayed[0].contains("> https://example.test/design/r1")
            && relayed[0].contains("fleet send c --about design@1 TEXT"),
        "{}",
        relayed[0]
    );
    assert!(
        relayed[1].contains("(design, revision 2)")
            && relayed[1].contains("> https://example.test/design/r2")
            && relayed[1].contains("fleet send c --about design@2 TEXT"),
        "{}",
        relayed[1]
    );
}

#[test]
fn an_artifact_needs_an_id_a_title_and_a_revision_higher_than_the_last() {
    let env = parent_and_child("artifact-validation");
    let mut nameless = artifact(1);
    nameless.as_object_mut().unwrap().remove("id");
    declare(&env, nameless).code(1).stderr_has("id");
    let mut untitled = artifact(1);
    untitled.as_object_mut().unwrap().remove("title");
    declare(&env, untitled).code(1).stderr_has("title");
    let mut unversioned = artifact(1);
    unversioned["revision"] = json!(0);
    declare(&env, unversioned).code(1).stderr_has("revision");

    declare(&env, artifact(2)).ok();
    declare(&env, artifact(2)).ok();
    declare(&env, artifact(1))
        .code(1)
        .stderr_has("revision 1 is not higher than 2");
    let mut rewritten = artifact(2);
    rewritten["title"] = json!("Another title");
    declare(&env, rewritten)
        .code(1)
        .stderr_has("revision 2 is not higher than 2");
}

#[test]
fn a_comment_on_an_artifact_is_a_thread_recorded_with_its_inbox_entry_and_open_until_the_worker_replies()
 {
    let env = parent_and_child("artifact-thread");
    env.fleet(&["send", "c", "--about", "design", "Why not a queue?"])
        .code(1)
        .stderr_has("no declared Artifact has the id \"design\"");
    declare(&env, artifact(1)).ok();
    declare(&env, artifact(2)).ok();
    env.reconcile().ok();

    let entry = env
        .fleet(&[
            "send",
            "c",
            "--about",
            "design",
            "--anchor",
            "writes go through the queue",
            "Why not a direct write?",
            "--json",
        ])
        .ok()
        .json();
    let key = entry["key"].as_str().unwrap().to_string();
    assert_eq!(entry["thread"]["id"], "t-1", "{entry:#}");
    let text = entry["text"].as_str().unwrap();
    assert!(
        text.starts_with("Thread t-1 on Artifact design (revision 2).")
            && text.contains("Anchor:\n> writes go through the queue")
            && text.contains("Why not a direct write?")
            && text.contains(r#""thread":"t-1""#),
        "{text}"
    );

    let queued = thread(&env, "t-1");
    assert_eq!(queued["state"], "open", "{queued:#}");
    assert_eq!(queued["artifact"], "design");
    assert_eq!(queued["revision"], 2);
    assert_eq!(queued["anchor"], "writes go through the queue");
    assert_eq!(queued["messages"][0]["key"], key);
    assert_eq!(queued["messages"][0]["from"], "cli/tester");
    assert_eq!(queued["messages"][0]["text"], "Why not a direct write?");
    assert_eq!(env.get("c")["status"]["inbox"][0]["key"], key);

    env.reconcile().ok();
    assert!(
        texts(&env, "c")
            .iter()
            .any(|t| t.contains("Thread t-1 on Artifact design")),
        "the session got the thread"
    );
    assert_eq!(
        thread(&env, "t-1")["state"],
        "open",
        "a delivered thread is not an answered one"
    );

    declare(
        &env,
        json!({"kind":"Comment","id":"re-t-1-1","thread":"t-1","text":"A direct write loses ordering."}),
    )
    .ok();
    assert_eq!(thread(&env, "t-1")["state"], "replied");
    env.reconcile().ok();
    let reply = texts(&env, "p")
        .into_iter()
        .find(|t| t.contains("A direct write loses ordering."))
        .expect("the parent got the reply");
    assert!(
        reply.contains("replied in thread t-1 on Artifact design (re-t-1-1)")
            && !reply.contains("settled")
            && reply.contains("Continue with: fleet send c --thread t-1 TEXT"),
        "{reply}"
    );

    env.fleet(&["send", "c", "--thread", "t-1", "Then say so in the design."])
        .ok();
    let reopened = thread(&env, "t-1");
    assert_eq!(reopened["state"], "open", "{reopened:#}");
    assert_eq!(reopened["messages"].as_array().unwrap().len(), 2);

    declare(
        &env,
        json!({"kind":"Comment","id":"re-t-1-2","thread":"t-1","text":"Added.","resolves":true}),
    )
    .ok();
    assert_eq!(thread(&env, "t-1")["state"], "resolved");
    env.reconcile().ok();
    assert!(
        texts(&env, "p")
            .iter()
            .any(|t| t
                .contains("replied in thread t-1 on Artifact design and settled it (re-t-1-2)")),
        "the parent learns the thread is settled"
    );
}

#[test]
fn a_direct_ask_opens_a_thread_and_a_revision_that_addresses_it_resolves_it() {
    let env = parent_and_child("artifact-addresses");
    declare(&env, artifact(1)).ok();
    env.fleet(&[
        "send",
        "c",
        "--about",
        "design@1",
        "Add the cost of option C.",
    ])
    .ok();
    env.fleet(&["send", "c", "--about", "design", "And a diagram."])
        .ok();
    assert_eq!(thread(&env, "t-1")["state"], "open");
    assert!(thread(&env, "t-1").get("anchor").is_none());
    assert_eq!(thread(&env, "t-2")["state"], "open");

    let mut revised = artifact(2);
    revised["addresses"] = json!(["t-1"]);
    declare(&env, revised).ok();
    assert_eq!(thread(&env, "t-1")["state"], "resolved");
    assert_eq!(thread(&env, "t-2")["state"], "open");

    env.fleet(&["send", "c", "--about", "design@7", "Hello"])
        .code(1)
        .stderr_has("revision 7");
    env.fleet(&["send", "c", "--thread", "t-9", "Hello"])
        .code(1)
        .stderr_has("no thread t-9");
    env.fleet(&["send", "c", "--thread", "t-1", "--about", "design", "Hello"])
        .code(2);
    declare(
        &env,
        json!({"kind":"Comment","id":"re-none","thread":"t-9","text":"To nobody."}),
    )
    .code(1)
    .stderr_has("no thread t-9");
}

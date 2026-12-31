#![cfg(target_os = "linux")]

mod support;

use std::fs;
use std::os::unix::fs::PermissionsExt;

use serde_json::json;
use support::broker::{GRANT, MARKED, Rig, eventually, files_that_hold, uid_of};

const LONGER_THAN_THE_LOOK_FOR_ENDED_GRANTS: std::time::Duration =
    std::time::Duration::from_millis(2500);

#[test]
fn a_worker_uses_a_secret_and_the_value_is_found_nowhere() {
    let Some(rig) = Rig::new("broker-marked") else {
        return;
    };
    rig.allowed();
    rig.ready_becomes("Ready");
    let listed = || rig.person(&["grant", "list"]);
    listed().ok().stdout_has("no use in the log");

    rig.fetch("/orders?page=2").ok().stdout_has("shop");
    listed().ok().stdout_has("last use 20");
    let log = fs::metadata(rig.env.data.join("broker/uses.ndjson")).unwrap();
    assert_eq!(log.permissions().mode() & 0o777, 0o600);
    let seen = rig.shop.seen();
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0].line, "GET /api/orders?page=2 HTTP/1.1");
    assert_eq!(
        seen[0].header("authorization"),
        Some(format!("Bearer {MARKED}").as_str())
    );

    let script = "env; cat /proc/$PPID/environ | tr '\\0' '\\n'; curl -sS -X POST -d \"$(env)\" \"$SHOP_URL/echo\"";
    let shown = rig.worker(&["grant", "use", GRANT, "--", "sh", "-c", script]);
    shown
        .ok()
        .stdout_has("SHOP_TOKEN=held-by-fleet")
        .stdout_has("\nNO_PROXY=internal.example,127.0.0.1\n")
        .stdout_has("\nno_proxy=internal.example,127.0.0.1\n");
    assert!(!rig.shop.seen()[1].body.contains(MARKED));

    rig.person(&["grant", "list"]).ok();
    rig.person(&["grant", "log", GRANT])
        .ok()
        .stdout_has("/api/orders");
    rig.person(&["get", "secret", "shop-token"]).ok();
    rig.person(&["delete", "task", "exporter", "--now"]).ok();
    eventually("the archive", || {
        let archive = rig.person(&["archive", "list", "--json"]).stdout;
        archive.contains("exporter").then_some(())
    });

    assert_eq!(
        files_that_hold(&rig.env.root, MARKED),
        Vec::<std::path::PathBuf>::new()
    );
    assert!(!rig.said.lock().unwrap().contains(MARKED));
    let log = fs::read_to_string(rig.env.data.join("broker/uses.ndjson")).unwrap();
    assert!(!log.contains("page=2"), "the log holds a query: {log}");
}

#[test]
fn another_task_and_a_person_are_refused_and_the_log_says_so() {
    let Some(rig) = Rig::new("broker-other") else {
        return;
    };
    rig.allowed();
    let other = uid_of(&rig.env, "other");
    let fetch = ["grant", "use", GRANT, "--", "true"];
    rig.inside("other", &other, &fetch)
        .code(1)
        .stderr_has("another Task");
    let refused = rig.uses();
    assert_eq!(refused[0]["outcome"], "refused", "{refused:#?}");
    assert_eq!(refused[0]["callerUid"], json!(other));

    let nested = format!(
        "FLEET_TASK=exporter FLEET_TASK_UID={} \"$FLEET\" --config \"$CONFIG\" grant use {GRANT} -- true; exit $?",
        rig.uid
    );
    let mut cmd = std::process::Command::new("sh");
    cmd.args(["-c", &nested])
        .env("FLEET", env!("CARGO_BIN_EXE_fleet"))
        .env("CONFIG", &rig.env.config)
        .env("FLEET_TASK", "other")
        .env("FLEET_TASK_UID", &other);
    let out = cmd.output().unwrap();
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("more than one Task"));

    rig.person(&fetch).code(1).stderr_has("inside a Task");
    assert_eq!(rig.uses().len(), 3, "{:#?}", rig.uses());
    for args in [
        &["secret", "add", "mine", "--label", "Mine"][..],
        &["secret", "unlock", "keyring"][..],
    ] {
        rig.worker(args).code(1).stderr_has("inside a Task");
    }
    assert_eq!(rig.shop.seen().len(), 0);
}

#[test]
fn a_command_that_runs_loses_access_when_the_grant_ends() {
    let Some(rig) = Rig::new("broker-end") else {
        return;
    };
    rig.allowed();
    let gate = rig.env.root.join("gate");
    let script = format!(
        "curl -sS \"$SHOP_URL/one\"; touch {0}.1; while [ ! -e {0}.2 ]; do sleep 0.05; done; curl -sS -w '%{{http_code}}' \"$SHOP_URL/two\"; touch {0}.3; while [ ! -e {0}.4 ]; do sleep 0.05; done; curl -sS -w '%{{http_code}}' \"$SHOP_URL/later\"",
        gate.display()
    );
    std::thread::scope(|scope| {
        let run = scope.spawn(|| rig.worker(&["grant", "use", GRANT, "--", "sh", "-c", &script]));
        let first = gate.with_extension("1");
        eventually("the first request", || first.exists().then_some(()));
        rig.person(&["grant", "end", GRANT]).ok();
        fs::write(gate.with_extension("2"), "").unwrap();
        let second = gate.with_extension("3");
        eventually("the second request", || second.exists().then_some(()));
        std::thread::sleep(LONGER_THAN_THE_LOOK_FOR_ENDED_GRANTS);
        fs::write(gate.with_extension("4"), "").unwrap();
        let run = run.join().unwrap();
        run.ok().stdout_has("ended");
        assert_eq!(run.stdout.matches("403").count(), 2, "{}", run.stdout);
    });
    assert_eq!(rig.shop.seen().len(), 1);
    let outcomes: Vec<_> = rig.uses().iter().map(|u| u["outcome"].clone()).collect();
    assert_eq!(outcomes, ["allowed", "refused", "refused"]);
    rig.fetch("/three").code(1).stderr_has("ended");
    assert_eq!(rig.shop.seen().len(), 1);
}

#[test]
fn the_end_of_the_task_ends_the_access() {
    let Some(rig) = Rig::new("broker-task") else {
        return;
    };
    rig.allowed();
    rig.fetch("/one").ok();
    rig.worker(&[
        "result",
        "exporter",
        "--generation",
        "1",
        "--outcome",
        "shipped",
        "--output",
        "prUrl=\"https://example.test/pr/1\"",
    ])
    .ok();
    rig.fetch("/two").code(1).stderr_has("ended");
    assert_eq!(rig.shop.seen().len(), 1);
}

#[test]
fn nothing_goes_out_when_the_broker_or_fleet_is_stopped() {
    let Some(mut rig) = Rig::new("broker-down") else {
        return;
    };
    rig.allowed();
    let gate = rig.env.root.join("gate");
    let script = format!(
        "curl -sS \"$SHOP_URL/one\"; touch {0}.1; while [ ! -e {0}.2 ]; do sleep 0.05; done; curl -sS \"$SHOP_URL/two\"",
        gate.display()
    );
    let mut cmd = rig
        .env
        .command(&["grant", "use", GRANT, "--", "sh", "-c", &script]);
    cmd.env("FLEET_TASK", "exporter")
        .env("FLEET_TASK_UID", &rig.uid);
    let running = cmd.spawn().unwrap();
    let first = gate.with_extension("1");
    eventually("the first request", || first.exists().then_some(()));
    let broker = rig.broker_pid().unwrap();
    rig.stop();
    eventually("the broker to stop", || {
        (!std::path::Path::new(&format!("/proc/{broker}/environ")).exists()).then_some(())
    });
    fs::write(gate.with_extension("2"), "").unwrap();
    let run = support::wait(running);
    assert_ne!(run.code, Some(0), "{run:?}");
    rig.fetch("/three")
        .code(1)
        .stderr_has("the broker does not run")
        .stderr_has("try again");
    rig.types(&["secret", "add", "x-token", "--label", "X"], MARKED)
        .code(1);
    assert_eq!(rig.shop.seen().len(), 1);

    rig.start();
    rig.fetch("/four").ok();
    let pid = rig.broker_pid().unwrap();
    std::process::Command::new("kill")
        .args(["-9", &pid.to_string()])
        .status()
        .unwrap();
    eventually("a new broker", || {
        rig.broker_pid().filter(|new| *new != pid)
    });
    eventually("access again", || {
        (rig.fetch("/five").code == Some(0)).then_some(())
    });
}

#[test]
fn a_locked_keyring_makes_a_new_broker_wait_and_no_running_task() {
    let Some(mut rig) = Rig::new("broker-lock") else {
        return;
    };
    rig.allowed();
    rig.fetch("/one").ok();
    rig.keyring.lock();
    rig.fetch("/two").ok();
    rig.ready_becomes("Ready");

    rig.stop();
    rig.start();
    rig.ready_becomes("SourceLocked");
    let locked = rig.fetch("/three");
    locked
        .code(1)
        .stderr_has("locked")
        .stderr_has("a message comes");
    let attention = rig.person(&["attention"]);
    attention.ok().stdout_has("fleet secret unlock keyring");
    assert_eq!(rig.shop.seen().len(), 2);

    rig.keyring.unlock_as_a_person_does();
    rig.ready_becomes("Ready");
    let messages = || {
        let status = rig.env.status("exporter");
        let of_the_wait = |entry: &&serde_json::Value| entry["key"].to_string().contains("-ready-");
        [&status["inbox"], &status["deliveries"]["receipts"]]
            .into_iter()
            .flat_map(|entries| entries.as_array().into_iter().flatten())
            .filter(of_the_wait)
            .count()
    };
    eventually("a message for the worker", || {
        (messages() > 0).then_some(())
    });
    std::thread::sleep(std::time::Duration::from_millis(500));
    assert_eq!(messages(), 1);
    rig.fetch("/four").ok();
}

#[test]
fn an_item_in_another_locked_collection_is_named_and_not_called_locked() {
    let Some(mut rig) = Rig::new("broker-second-collection") else {
        return;
    };
    rig.secret();
    rig.keyring.move_the_items_to_a_locked_collection();
    rig.ask();
    rig.person(&["secret", "sources"]).ok().stdout_has("ready");
    rig.person(&["grant", "allow", GRANT, "--secret", "shop-token"])
        .ok()
        .stdout_has("not the default one");
    rig.ready_becomes("SetupNeeded");
}

#[test]
fn a_new_value_replaces_the_item_in_the_collection_that_holds_it() {
    let Some(rig) = Rig::new("broker-other-default") else {
        return;
    };
    rig.allowed();
    rig.keyring.make_the_session_collection_the_default();
    let next = "marked-second-made-up-value";
    rig.types(&["secret", "add", "shop-token"], next).ok();

    rig.fetch("/one").ok();
    assert_eq!(
        rig.shop.seen()[0].header("authorization"),
        Some(format!("Bearer {next}").as_str())
    );
}

#[test]
fn a_service_that_goes_around_every_proxy_still_does() {
    let Some(mut rig) = Rig::new("broker-no-proxy") else {
        return;
    };
    rig.stop();
    let config = fs::read_to_string(&rig.env.config).unwrap();
    let around_every_proxy = config.replace("internal.example", "*");
    assert_ne!(around_every_proxy, config);
    fs::write(&rig.env.config, around_every_proxy).unwrap();
    rig.start();
    rig.allowed();

    rig.worker(&["grant", "use", GRANT, "--", "env"])
        .ok()
        .stdout_has("\nNO_PROXY=*\n")
        .stdout_has("\nno_proxy=*\n");
}

#[test]
fn what_the_broker_cannot_use_it_refuses_and_says_why() {
    let Some(rig) = Rig::new("broker-unknown") else {
        return;
    };
    rig.secret();
    let ask = |service: &str, scope: &str| {
        rig.worker(&[
            "grant",
            "ask",
            "--service",
            service,
            "--scope",
            scope,
            "--reason",
            "Try.",
        ])
        .ok();
    };
    ask("shopp", "orders");
    rig.person(&["grant", "allow", "exporter-shopp", "--secret", "shop-token"])
        .ok()
        .stdout_has("does not know the service shopp");
    rig.worker(&["grant", "use", "exporter-shopp", "--", "true"])
        .code(1)
        .stderr_has("does not know the service shopp");

    ask("github", "acme/shop");
    rig.person(&["grant", "allow", "exporter-github"]).ok();
    let again = ["--scope", "acme/shop", "--reason", "Try."];
    let asked = rig.worker(&[&["grant", "ask", "--service", "github"], &again[..]].concat());
    asked.ok().stdout_has("cannot sign in to GitHub");
    assert!(!asked.stdout.contains("grant use"), "{}", asked.stdout);
    rig.reason_becomes("exporter-github", "CannotBeUsed");
    let github = rig.worker(&["grant", "use", "exporter-github", "--", "true"]);
    github.code(1).stderr_has("GitHub");
    assert!(
        !github.stderr.contains("End your turn"),
        "{}",
        github.stderr
    );
    let attention = rig.person(&["attention"]);
    assert!(
        !attention.stdout.contains("Unlock/exporter-github"),
        "{}",
        attention.stdout
    );

    ask("shop", "orders");
    rig.person(&["grant", "allow", GRANT])
        .code(1)
        .stderr_has("--secret");
    let mut gone = support::object(
        "Secret",
        "gone",
        json!({"label": "Gone", "source": "keyring", "item": "fleet/not-there"}),
    );
    rig.env.apply(gone.clone()).ok();
    rig.person(&["grant", "allow", GRANT, "--secret", "gone"])
        .ok()
        .stdout_has("fleet/not-there");
    rig.fetch("/one").code(1).stderr_has("has no item");

    gone["spec"]["item"] = json!("fleet/shop-token");
    rig.env.apply(gone).ok();
    eventually("the changed Secret", || {
        (rig.fetch("/two").code == Some(0)).then_some(())
    });
    assert_eq!(rig.shop.seen().len(), 1);
}

#[test]
fn the_command_that_attention_shows_allows_the_grant() {
    let Some(rig) = Rig::new("broker-shown") else {
        return;
    };
    rig.secret();
    rig.ask();
    let shown = rig.person(&["attention", "--json"]);
    let items: serde_json::Value = serde_json::from_str(&shown.ok().stdout).unwrap();
    let command = items[0]["act"]["commands"][0].as_str().unwrap();
    let with_a_secret = command.replace("NAME", "shop-token");
    let words: Vec<&str> = with_a_secret.split(' ').skip(1).collect();
    rig.person(&words).ok();
    rig.ready_becomes("Ready");
}

#[test]
fn a_grant_that_was_allowed_without_a_secret_says_how_to_go_on() {
    let Some(mut rig) = Rig::new("broker-bare") else {
        return;
    };
    rig.allowed();
    rig.stop();
    let file = files_that_hold(&rig.env.data.join("objects"), "\"Read orders.\"")
        .into_iter()
        .next()
        .expect("the Grant's file");
    let mut grant: serde_json::Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    let decision = grant["spec"]["decision"].as_object_mut().unwrap();
    decision.remove("secret").expect("the Secret");
    fs::write(&file, grant.to_string()).unwrap();
    rig.start();
    rig.ready_becomes("CannotBeUsed");
    let refused = rig.fetch("/one");
    refused.code(1).stderr_has("fleet grant end exporter-shop");
    assert!(
        !refused.stderr.contains("End your turn"),
        "{}",
        refused.stderr
    );
    rig.person(&["grant", "end", GRANT]).ok();
    rig.ask();
}

#[test]
fn the_answer_never_holds_the_value_and_no_request_leaves_the_service() {
    let Some(rig) = Rig::new("broker-answer") else {
        return;
    };
    rig.allowed();
    let echo = rig.fetch("/echo");
    echo.ok().stdout_has("Bearer ***");
    assert!(!echo.stdout.contains(MARKED), "{}", echo.stdout);
    let lower = echo.stdout.to_lowercase();
    assert!(lower.contains("x-echo: bearer ***") && !lower.contains("set-cookie"));

    rig.fetch("/elsewhere")
        .ok()
        .stdout_has("302")
        .stdout_has("127.0.0.1:9/away");
    rig.fetch("/zipped").ok().stdout_has("502");
    let before = rig.shop.seen().len();

    let raw = |script: &str| rig.worker(&["grant", "use", GRANT, "--", "sh", "-c", script]);
    for script in [
        "curl -sS -i --path-as-is \"$SHOP_URL/../admin\"",
        "curl -sS -i --path-as-is \"$SHOP_URL/%2e%2e/admin\"",
        "curl -sS -i --path-as-is \"$SHOP_URL/..%2fadmin\"",
        "curl -sS -i --path-as-is \"$SHOP_URL/..;/admin\"",
        "curl -sS -i -X TRACE \"$SHOP_URL/one\"",
        "curl -sS -i \"$(dirname \"$SHOP_URL\")/0000/one\"",
    ] {
        raw(script).ok().stdout_has("403 Forbidden");
    }
    raw("curl -sS -i -X CONNECT \"$SHOP_URL/one\"").ok();
    assert_eq!(rig.shop.seen().len(), before);

    raw("curl -sS --request-target \"http://127.0.0.1:9/$(basename \"$SHOP_URL\")/whole\" \"$SHOP_URL\"").ok();
    let whole = rig.shop.seen().pop().unwrap();
    assert_eq!(whole.line, "GET /api/whole HTTP/1.1");

    raw("http_proxy=http://127.0.0.1:9 curl -sS \"$SHOP_URL/near\"").ok();

    raw("curl -sS -H 'Authorization: Bearer mine' -H 'Range: bytes=0-3' \"$SHOP_URL/own\"").ok();
    let own = rig.shop.seen().pop().unwrap();
    assert_eq!(
        own.header("authorization"),
        Some(format!("Bearer {MARKED}").as_str())
    );
    assert_eq!(own.header("range"), None);
}

#[test]
fn a_pass_ends_with_its_command_and_the_exit_code_comes_back() {
    let Some(rig) = Rig::new("broker-pass") else {
        return;
    };
    rig.allowed();
    let run = rig.worker(&[
        "grant",
        "use",
        GRANT,
        "--",
        "sh",
        "-c",
        "echo $SHOP_URL; exit 7",
    ]);
    run.code(7);
    assert_eq!(run.stderr, "");
    let old = format!("{}/one", run.stdout.trim());
    let late = std::process::Command::new("curl")
        .args(["-sS", "-i", &old])
        .env("FLEET_TASK_UID", &rig.uid)
        .output()
        .unwrap();
    let late = String::from_utf8_lossy(&late.stdout).into_owned();
    assert!(late.contains("403 Forbidden"), "{late}");
    assert!(late.contains("no longer good"), "{late}");
    assert_eq!(rig.shop.seen().len(), 0);
}

#[test]
fn a_new_value_replaces_the_old_one_at_once() {
    let Some(rig) = Rig::new("broker-replace") else {
        return;
    };
    rig.allowed();
    rig.fetch("/one").ok();
    let next = "marked-second-made-up-value";
    rig.types(&["secret", "add", "shop-token", "--label", "Shop"], next)
        .ok();
    rig.fetch("/two").ok();
    let sent = rig.shop.seen().pop().unwrap();
    assert_eq!(
        sent.header("authorization"),
        Some(format!("Bearer {next}").as_str())
    );
    let secret = || {
        let shown = rig.person(&["get", "secret", "shop-token"]);
        shown.ok();
        serde_json::from_str::<serde_json::Value>(&shown.stdout).unwrap()
    };
    let mut labelled = secret();
    labelled["metadata"]["labels"] = json!({"team": "orders"});
    rig.env.apply(labelled).ok();
    rig.types(&["secret", "add", "shop-token"], MARKED).ok();
    assert_eq!(secret()["metadata"]["labels"]["team"], "orders");
    rig.types(&["secret", "add", "tiny", "--label", "Tiny"], "short")
        .code(1)
        .stderr_has("8 characters");
    rig.person(&["secret", "sources"])
        .ok()
        .stdout_has("keyring  ready");
}

#[test]
fn another_task_cannot_use_an_address_that_it_saw() {
    let Some(rig) = Rig::new("broker-seen") else {
        return;
    };
    rig.allowed();
    let other = uid_of(&rig.env, "other");
    let script = format!(
        "curl -sS \"$SHOP_URL/mine\"; FLEET_TASK_UID={other} curl -sS -i \"$SHOP_URL/theirs\"; echo $SHOP_URL > {0}/address; while [ ! -e {0}/go ]; do sleep 0.05; done",
        rig.env.root.display()
    );
    std::thread::scope(|scope| {
        let run = scope.spawn(|| rig.worker(&["grant", "use", GRANT, "--", "sh", "-c", &script]));
        let address = eventually("the address", || {
            fs::read_to_string(rig.env.root.join("address"))
                .ok()
                .filter(|a| a.ends_with('\n'))
        });
        for uid in [Some(&other), None] {
            let mut curl = std::process::Command::new("curl");
            curl.args(["-sS", "-i", &format!("{}/stolen", address.trim())]);
            curl.env_remove("FLEET_TASK_UID");
            if let Some(uid) = uid {
                curl.env("FLEET_TASK_UID", uid);
            }
            let out = String::from_utf8_lossy(&curl.output().unwrap().stdout).into_owned();
            assert!(out.contains("403 Forbidden"), "{uid:?}: {out}");
        }
        fs::write(rig.env.root.join("go"), "").unwrap();
        run.join().unwrap().ok().stdout_has("403 Forbidden");
    });
    let lines: Vec<String> = rig.shop.seen().into_iter().map(|s| s.line).collect();
    assert_eq!(lines, ["GET /api/mine HTTP/1.1"]);
    let uses = rig.uses();
    let refused: Vec<_> = uses.iter().filter(|u| u["outcome"] == "refused").collect();
    assert_eq!(refused.len(), 3, "{uses:#?}");
    assert_eq!(refused[1]["callerUid"], json!(other));
}

#[test]
fn a_request_that_runs_is_cut_with_its_command_and_with_its_grant() {
    let Some(rig) = Rig::new("broker-stream") else {
        return;
    };
    rig.allowed();
    let cuts = || {
        let seen = rig.shop.seen();
        seen.iter().filter(|s| s.line.contains("was cut")).count()
    };
    let streams = |n: usize| {
        eventually(&format!("stream {n}"), || {
            let seen = rig.shop.seen();
            let started = seen.iter().filter(|s| s.line.contains("/stream"));
            (started.count() == n).then_some(())
        });
    };
    let go = rig.env.root.join("go");
    let stream = "curl -sSN -m 60 \"$SHOP_URL/stream\" >/dev/null 2>&1";
    let left_behind = format!(
        "{stream} & while [ ! -e {} ]; do sleep 0.05; done",
        go.display()
    );
    let run = |script: &str| rig.worker(&["grant", "use", GRANT, "--", "sh", "-c", script]);
    std::thread::scope(|scope| {
        let first = scope.spawn(|| run(&left_behind));
        streams(1);
        fs::write(&go, "").unwrap();
        first.join().unwrap().ok();
    });
    eventually("the first stream to be cut", || (cuts() == 1).then_some(()));
    std::thread::scope(|scope| {
        let run = scope.spawn(|| run(stream));
        streams(2);
        rig.person(&["grant", "end", GRANT]).ok();
        eventually("the second stream to be cut", || {
            (cuts() == 2).then_some(())
        });
        assert_ne!(run.join().unwrap().code, Some(0));
    });
}

#[test]
fn a_request_that_runs_is_cut_when_its_access_cannot_be_checked_for_long() {
    let Some(rig) = Rig::new("broker-unchecked") else {
        return;
    };
    rig.allowed();
    let seen = |what: &str| {
        let seen = rig.shop.seen();
        seen.iter().filter(|s| s.line.contains(what)).count()
    };
    let objects = rig.env.data.join("objects");
    let stream = "curl -sSN -m 60 \"$SHOP_URL/stream\" >/dev/null 2>&1";
    for (nth, text) in ["\"Read orders.\"", &rig.uid].into_iter().enumerate() {
        let kind = ["Grant", "Task"][nth];
        let file = files_that_hold(&objects, text)
            .into_iter()
            .find(|file| {
                let object: serde_json::Value =
                    serde_json::from_slice(&fs::read(file).unwrap()).unwrap();
                object["kind"] == kind
            })
            .expect("its file");
        std::thread::scope(|scope| {
            let run =
                scope.spawn(|| rig.worker(&["grant", "use", GRANT, "--", "sh", "-c", stream]));
            eventually("the stream", || (seen("/stream") == nth + 1).then_some(()));
            let whole = fs::read(&file).unwrap();
            fs::write(&file, "{").unwrap();
            std::thread::sleep(LONGER_THAN_THE_LOOK_FOR_ENDED_GRANTS);
            fs::write(&file, &whole).unwrap();
            std::thread::sleep(LONGER_THAN_THE_LOOK_FOR_ENDED_GRANTS);
            assert_eq!(seen("was cut"), nth, "a short doubt cut the request");
            fs::write(&file, "{").unwrap();
            eventually("the stream to be cut", || {
                (seen("was cut") == nth + 1).then_some(())
            });
            fs::write(&file, &whole).unwrap();
            assert_ne!(run.join().unwrap().code, Some(0));
        });
    }
}

#[test]
fn in_doubt_nothing_goes_out() {
    let Some(mut rig) = Rig::new("broker-doubt") else {
        return;
    };
    rig.allowed();
    rig.fetch("/one").ok();
    rig.ready_becomes("Ready");

    let grant = files_that_hold(&rig.env.data.join("objects"), "\"Read orders.\"")
        .into_iter()
        .next()
        .expect("the Grant's file");
    let whole = fs::read(&grant).unwrap();
    fs::write(&grant, "{").unwrap();
    rig.fetch("/two").code(1).stderr_has("could not read");
    fs::write(&grant, whole).unwrap();
    assert_eq!(rig.shop.seen().len(), 1);

    rig.stop();
    let log = rig.env.data.join("broker/uses.ndjson");
    const FULL: u64 = 8 * 1024 * 1024;
    fs::File::options()
        .write(true)
        .open(&log)
        .unwrap()
        .set_len(FULL)
        .unwrap();
    fs::create_dir_all(rig.env.data.join("broker/uses.1.ndjson/in-the-way")).unwrap();
    rig.start();
    rig.fetch("/three").ok().stdout_has("log of uses");
    assert_eq!(rig.shop.seen().len(), 1);
}

#[test]
fn a_short_lease_is_enough_with_and_without_a_service() {
    let env = support::Env::new("broker-lease");
    env.fleet(&["reconcile", "--lease-ttl-ms", "300"]).ok();
    let Some(rig) = Rig::new("broker-lease-service") else {
        return;
    };
    let config = fs::read_to_string(&rig.env.config).unwrap();
    let env = support::Env::new("broker-lease-config");
    let services = config.split("\n[broker").nth(1).unwrap();
    let own = fs::read_to_string(&env.config).unwrap();
    fs::write(&env.config, format!("{own}\n[broker{services}")).unwrap();
    env.fleet(&["reconcile", "--lease-ttl-ms", "2999"])
        .code(1)
        .stderr_has("lease");
    env.fleet(&["reconcile", "--lease-ttl-ms", "3000"]).ok();
}

#[test]
fn a_second_broker_does_not_take_the_place_of_the_first() {
    let Some(rig) = Rig::new("broker-second") else {
        return;
    };
    rig.allowed();
    let mut second = rig.env.command(&["broker"]);
    second.stdin(std::process::Stdio::piped());
    let second = support::wait(second.spawn().unwrap());
    second.code(1).stderr_has("another broker");
    rig.fetch("/one").ok();
}

#[test]
fn encoded_forms_of_the_value_are_masked_too() {
    let Some(rig) = Rig::new("broker-encoded") else {
        return;
    };
    let awkward = "made\"up/value\\of+marks=";
    rig.types(&["secret", "add", "shop-token"], awkward).ok();
    rig.ask();
    rig.fetch("/early").code(1).stderr_has("End your turn");
    rig.person(&["grant", "allow", GRANT, "--secret", "shop-token"])
        .ok();
    let shown = rig.fetch("/encoded");
    shown.ok().stdout_has("\"json\":\"***");
    for part in ["made", "value", "marks", "%6D%61%64%65"] {
        assert!(!shown.stdout.contains(part), "{part}: {}", shown.stdout);
    }
}

#[test]
fn a_command_gets_the_signal_that_stops_fleet() {
    let Some(rig) = Rig::new("broker-signal") else {
        return;
    };
    rig.allowed();
    let root = rig.env.root.display();
    let script = format!(
        "trap 'touch {root}/stopped; exit 9' TERM; touch {root}/started; while :; do sleep 0.05; done"
    );
    let mut cmd = rig
        .env
        .command(&["grant", "use", GRANT, "--", "sh", "-c", &script]);
    cmd.env("FLEET_TASK_UID", &rig.uid);
    let running = cmd.spawn().unwrap();
    eventually("the command", || {
        rig.env.root.join("started").exists().then_some(())
    });
    std::process::Command::new("kill")
        .arg(running.id().to_string())
        .status()
        .unwrap();
    support::wait(running).code(9);
    assert!(rig.env.root.join("stopped").exists());

    let script = format!("touch {root}/again; while [ ! -e {root}/go ]; do sleep 0.05; done");
    let fleet = format!(
        "trap '' HUP; exec '{}' --config '{}' grant use {GRANT} -- sh -c '{script}'",
        env!("CARGO_BIN_EXE_fleet"),
        rig.env.config.display()
    );
    let mut nohup = rig.env.shell(&fleet);
    nohup.env("FLEET_TASK_UID", &rig.uid);
    let running = nohup.spawn().unwrap();
    eventually("the command under nohup", || {
        rig.env.root.join("again").exists().then_some(())
    });
    std::process::Command::new("kill")
        .args(["-HUP", &running.id().to_string()])
        .status()
        .unwrap();
    std::thread::sleep(std::time::Duration::from_millis(200));
    fs::write(rig.env.root.join("go"), "").unwrap();
    support::wait(running).code(0);
}

const GUIDE: &str = include_str!("../../../docs/fleet/agent-access.md");

fn blocks(language: &str) -> Vec<&'static str> {
    GUIDE
        .split(&format!("```{language}\n"))
        .skip(1)
        .map(|rest| rest.split("```").next().expect("a closed block"))
        .collect()
}

#[test]
fn every_command_of_the_guide_runs_in_its_order() {
    let Some(mut rig) = Rig::new("broker-guide") else {
        return;
    };
    let section = blocks("toml").concat();
    let config = fs::read_to_string(&rig.env.config).unwrap();
    let before = config.split("\n[broker").next().unwrap();
    let here = format!("http://127.0.0.1:{}/api", rig.shop.port);
    let section = section.replace("https://api.example.com", &here);
    fs::write(&rig.env.config, format!("{before}\n{section}")).unwrap();
    rig.stop();
    rig.start();

    let bin = rig.env.root.join("bin");
    fs::create_dir_all(&bin).unwrap();
    let fleet = bin.join("fleet");
    let script = format!(
        "#!/bin/sh\nexec '{}' --config '{}' \"$@\"\n",
        env!("CARGO_BIN_EXE_fleet"),
        rig.env.config.display()
    );
    fs::write(&fleet, script).unwrap();
    fs::set_permissions(&fleet, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap());

    let mut shown = String::new();
    for line in blocks("sh").concat().lines() {
        let of_the_worker = ["fleet grant ask", "fleet grant use"]
            .iter()
            .any(|start| line.starts_with(start));
        let mut cmd = rig.env.shell(line);
        cmd.env("PATH", &path);
        if of_the_worker {
            cmd.env("FLEET_TASK", "exporter")
                .env("FLEET_TASK_UID", &rig.uid);
        }
        let out = support::wait_with_input(cmd, MARKED);
        out.ok();
        shown.push_str(&format!("$ {line}\n{}{}", out.stdout, out.stderr));
    }
    assert!(shown.contains("keyring  ready"), "{shown}");
    assert!(
        shown.contains("task/exporter/Access/exporter-shop"),
        "{shown}"
    );
    assert!(shown.contains("the worker can use it now"), "{shown}");
    assert!(shown.contains("GET 127.0.0.1/api/orders"), "{shown}");
    assert!(shown.contains("Grant/exporter-shop ended"), "{shown}");
    assert!(!shown.contains(MARKED), "{shown}");
    assert_eq!(rig.shop.seen().len(), 1);
}

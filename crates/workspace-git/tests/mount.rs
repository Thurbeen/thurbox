#![cfg(unix)]

use std::path::Path;
use std::process::Command;

const FRAME: &str = r#"
base=$1 program=$2
ask() { printf '{"root":"%s/root","key":"%s"%s}' "$base" "$2" "$3" | "$program" "$1"; }
make() { ask make "$1" ",\"urls\":[\"git+file://$base/app\"],\"preserveDays\":0"; echo; }
aside() { ls "$base/root/.set-aside/k" 2> /dev/null | wc -l; }
mkdir "$base/outside" "$base/app"
echo work > "$base/outside/kept"
cd "$base/app"
git init -q
echo ignored/ > .gitignore
git add .gitignore
git commit -q -m first
make k > /dev/null
tree=$base/root/k/app
cd "$base"
"#;

fn in_a_mount_namespace(script: &str) -> Option<String> {
    let tmp = tempfile::tempdir().expect("tempdir");
    let base = tmp.path().canonicalize().expect("its path");
    let run = |script: &str| {
        let mut command = Command::new("unshare");
        for (name, _) in std::env::vars().filter(|(name, _)| name.starts_with("GIT_")) {
            command.env_remove(name);
        }
        command
            .args(["-rm", "sh", "-ec", script, "sh"])
            .args([&base, Path::new(env!("CARGO_BIN_EXE_workspace-git"))])
            .env("HOME", &base)
            .env("GIT_AUTHOR_NAME", "Test")
            .env("GIT_AUTHOR_EMAIL", "test@example.invalid")
            .env("GIT_COMMITTER_NAME", "Test")
            .env("GIT_COMMITTER_EMAIL", "test@example.invalid")
            .output()
    };
    if !run("mount --bind \"$1\" \"$1\"").is_ok_and(|out| out.status.success()) {
        assert!(
            cfg!(not(target_os = "linux")) || std::env::var_os("CI").is_none(),
            "no private mount namespace here"
        );
        eprintln!("skipping: no private mount namespace here");
        return None;
    }
    let out = run(&format!("{FRAME}{script}")).expect("unshare");
    assert!(
        out.status.success(),
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let kept = std::fs::read_to_string(base.join("outside/kept")).unwrap_or_default();
    assert_eq!(kept, "work\n", "the file behind the mount");
    Some(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

#[test]
fn a_mount_in_an_ignored_folder_is_set_aside_and_expires_once_it_is_gone() {
    let said = in_a_mount_namespace(
        r#"
        mkdir -p "$tree/ignored/mnt"
        mount --bind "$base/outside" "$tree/ignored/mnt"
        ask release k
        test ! -e "$base/root/k"
        make other > /dev/null
        aside
        umount "$base"/root/.set-aside/k/*/ignored/mnt
        make another > /dev/null
        aside
        "#,
    );
    assert!(said.is_none_or(|said| said == "\"released\"\n1\n0"));
}

#[test]
fn a_mount_in_a_nested_repository_is_set_aside() {
    let said = in_a_mount_namespace(
        r#"
        git init -q "$tree/nested"
        cp "$tree/.gitignore" "$tree/nested"
        git -C "$tree/nested" add .gitignore
        git -C "$tree/nested" commit -q -m nested
        mkdir -p "$tree/nested/ignored/mnt"
        mount --bind "$base/outside" "$tree/nested/ignored/mnt"
        ask release k
        aside
        "#,
    );
    assert!(said.is_none_or(|said| said == "\"released\"\n1"));
}

#[test]
fn a_discard_sets_a_mount_aside() {
    let said = in_a_mount_namespace(
        r#"
        mkdir -p "$tree/ignored/mnt"
        mount --bind "$base/outside" "$tree/ignored/mnt"
        ask discard k
        aside
        "#,
    );
    assert!(said.is_none_or(|said| said == "\"discarded\"\n1"));
}

#[test]
fn a_make_that_finishes_a_release_sets_a_mount_aside() {
    let said = in_a_mount_namespace(
        r#"
        mkdir -p "$tree/ignored/mnt"
        mount --bind "$base/outside" "$tree/ignored/mnt"
        echo '{"urls":[],"dirs":[],"trees":[],"releasing":true}' > "$base/root/k/.fleet-workspace.json"
        make k | grep -c '"adopted":false'
        test ! -e "$tree/ignored"
        aside
        "#,
    );
    assert!(said.is_none_or(|said| said == "1\n1"));
}

#[test]
fn a_worktree_that_is_a_mount_point_goes_with_its_whole_directory() {
    let said = in_a_mount_namespace(
        r#"
        mount --bind "$base/outside" "$tree"
        ask release k
        test ! -e "$base/root/k"
        aside
        "#,
    );
    assert!(said.is_none_or(|said| said == "\"released\"\n1"));
}

#[test]
fn a_mount_over_the_whole_workspace_is_named_until_it_is_gone() {
    let said = in_a_mount_namespace(
        r#"
        mount --bind "$base/outside" "$base/root/k"
        ask release k | grep -c 'unknown.*is a mount point'
        test "$(ls -A "$base/outside")" = kept
        umount "$base/root/k"
        ask release k
        test ! -e "$base/root/k"
        "#,
    );
    assert!(said.is_none_or(|said| said == "1\n\"released\""));
}

#[test]
fn a_release_changes_nothing_while_the_mounts_cannot_be_read() {
    let said = in_a_mount_namespace(
        r#"
        mkdir -p "$tree/ignored/mnt"
        mount --bind "$base/outside" "$tree/ignored/mnt"
        find "$base/root/k" | sort > "$base/before"
        mount -t tmpfs none /proc
        ask release k
        find "$base/root/k" | sort | cmp - "$base/before"
        umount /proc
        ask release k
        test ! -e "$base/root/k"
        "#,
    );
    assert!(
        said.as_ref().is_none_or(|said| {
            said.contains("its mounts cannot be read") && said.ends_with("\"released\"")
        }),
        "{said:?}"
    );
}

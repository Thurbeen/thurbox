use fleet_api::Observation;

use crate::exec::Executed;

type Git<'a> = &'a dyn Fn(&[&str]) -> Observation<Executed>;

const SSH_ERROR_EXIT: i32 = 255;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Source {
    Checkout,
    Remote,
}

impl Source {
    pub fn of(url: &str) -> Source {
        if url.starts_with("git+file:") {
            Source::Checkout
        } else {
            Source::Remote
        }
    }
}

pub struct Worktree<'a> {
    pub source: Source,
    pub git: Git<'a>,
    pub out_of_time: &'a dyn Fn() -> bool,
}

struct MainBranch {
    tips: Vec<String>,
    branches: Vec<String>,
}

enum Reply {
    Printed(String),
    Refused,
    TimedOut,
}

pub fn changed(folders: &[String], worktree: &Worktree) -> Observation<Vec<String>> {
    match worktree.changed(folders) {
        Ok(changed) => Observation::Known(changed),
        Err(why) => Observation::Unknown { why },
    }
}

impl Worktree<'_> {
    fn changed(&self, folders: &[String]) -> Result<Vec<String>, String> {
        let mut listed = Vec::new();
        for folder in folders {
            let files = self.output(&["ls-files", "--stage", "-z", "--", &pathspec(folder)])?;
            if files.as_deref() != Some("") {
                listed.push((folder, files));
            }
        }
        if listed.is_empty() {
            return Ok(Vec::new());
        }
        let main = self.main_branch()?;
        let mut changed = Vec::new();
        for (folder, files) in listed {
            if !self.unchanged(&main, folder, files)? {
                changed.push(folder.clone());
            }
        }
        Ok(changed)
    }

    fn unchanged(
        &self,
        main: &MainBranch,
        folder: &str,
        files: Option<String>,
    ) -> Result<bool, String> {
        let Some(files) = files else {
            return Ok(false);
        };
        match self.with_linked(pathspec(folder), files)? {
            Some(paths) => self.same_as_main(main, &paths),
            None => Ok(false),
        }
    }

    fn output(&self, args: &[&str]) -> Result<Option<String>, String> {
        let mut reply = self.reply(args)?;
        if matches!(reply, Reply::TimedOut) {
            self.place_answers()?;
            reply = self.reply(args)?;
        }
        Ok(match reply {
            Reply::Printed(stdout) => Some(stdout),
            Reply::Refused | Reply::TimedOut => None,
        })
    }

    fn place_answers(&self) -> Result<(), String> {
        match self.reply(&["version"])? {
            Reply::TimedOut if !(self.out_of_time)() => {
                Err("the place of the workspace did not answer in time".into())
            }
            _ => Ok(()),
        }
    }

    fn reply(&self, args: &[&str]) -> Result<Reply, String> {
        if (self.out_of_time)() {
            return Ok(Reply::TimedOut);
        }
        match (self.git)(args) {
            Observation::Known(Executed::Exited {
                code: Some(0),
                stdout,
                ..
            }) => Ok(Reply::Printed(stdout)),
            Observation::Known(Executed::TimedOut { .. }) => Ok(Reply::TimedOut),
            Observation::Known(Executed::Exited {
                code: Some(code), ..
            }) if code != SSH_ERROR_EXIT => Ok(Reply::Refused),
            Observation::Known(Executed::Exited { .. }) => {
                Err(format!("git {} got no answer from the place", args[0]))
            }
            Observation::Known(Executed::Failed { why }) => {
                Err(format!("git {} did not run: {why}", args[0]))
            }
            Observation::Unknown { why } => Err(why),
        }
    }

    fn main_branch(&self) -> Result<MainBranch, String> {
        let listed = self
            .output(&[
                "for-each-ref",
                "--format=%(refname) %(symref)",
                "refs/remotes/origin/HEAD",
                "refs/remotes/origin/main",
                "refs/remotes/origin/master",
                "refs/heads/main",
                "refs/heads/master",
            ])?
            .unwrap_or_default();
        let refs: Vec<(&str, &str)> = listed
            .lines()
            .map(|line| line.split_once(' ').unwrap_or((line, "")))
            .collect();
        let has = |name: &str| refs.iter().any(|(have, _)| *have == name);
        let named_by_head = refs
            .iter()
            .find(|(name, _)| *name == "refs/remotes/origin/HEAD")
            .map(|(_, target)| target.trim_start_matches("refs/remotes/origin/"));
        let first_in = |place: &str| {
            ["main", "master"]
                .into_iter()
                .find(|branch| has(&format!("{place}/{branch}")))
        };
        let of_origin = named_by_head.or_else(|| first_in("refs/remotes/origin"));
        let of_checkout = || first_in("refs/heads").filter(|_| self.source == Source::Checkout);
        let mut branches = Vec::new();
        if let Some(default) = of_origin.or_else(of_checkout) {
            branches.push(format!("refs/remotes/origin/{default}"));
            if self.source == Source::Checkout {
                branches.push(format!("refs/heads/{default}"));
            }
        }
        let mut tips = branches.clone();
        if of_origin.is_none() {
            let worktrees = self.output(&["worktree", "list", "--porcelain"])?;
            tips.extend(main_checkout_head(&worktrees.unwrap_or_default()));
        }
        Ok(MainBranch { tips, branches })
    }

    fn same_as_main(&self, main: &MainBranch, paths: &[String]) -> Result<bool, String> {
        for tip in &main.tips {
            if self.same_in(tip, paths)? {
                return Ok(true);
            }
        }
        for branch in &main.branches {
            let base = self.output(&["merge-base", branch, "HEAD"])?;
            if let Some(base) = base
                && self.same_in(base.trim(), paths)?
            {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn same_in(&self, commit: &str, paths: &[String]) -> Result<bool, String> {
        let mut args = vec!["diff-index", "--cached", "--quiet", commit, "--"];
        args.extend(paths.iter().map(String::as_str));
        Ok(self.output(&args)?.is_some())
    }

    fn with_linked(&self, folder: String, files: String) -> Result<Option<Vec<String>>, String> {
        let (mut paths, mut files) = (vec![folder], files);
        loop {
            let Some(mut new) = self.link_targets(&files)? else {
                return Ok(None);
            };
            let whole_repository = pathspec("");
            if new.contains(&whole_repository) {
                return Ok(Some(vec![whole_repository]));
            }
            new.retain(|target| !paths.contains(target));
            if new.is_empty() {
                return Ok(Some(paths));
            }
            let mut args = vec!["ls-files", "--stage", "-z", "--"];
            args.extend(new.iter().map(String::as_str));
            let Some(listed) = self.output(&args)? else {
                return Ok(None);
            };
            files = listed;
            paths.extend(new);
        }
    }

    fn link_targets(&self, files: &str) -> Result<Option<Vec<String>>, String> {
        let mut targets = Vec::new();
        for entry in files.split('\0') {
            let Some((stage, path)) = entry.split_once('\t') else {
                continue;
            };
            let mut fields = stage.split(' ');
            let (Some("120000"), Some(blob)) = (fields.next(), fields.next()) else {
                continue;
            };
            let Some(target) = self.output(&["cat-file", "blob", blob])? else {
                return Ok(None);
            };
            targets.extend(within_repository(path, &target).map(|target| pathspec(&target)));
        }
        Ok(Some(targets))
    }
}

fn pathspec(path: &str) -> String {
    format!(":(top,literal,icase){path}")
}

fn main_checkout_head(worktrees: &str) -> Vec<String> {
    worktrees
        .lines()
        .take_while(|line| !line.is_empty())
        .filter_map(|line| line.strip_prefix("HEAD "))
        .map(str::to_string)
        .collect()
}

fn within_repository(link: &str, target: &str) -> Option<String> {
    let mut parts: Vec<&str> = link.split('/').collect();
    parts.pop();
    for part in target.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            name => parts.push(name),
        }
    }
    (!target.starts_with('/')).then(|| parts.join("/"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn exited(code: Option<i32>, stdout: &str) -> Observation<Executed> {
        Observation::Known(Executed::Exited {
            code,
            stdout: stdout.to_string(),
            stderr: String::new(),
        })
    }

    fn changed_when(
        source: Source,
        git: impl Fn(&[&str]) -> Observation<Executed>,
    ) -> Observation<Vec<String>> {
        let worktree = Worktree {
            source,
            git: &|args| match args {
                ["ls-files", ..] => exited(Some(0), "100644 abc 0\t.codex/config.toml\0"),
                ["version"] => exited(Some(0), "git version 2\n"),
                _ => git(args),
            },
            out_of_time: &|| false,
        };
        changed(&[".codex".to_string()], &worktree)
    }

    fn timed_out() -> Observation<Executed> {
        Observation::Known(Executed::TimedOut {
            stdout: String::new(),
            stderr: String::new(),
        })
    }

    fn a_linked_folder_equal_to_the_main_branch(args: &[&str]) -> Observation<Executed> {
        match args {
            ["version"] => exited(Some(0), "git version 2\n"),
            ["ls-files", .., ":(top,literal,icase).codex"] => {
                exited(Some(0), "120000 abc 0\t.codex\0")
            }
            ["ls-files", ..] => exited(Some(0), "100644 def 0\tshared/config.toml\0"),
            ["cat-file", ..] => exited(Some(0), "shared"),
            ["for-each-ref", ..] => exited(Some(0), "refs/remotes/origin/main \n"),
            _ => exited(Some(0), ""),
        }
    }

    #[test]
    fn a_git_command_that_fails_or_keeps_timing_out_counts_as_changed() {
        let folders = [".codex".to_string()];
        let found = |git: Git| {
            let worktree = Worktree {
                source: Source::Remote,
                git,
                out_of_time: &|| false,
            };
            changed(&folders, &worktree)
        };
        assert_eq!(
            found(&a_linked_folder_equal_to_the_main_branch),
            Observation::Known(Vec::new())
        );
        for answer in [exited(Some(128), ""), timed_out()] {
            for verb in ["ls-files", "cat-file", "for-each-ref", "diff-index"] {
                let got = found(&|args| {
                    if args[0] == verb {
                        answer.clone()
                    } else {
                        a_linked_folder_equal_to_the_main_branch(args)
                    }
                });
                assert_eq!(
                    got,
                    Observation::Known(folders.to_vec()),
                    "{verb}: {answer:?}"
                );
            }
        }
    }

    #[test]
    fn a_git_command_that_times_out_once_is_asked_again() {
        let slow = std::cell::Cell::new(true);
        let found = changed_when(Source::Remote, |args| match args[0] {
            "for-each-ref" if slow.replace(false) => timed_out(),
            "for-each-ref" => exited(Some(0), "refs/remotes/origin/main \n"),
            _ => exited(Some(0), ""),
        });
        assert_eq!(found, Observation::Known(Vec::new()));
    }

    #[test]
    fn a_place_where_every_command_times_out_leaves_the_settings_unknown() {
        let worktree = Worktree {
            source: Source::Remote,
            git: &|_| timed_out(),
            out_of_time: &|| false,
        };
        let found = changed(&[".codex".to_string()], &worktree);
        assert!(found.is_unknown(), "{found:?}");
    }

    #[test]
    fn a_comparison_that_is_out_of_time_counts_the_folder_as_changed() {
        let folders = [".codex".to_string()];
        let asked = std::cell::Cell::new(0);
        let worktree = Worktree {
            source: Source::Remote,
            git: &|args| {
                asked.set(asked.get() + 1);
                a_linked_folder_equal_to_the_main_branch(args)
            },
            out_of_time: &|| asked.get() >= 2,
        };
        assert_eq!(
            changed(&folders, &worktree),
            Observation::Known(folders.to_vec())
        );
        assert_eq!(asked.get(), 2, "nothing is asked after the time is over");
    }

    #[test]
    fn a_merge_base_that_times_out_counts_as_no_base() {
        for (source, want) in [
            (Source::Remote, vec![".codex".to_string()]),
            (Source::Checkout, Vec::new()),
        ] {
            let found = changed_when(source, |args| match args {
                ["for-each-ref", ..] => {
                    exited(Some(0), "refs/remotes/origin/main \nrefs/heads/main \n")
                }
                ["merge-base", "refs/remotes/origin/main", _] => timed_out(),
                ["merge-base", ..] => exited(Some(0), "base\n"),
                ["diff-index", _, _, "base", ..] => exited(Some(0), ""),
                _ => exited(Some(1), ""),
            });
            assert_eq!(found, Observation::Known(want));
        }
    }

    #[test]
    fn a_place_that_does_not_answer_leaves_the_settings_unknown() {
        for lost in [
            exited(Some(255), ""),
            exited(None, ""),
            Observation::Known(Executed::Failed {
                why: "no such program".into(),
            }),
        ] {
            for silent in ["for-each-ref", "merge-base", "diff-index"] {
                let found = changed_when(Source::Remote, |args| match args[0] {
                    verb if verb == silent => lost.clone(),
                    "for-each-ref" => exited(Some(0), "refs/remotes/origin/main \n"),
                    "merge-base" => exited(Some(0), "base\n"),
                    _ => exited(Some(1), ""),
                });
                assert!(
                    matches!(found, Observation::Unknown { .. }),
                    "{silent}: {found:?}"
                );
            }
        }
    }

    #[test]
    fn settings_equal_to_the_main_branch_are_unchanged_without_a_merge_base() {
        let found = changed_when(Source::Remote, |args| match args {
            ["for-each-ref", ..] => exited(Some(0), "refs/remotes/origin/main \n"),
            ["diff-index", _, _, "refs/remotes/origin/main", ..] => exited(Some(0), ""),
            _ => panic!("{args:?}"),
        });
        assert_eq!(found, Observation::Known(Vec::new()));
    }

    #[test]
    fn a_local_main_branch_counts_only_for_a_checkout() {
        for (source, want) in [
            (Source::Checkout, Vec::new()),
            (Source::Remote, vec![".codex".to_string()]),
        ] {
            let found = changed_when(source, |args| match args {
                ["for-each-ref", ..] => {
                    exited(Some(0), "refs/remotes/origin/main \nrefs/heads/main \n")
                }
                ["diff-index", _, _, "refs/heads/main", ..] => exited(Some(0), ""),
                _ => exited(Some(1), ""),
            });
            assert_eq!(found, Observation::Known(want));
        }
    }

    #[test]
    fn a_link_resolves_from_its_own_folder_and_never_out_of_the_repository() {
        for (link, target, want) in [
            (".codex", "tools/codex", Some("tools/codex")),
            (
                ".codex/config.toml",
                "../tools/c.toml",
                Some("tools/c.toml"),
            ),
            (".codex/a", "./b", Some(".codex/b")),
            (".codex", ".", Some("")),
            (".codex/all", "..", Some("")),
            (".codex", "../elsewhere", None),
            (".codex", "/etc/codex", None),
        ] {
            assert_eq!(within_repository(link, target).as_deref(), want, "{link}");
        }
    }
}

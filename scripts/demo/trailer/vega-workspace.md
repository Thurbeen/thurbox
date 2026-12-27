# This workspace

- The one project is `/home/demo/starfall`, a local git repository on `main`. Workspace URL of a
  Task: `git+file:///home/demo/starfall?branch=NAME#main`, NAME being the Task's name.
- Name the Tasks `enemies`, `score`, `neon` and, for the merge, `wrapup`; its branch is
  `arcade`. Every Task runs the harness `claude`.
- Everything is local: no remote, no push, no pull request. The commit on the Task's branch is
  the deliverable.
- A question of a worker goes to the user, never answer it yourself.
- The project is small. Preamble `Use the thurstack skill. Playbook: feature. Stage: build.`,
  with the settings `review.mode: off`, `learn: off`, and "no publish step". Keep a brief under
  ten lines: the goal, the files it owns, and that the project's AGENTS.md holds the rules. No
  release or monitoring Tasks.

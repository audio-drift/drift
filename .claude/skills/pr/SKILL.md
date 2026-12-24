---
name: pr
description: Opens a pull request for Drift, or writes or updates one's title and text, the way this repository's PRs are written. Use for /pr or when asked to open a PR ("открой PR", "коммит и PR"). Not for a release - prepare-release does that.
---

# Open a Drift pull request

Being asked for a PR covers the commit, the push of the worktree's branch and the PR, so don't ask again for those. It doesn't cover merging or pushing to master. Asked only for the text, show it and stop.

## 1. The branch

1. Be in the task's worktree, on its own branch, never master. `git status --short`: commit what belongs to the task, and nothing else. A file you don't know stays out, and you say so.
2. `git fetch origin`. If master has moved over the same files, `git rebase origin/master` and run the checks again.
3. `gh pr list --head <branch> --state all`. An open PR is updated, not doubled. If the branch's PR was merged, the work needs a new branch from `origin/master`.
4. If git says "Author identity unknown", leave the git config alone and pass the user's identity, from their earlier commits, for this one command: `git -c user.name=... -c user.email=... commit ...`.

## 2. What was checked

Before writing the text, have real results from after the last edit:

- code: `cargo fmt --all --check`, `cargo clippy --workspace --all-targets -- -D warnings` and `cargo test --workspace`, in `rust/`, with the number of tests passed;
- a change to how Drift behaves: the `checker` agent's verdict, its findings fixed or named in the text;
- documents only: that the files and names they mention exist.

What wasn't run goes under "Not checked", never as passed.

## 3. The text

The title says what the change does for the user, as a sentence with no prefix and no full stop, like the commits in master: "Play an artist's album in order before any mix". It becomes master's commit.

Write the text in English to a file outside the repository. Leave out a section that would be empty:

```markdown
<What was wrong or missing, as the user of Drift meets it, then what happens now. Two or three sentences.>

## What changes

- **<What the user sees or can do now.>** <What it was before, or why.>

## For the reviewer

<What the diff doesn't show: a decision and its reason, a new setting or a changed file format.>

## What could break

<What the change reaches, and what an older or a newer Drift makes of the settings, `likes.json` or `artists.json` it leaves. Say if it is hard to take back once released.>

## Checked

<The system, the commands and their results; which tests are new and that they fail without the change; what was tried by hand, and by whom.>

## Not checked

<Systems and cases nobody has run.>
```

A small change needs only the first paragraph and "Checked". `Closes #<n>` goes on a line of its own for an issue the PR finishes. A PR on top of one that isn't merged says so first, and which commits are its own.

The repository is public. Read the text once more as a stranger would: no keys, no paths of this computer, no names or addresses, no stream links (they hold the user's IP address). End it with the usual attribution.

## 4. Push and open

```sh
git push -u origin <branch>
gh pr create --base master --head <branch> --title "<title>" --body-file <file>
```

Changed what the window looks like? `gh` can't add pictures, so give the user the paths of the screenshots to attach.

Give the user the PR's link, what was not checked, and that merging is theirs to do.

---
name: prepare-release
description: Prepares a Drift release as a pull request - makes the branch release-vX.Y.Z, bumps the version in its three files, commits, pushes the branch and opens the PR. Use for /prepare-release vX.Y.Z or when asked to prepare a release or bump Drift's version ("подготовь релиз v0.9.7"). It doesn't tag or publish anything.
argument-hint: vX.Y.Z
---

# Prepare a Drift release

The version: `$ARGUMENTS`

Being asked for this covers the commit, the push of the release branch and the PR, so don't ask again for those. It
doesn't cover merging, pushing to master or tagging: a `v*` tag publishes the release to every user.

The branch and the tag have the `v` (`vX.Y.Z`); the files have it without (`X.Y.Z`), as
`windows.yml` compares the tag with `v` + `pkgver`.

## 1. Branch

1. The version must be `vX.Y.Z` (add a missing `v`). With none given, or another form, ask for it.
2. `git fetch origin --tags`. Stop and say so if:
   - the version isn't higher than the last tag's (`git tag --sort=-v:refname`);
   - the tag `vX.Y.Z` or the branch `release-vX.Y.Z` is there already, here or on `origin`
     (`git ls-remote origin refs/tags/vX.Y.Z refs/heads/release-vX.Y.Z`);
   - nothing was merged since the last tag (`git log --oneline <last tag>..origin/master`).
3. From the main checkout, make the branch in a worktree of its own, and work only there:

   ```sh
   git worktree add .claude/worktrees/release-vX.Y.Z -b release-vX.Y.Z --no-track origin/master
   ```

## 2. Version

1. `pkgbuild/PKGBUILD`: `pkgver=X.Y.Z`, and `pkgrel=1` if it is anything else.
2. `rust/drift-slint/Cargo.toml`: the package's `version = "X.Y.Z"`. The other two crates keep theirs.
3. `rust/Cargo.lock`: let cargo write it, as other packages may have the same version. In `rust/`:

   ```sh
   cargo update -p drift-slint --offline
   ```

4. `git diff -U0` must show the version's line in each of the three files (and `pkgrel`, if it changed) and nothing else.

The PR's checks run fmt, clippy and the tests, so don't repeat them here.

## 3. Commit, push, PR

1. Commit the three files as `Drift X.Y.Z`, with the usual attribution. If git says "Author identity unknown", leave
   the git config alone and pass the user's identity, from their earlier commits, for this one command:
   `git -c user.name=... -c user.email=... commit ...`.
2. `git push -u origin release-vX.Y.Z`
3. Write the PR's text to a file outside the repository: what goes out since the last tag, a line for each merged PR
   with its number, in words a user of Drift understands, then the usual attribution. Then:

   ```sh
   gh pr create --base master --head release-vX.Y.Z --title "Drift X.Y.Z" --body-file <file>
   ```

4. Give the user the PR's link and what is left to do: merge it, then push the tag `vX.Y.Z` on the merged commit in
   master, which builds and publishes the release. Do neither unless they ask.

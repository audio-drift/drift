---
name: triage
description: Sizes up a development task in Drift before any code is written, and hands a heavy one, or one that splits into parallel parts, to an orchestrator on Opus 5.6 xhigh, whose developers on Opus 5.6 low write the code while it reviews them and sends work back. Use at the start of a request to build, change, fix or refactor something in Drift, and for /triage ("оцени задачу", "запусти оркестратора"). Not for questions, reviews, texts, PRs or releases, and never inside a subagent or a delegated task.
argument-hint: <the task>
---

# Size up a task, then do it or hand it over

The task: `$ARGUMENTS`, or what the user has just asked for.

## 1. Size it up

Read, don't edit: the files in `architecture/` that CLAUDE.md's table names, and enough code to list what would change. A few minutes at most; if the size is still unclear by then, the task is heavy.

- **Parallel**: at least two parts that are each real work, change different files, and can each be built and tested without the other. Parts that meet in `engine.rs`, `app.rs` or `main.slint` are rarely that.
- **Heavy**: any of these:
  - it changes how the engine, the window and what is saved work together;
  - it changes a state machine or the order of `Message`s, where a mistake shows only later;
  - the cause or the design isn't known, and finding it is most of the work;
  - it takes several steps that each need a check before the next.
- **Ordinary**: everything else. Many files with the same mechanical edit are still ordinary.

If the user said which way to go, go that way. Otherwise tell them the verdict and the reason in one sentence, and go on without waiting for an answer.

**Ordinary**: do it as CLAUDE.md says, with no orchestrator. If it turns out heavy on the way, stop, and hand it over with what is already changed.

**Parallel or heavy**: section 2.

## 2. Start the orchestrator

One orchestrator, on `claude-opus-5-6` with effort `xhigh`:

- With T3 Code's tools: `delegate_task` with `target: {providerInstanceId: "claudeAgent", model: "claude-opus-5-6", options: {effort: "xhigh"}}`, in the shared checkout. `orchestrator_capabilities` has the provider's id if this one is refused.
- Without them: the `Agent` tool with `subagent_type: "general-purpose"`, `model: "opus"`, `effort: "xhigh"`.

If neither can give that model or effort, say so; don't quietly take another.

Its task is CLAUDE.md's brief, filled in, with these lines added:

```text
Role: you are the orchestrator. Read .claude/skills/triage/SKILL.md and follow section 3. You are asked to start subagents.
Verdict: <parallel or heavy, and why; the parts you see, as a suggestion>
```

From then until it reports, don't edit the worktree. When it does, go to section 4.

## 3. The orchestrator's work

You plan, write the briefs, review and put the parts together. Developers write the code.

**Plan.** Split the work into parts, each with its files, its cases and what it needs from another part. A heavy task that doesn't split is one part, or several in a row: don't invent parallel work. A decision that is the user's to make goes back in your report as a question, before code is written on a guess.

**Developers.** Start each with the `Agent` tool: `subagent_type: "general-purpose"`, `model: "opus"` (Opus 5.6; left out, the user's default for subagents applies, which may be an older one), `effort: "low"`, `run_in_background: false`. The effort stays low for every part: one that is too hard for it gets a more exact brief or is split further. The prompt is CLAUDE.md's brief, plus "You are a developer: do the work yourself, start no subagents, don't commit." Calls sent in one message run at the same time; three at once is the limit, as each builds Rust from nothing.

**Where they work.** Only one agent at a time edits a worktree.

- One part, or parts in a row: the task's worktree.
- Parts at the same time: each gets its own worktree, made by you from the task branch's `HEAD`, in the main checkout's `.claude/worktrees/` (`git worktree list` names the main checkout first):

  ```sh
  git worktree add <main checkout>/.claude/worktrees/<task>-<part> -b <task>-<part> --no-track HEAD
  ```

  Uncommitted changes don't come along. A part that needs them, or needs another part's code, waits its turn and is done in the task's worktree.

**Review each part** when it comes back: read the whole diff against the brief, not the developer's summary of it. Look at whether every case is met, whether the tests' output is real and covers them, whether anything outside "May change" was touched, and whether `architecture/` is still true. Something wrong goes back to a developer: a new blocking `Agent` in the same worktree, with the original brief, the findings (file, what is wrong, what must be true instead) and the word that the changes there are its starting point. Don't fix it yourself.

**Put parallel parts together** once each has passed, one after another, without commits:

```sh
git -C <part> add -N .
git -C <part> diff --binary HEAD > <temp folder>/<part>.patch
git -C <task worktree> apply --3way <temp folder>/<part>.patch
```

A conflict goes to a developer in the task's worktree, with both briefs. The files the parts share, such as the catalogs, need a look after each one.

**Check the whole** in the task's worktree: fmt, clippy and the tests, as in CLAUDE.md's Commands, run by a developer. If Drift behaves differently now, then the `checker` agent, with what was asked, the worktree and what is out of scope, and nothing about how it was done. Its findings go to a developer like your own, and what was fixed is checked again.

**When to stop.** After three rounds of fixes on the same part, stop and report what still fails and what was tried. The same finding twice means the brief or the plan is wrong: change that first.

**Clean up** only the worktrees and branches you made, and only once their patch is in the task's worktree and the whole has passed. Their changes are uncommitted, so git won't remove them as they are: in that part's worktree, `git reset --hard && git clean -fd`, then `git worktree remove` without `--force` and `git branch -d`. If you stopped early, leave them and name them in the report.

**Report**: CLAUDE.md's report, plus the parts and how many rounds each took, what the reviews and the checker found and how it ended, and the questions for the user.

## 4. When it reports

Its report is a claim, so look before you pass it on: `git status` and the diff in the task's worktree against what the user asked, and that the checks and the checker ran after the last edit. If something is missing or wrong, send it back to the same orchestrator (`t3_thread_send` to its thread, or `SendMessage`), with what must be true instead.

Then tell the user what changed, what was checked and what wasn't, any question left, and offer the local build. This skill commits and pushes nothing: that is still the user's word.

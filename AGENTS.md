# AGENTS.md

## Start every session

Follow [grow-together](https://github.com/BriarForge/skills/blob/main/grow-together/SKILL.md)
before planning, editing or building, including when resuming work. In each checkout,
check `git status -sb`, `git branch -vv` and `git remote -v`. Confirm the branch and its upstream.

On `rust`, pull with `git pull --no-rebase --ff-only origin rust` before creating a task branch.
For a dependency fork, first pull its tracked working branch, then run
`git fetch --no-tags upstream` and `git ls-remote --tags --refs upstream` if that remote exists.
Check upstream fixes before patching. Record each patch and pin the merged fork commit.

On a task branch, run `git pull --no-rebase --ff-only` from its own tracked branch.
Check that the second count in `git rev-list --left-right --count HEAD...@{upstream}` is zero.
If another writer is active, tracking is unclear or the pull fails, preserve local work and
resolve the problem before editing. Never auto-stash, reset or force a pull.

## Development

- All user-visible UI text must be translatable; never hard-code strings in UI code. Add each new string as a key in
  the right catalog's `crates/sharex-l10n/locales/<catalog>/en.yml` and use it through its generated key (for example
  `tr(m::AboutWindow_Changelog)`). Translate every new or changed string into all the other language files in that
  catalog folder in the same change.
- Commit your changes automatically when a task is done; don't wait to be asked. Keep each commit to one logical
  change.
- Before each commit, review the staged diff and make sure it contains no sensitive data, such as API keys, tokens,
  passwords, private keys, credentials, personal information or local machine paths and settings.
- Commit messages follow Conventional Commits 1.0.0: `<type>[optional scope][!]: <description>`, for example
  `feat(region): add layer-shell overlay surface` or `fix(uploaders): respect Retry-After header`. Put issue references
  in footers (`Fixes: #123`, `Refs: #123`), not in the header.
- After committing, push the task branch, open a pull request against `rust` in `ShareX/ShareX-GPUI` (not the
  `upstream` remote), and merge it yourself with a merge commit (no squash or rebase).
- Once the pull request is merged, delete its branch both on GitHub and locally, so no merged branches are left
  behind.
- Never force-push to any branch (including `--force-with-lease`).
- When a task is complete, update the debug build with an incremental `cargo build` (no `cargo clean`) so
  `target\debug\sharex.exe` is always up to date. If that `sharex.exe` is running, stop it first so the build can
  replace the file. Match the process by its path, never by name alone: the C# ShareX also runs as `ShareX.exe` and
  must be left alone.

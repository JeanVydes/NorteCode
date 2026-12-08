# Contributing

How changes reach this repository. `main` and `dev` are protected: nothing is
pushed to them directly.

## Branches

- `main` is the released line. It only moves through a merge the maintainer
  performs by hand, from `dev`.
- `dev` is the integration line. Every change lands here first.
- Work branches are short-lived and start from `dev`:
  `feat/<topic>`, `fix/<topic>`, `ci/<topic>`, `docs/<topic>`.

## Flow

1. Start from an up-to-date `dev`.

   ```sh
   git fetch origin
   git switch dev
   git pull --ff-only origin dev
   git switch -c feat/<topic>
   ```

2. Change, commit, push the branch.

   ```sh
   git add -A
   git commit -m "feat: describe the change in the imperative mood"
   git push -u origin feat/<topic>
   ```

3. Open the pull request **against `dev`**, never against `main`.

   ```sh
   gh pr create --base dev --head feat/<topic>
   ```

4. Wait for CI. The required check is `fmt, clippy, test`.
5. Merge with squash or rebase: `dev` requires a linear history.

   ```sh
   gh pr merge --squash
   ```

6. GitHub deletes the head branch on merge. Locally:

   ```sh
   git switch dev && git pull --ff-only
   git branch -d feat/<topic>
   ```

## Releasing

A maintainer merges `dev` into `main` through a pull request, and publishes a
tag `v<version>` matching the workspace version in `Cargo.toml`. The release
workflow runs CI first and refuses a tag that does not match the version.

## Merge rules

| Branch | Direct push | Force push | Delete | Pull request | Linear history |
| ------ | ----------- | ---------- | ------ | ------------ | -------------- |
| `main` | no          | no         | no     | required     | no             |
| `dev`  | no          | no         | no     | required     | yes            |

Agents must never merge, squash, rebase or enable auto-merge on a pull request:
merging is the maintainer's decision.

#!/usr/bin/env bash
set -euo pipefail

# Shared cache and offline misses.
(
  set -eu
  demo=$(mktemp -d)
  trap 'rm -rf -- "$demo"' EXIT
  git init -q -b main "$demo/source"
  git -C "$demo/source" config user.name 'Fixture Author'
  git -C "$demo/source" config user.email 'fixture@example.invalid'
  git -C "$demo/source" config core.hooksPath /dev/null
  git -C "$demo/source" config commit.gpgSign false

  printf 'A\n' > "$demo/source/version.txt"
  git -C "$demo/source" add version.txt
  git -C "$demo/source" commit -qm 'Version A'
  first=$(git -C "$demo/source" rev-parse HEAD)
  printf 'B\n' > "$demo/source/version.txt"
  git -C "$demo/source" commit -qam 'Version B'
  second=$(git -C "$demo/source" rev-parse HEAD)

  mkdir "$demo/cache" "$demo/project-a" "$demo/project-b"
  cached="$demo/cache/source.git"
  git -c protocol.file.allow=always clone -q --bare --no-local -- "$demo/source" "$cached"
  git -C "$demo/source" commit --allow-empty -qm 'Only in the origin'
  missing=$(git -C "$demo/source" rev-parse HEAD)
  mv "$demo/source" "$demo/source-moved"
  test ! -e "$demo/source"
  test "$(git -C "$demo/project-a" --git-dir="$cached" show "$first:version.txt")" = A
  test "$(git -C "$demo/project-b" --git-dir="$cached" show "$second:version.txt")" = B
  printf 'Project A reads version A, project B reads version B.\n'

  if git --git-dir="$demo/cache/missing.git" cat-file -e "$first" 2>/dev/null; then
    printf 'Unexpectedly read a missing cache entry.\n' >&2
    exit 1
  fi
  if git --git-dir="$cached" cat-file -e "$missing^{commit}" 2>/dev/null; then
    printf 'Unexpectedly read an uncached commit.\n' >&2
    exit 1
  fi
  printf 'Detected the missing cache entry and uncached commit.\n'
)

# Moved tags, exact references, and non-commit objects.
(
  set -eu
  demo=$(mktemp -d)
  trap 'rm -rf -- "$demo"' EXIT
  git init -q -b main "$demo"
  cd "$demo"
  git config user.name 'Fixture Author'
  git config user.email 'fixture@example.invalid'
  git config core.hooksPath /dev/null
  git config commit.gpgSign false

  printf 'A\n' > version.txt
  git add version.txt
  git commit -qm 'Version A'
  first=$(git rev-parse HEAD)
  git tag --no-sign -a v0.1 -m 'Version A'
  pinned=$(git rev-parse --verify 'refs/tags/v0.1^{commit}')
  test "$pinned" = "$first"
  test "$(git cat-file -t refs/tags/v0.1)" = tag

  printf 'B\n' > version.txt
  git commit -qam 'Version B'
  second=$(git rev-parse HEAD)
  git branch v0.1
  test "$(git rev-parse --verify refs/heads/v0.1)" = "$second"
  test "$(git rev-parse --verify 'refs/tags/v0.1^{commit}')" = "$first"

  git tag --no-sign -f v0.1 "$second"
  current=$(git rev-parse --verify 'refs/tags/v0.1^{commit}')
  test "$current" = "$second"
  test "$current" != "$pinned"
  test "$(git show "$pinned:version.txt")" = A
  test "$(git show "$current:version.txt")" = B
  printf 'Pinned commit %s returns A\n' "$pinned"
  printf 'Current tag   %s returns B\n' "$current"

  if git rev-parse --verify 'refs/tags/missing^{commit}' >/dev/null 2>&1; then
    printf 'Unexpectedly resolved a missing tag.\n' >&2
    exit 1
  fi
  printf 'Rejected the missing tag as expected.\n'

  git tag --no-sign tree-only "$(git rev-parse 'HEAD^{tree}')"
  if git rev-parse --verify 'refs/tags/tree-only^{commit}' >/dev/null 2>&1; then
    printf 'Unexpectedly resolved a tree tag as a commit.\n' >&2
    exit 1
  fi
  printf 'Rejected the tree tag as expected.\n'
)

#!/usr/bin/env bash
# Cuts a release: runs the tests, sets the version in package.json, commits, tags vX.Y.Z, pushes,
# and creates the GitHub release. .github/workflows/release.yml then builds the binaries and
# attaches them. DRY_RUN=1 checks everything and prints what it would do.
set -euo pipefail

version="${1:-}"
dry="${DRY_RUN:-0}"

die() {
  echo "release: $*" >&2
  exit 1
}

# patch, minor or major bumps the version in package.json.
current="$(node -p 'require("./package.json").version')"
if [[ "$version" =~ ^(patch|minor|major)$ ]]; then
  IFS=. read -r major minor patch <<<"$current"
  case "$version" in
    patch) version="$major.$minor.$((patch + 1))" ;;
    minor) version="$major.$((minor + 1)).0" ;;
    major) version="$((major + 1)).0.0" ;;
  esac
  echo "release: $current -> $version"
fi
tag="v$version"

run() {
  if [[ "$dry" == 1 ]]; then
    echo "+ $*"
  else
    "$@"
  fi
}

[[ "$version" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || die "usage: make release VERSION=x.y.z|patch|minor|major"
[[ "$(git branch --show-current)" == main ]] || die "switch to main first"
[[ -z "$(git status --porcelain)" ]] || die "commit or stash your changes first"
command -v gh >/dev/null || die "needs the GitHub CLI (gh)"
gh auth status >/dev/null 2>&1 || die "log in with: gh auth login"

git fetch --quiet origin main --tags
[[ "$(git rev-parse HEAD)" == "$(git rev-parse origin/main)" ]] || die "main differs from origin/main: pull or push first"
! git rev-parse --quiet --verify "refs/tags/$tag" >/dev/null || die "$tag already exists"

newest="$(printf '%s\n%s\n' "$current" "$version" | sort -V | tail -n 1)"
[[ "$newest" == "$version" ]] || die "$version is older than the current version, $current"

npm test

if [[ "$current" != "$version" ]]; then
  run npm version "$version" --no-git-tag-version
  run git commit --quiet -am "chore: release $tag"
fi
run git tag -a "$tag" -m "$tag"
run git push --quiet origin main "$tag"
run gh release create "$tag" --title "$tag" --generate-notes --verify-tag

if [[ "$dry" == 1 ]]; then
  echo "dry run: nothing was changed"
else
  echo "released $tag: the binaries are attached once the release workflow finishes"
fi

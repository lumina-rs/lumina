#!/bin/sh
# review_renders.sh - Show every rendered scene a branch changed.
#
# Usage: scripts/review_renders.sh [base-ref]     (default: origin/main)
#
# Runs the visual tests on this machine with LUMINA_RENDER_DIR set, so each
# test writes its renders instead of only asserting on them: once on the
# working tree, and once at the merge-base of HEAD and base-ref. Then the
# review_page example (lumina::testing::write_review_page) compares the two
# sets image by image and writes target/review/index.html: every scene that
# moved, with the base, the branch and a diff side by side. One GPU renders
# both runs, so an unchanged scene is byte-identical and no tolerance is
# involved; any GPU will do.
#
# The base builds in a detached worktree beside the repository's main
# checkout, ../<repository>-review-base (a sibling, because path dependencies
# such as ../fontdf and ../lumina are found by relative path), without
# incremental caches: the base moves only with main, and the caches would add
# half again to its size. Every checkout of the repository shares it, so a
# branch's worktree reuses its build instead of making its own; run one review
# at a time per repository. Its renders are kept in its target/review and
# reused while the merge-base, Cargo.lock, the features, the tests, the path
# dependencies' checkouts, the GPU and its driver and the OS release all stay
# the same, so a branch under review renders only its own side.
#
# lumina-ui's scripts/review_renders.sh is this script with lumina-ui's
# features and tests: a fix to one belongs in both.
set -eu

root=$(git rev-parse --show-toplevel)
base_ref=${1:-origin/main}
base=$(git -C "$root" merge-base HEAD "$base_ref")
main=$(dirname "$(git -C "$root" rev-parse --path-format=absolute --git-common-dir)")
base_tree="$(dirname "$main")/$(basename "$main")-review-base"
out="$root/target/review"
cache="$base_tree/target/review/$base"
features=testing,hdr,text-sdf,svg,color-fonts
tests='--test visual --test features -- --ignored'

# The checkouts of the path dependencies, other than this one. The base
# builds against these same checkouts, so its renders are only as current as
# they are. A package cargo tree has printed before ends in "(*)" instead, so
# each is read from its first line.
packages=$(cd "$root" && cargo tree --quiet --prefix none --format '{p}' \
    --features "$features" --edges normal,build,dev)
deps=$(printf '%s\n' "$packages" | sed -n 's/^[^(]* (\(\/[^)]*\))$/\1/p' | sort -u | grep -vxF "$root" || true)

# <checkout> <label> <render dir> [NAME=value ...]: renders into the dir with
# the extra environment, logging to $out/<label>.log, and reports the tests
# that failed. A failing test still renders what it reached, so failures are
# listed, not fatal.
render() {
    checkout=$1 label=$2 dir=$3
    shift 3
    echo "rendering $label ($(git -C "$checkout" rev-parse --short HEAD)$( [ "$label" = head ] && ! git -C "$checkout" diff --quiet HEAD && echo ' + working tree'))"
    # Prefer cargo-nextest when installed: nextest runs each test in its own
    # process, avoiding the Linux Vulkan loader multi-threaded instance crash.
    # $tests is a list of arguments, split on purpose.
    if cargo nextest --version >/dev/null 2>&1; then
        (cd "$checkout" && env "$@" LUMINA_RENDER_DIR="$dir" cargo nextest run --no-fail-fast \
            --features "$features" --test visual --test features --run-ignored only) > "$out/$label.log" 2>&1 || true
    else
        (cd "$checkout" && env "$@" LUMINA_RENDER_DIR="$dir" cargo test --no-fail-fast \
            --features "$features" $tests) > "$out/$label.log" 2>&1 || true
    fi
    grep -E '^test .* FAILED$|^[[:space:]]*FAIL \[|^error(\[|:)' "$out/$label.log" | sed "s/^/  $label: /" || true
}

common_dir() {
    git -C "$1" rev-parse --path-format=absolute --git-common-dir 2>/dev/null || true
}

# What a checkout holds: its commit, its changes to tracked files, and its
# untracked files by name and content.
checkout_state() {
    git -C "$1" rev-parse HEAD
    git -C "$1" diff HEAD | cksum
    (cd "$1" && git ls-files -z --others --exclude-standard | xargs -0 cksum)
}

# What the base's renders depend on besides the GPU, which the run records
# beside them (lumina's testing::RENDERER_FILE). Metal reports no driver
# version, so the OS release stands in for it.
key() {
    printf '%s\n' "$base" "$(cksum < "$root/Cargo.lock")" "$features" "$tests" "$(uname -sr)"
    printf '%s\n' "$deps" | while IFS= read -r dep; do
        [ -z "$dep" ] || { echo "$dep"; checkout_state "$dep"; }
    done
}

start=$(date +%s)
mkdir -p "$out"
rm -rf "$out/head" "$out/base" "$out/diff" "$out/index.html" "$out/head.log" "$out/base.log"
render "$root" head "$out/head"

if [ -f "$cache/KEY" ] && [ "$(cat "$cache/KEY")" = "$(key)" ] &&
    cmp -s "$cache/RENDERER" "$out/head/RENDERER"; then
    echo "reusing the base's renders ($(git -C "$root" rev-parse --short "$base"))"
else
    # The base is this repository's own worktree or nothing: a directory that
    # only shares the name is left alone, and so is a worktree with local
    # changes, which would render as the base.
    if [ -e "$base_tree" ]; then
        if [ "$(common_dir "$base_tree")" != "$(common_dir "$root")" ] ||
            [ "$(git -C "$base_tree" rev-parse --show-toplevel 2>/dev/null)" != "$base_tree" ]; then
            echo "$base_tree exists but is not a worktree of this repository; move it aside and run again" >&2
            exit 1
        fi
        if [ -n "$(git -C "$base_tree" status --porcelain --untracked-files=no)" ]; then
            echo "$base_tree has local changes, which would render as the base; discard them and run again" >&2
            exit 1
        fi
        git -C "$base_tree" checkout --quiet --detach "$base"
    else
        # A worktree whose directory was deleted is still registered until pruned.
        git -C "$root" worktree prune
        git -C "$root" worktree add --quiet --detach "$base_tree" "$base"
    fi
    # Cargo.lock is not tracked: the base builds with the crates this checkout does.
    cp "$root/Cargo.lock" "$base_tree/Cargo.lock"

    rm -rf "$cache"
    render "$base_tree" base "$cache" CARGO_INCREMENTAL=0
    mkdir -p "$cache"
    # A run that rendered nothing (a base that failed to build) is not kept.
    if [ -n "$(find "$cache" -name '*.png' | head -n 1)" ]; then
        key > "$cache/KEY"
    fi
fi
# Renders of earlier merge-bases are of no further use.
for dir in "$base_tree"/target/review/*; do
    [ "$dir" = "$cache" ] || rm -rf "$dir"
done
cp -R "$cache" "$out/base"

# The tests' features, so the example links the library they built.
(cd "$root" && cargo run --quiet --features "$features" --example review_page -- "$out")
echo "($(( $(date +%s) - start )) s)"

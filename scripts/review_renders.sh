#!/bin/sh
# review_renders.sh - Show every rendered scene a branch changed.
#
# Usage: scripts/review_renders.sh [base-ref]     (default: origin/main)
#
# Runs the visual tests twice on this machine, once at the merge-base of HEAD
# and base-ref and once on the working tree, with LUMINA_RENDER_DIR set so
# each test writes its renders instead of only asserting on them. Then it
# compares the two sets image by image and writes target/review/index.html:
# every scene that moved, with the base, the branch and a diff side by side.
# One GPU renders both runs, so an unchanged scene is byte-identical and no
# tolerance is involved; any GPU will do.
#
# The base builds in a detached worktree beside this checkout,
# ../<checkout>-review-base, kept between runs so its build is incremental.
# It has to be a sibling: lumina finds ../fontdf by relative path.
set -eu

root=$(git rev-parse --show-toplevel)
base_ref=${1:-origin/main}
base=$(git -C "$root" merge-base HEAD "$base_ref")
base_tree="$(dirname "$root")/$(basename "$root")-review-base"
out="$root/target/review"
features=testing,hdr,text-sdf,svg

common_dir() {
    git -C "$1" rev-parse --path-format=absolute --git-common-dir 2>/dev/null || true
}

# The base is this repository's own worktree or nothing: a directory that only
# shares the name is left alone, and so is a worktree with local changes,
# which would render as the base.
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

rm -rf "$out"
mkdir -p "$out"

# <checkout> <name>: renders into $out/<name>, logging to $out/<name>.log, and
# reports the tests that failed. A failing test still renders what it reached,
# so failures are listed, not fatal.
render() {
    echo "rendering $2 ($(git -C "$1" rev-parse --short HEAD)$( [ "$2" = head ] && ! git -C "$1" diff --quiet HEAD && echo ' + working tree'))"
    (cd "$1" && LUMINA_RENDER_DIR="$out/$2" cargo test --features "$features" \
        --test visual --test features --no-fail-fast -- --ignored) > "$out/$2.log" 2>&1 || true
    grep -E '^test .* FAILED$|^error(\[|:)' "$out/$2.log" | sed "s/^/  $2: /" || true
}

start=$(date +%s)
render "$base_tree" base
render "$root" head
cargo run --quiet --release --manifest-path "$root/scripts/review_renders/Cargo.toml" -- "$out"
echo "($(( $(date +%s) - start )) s)"

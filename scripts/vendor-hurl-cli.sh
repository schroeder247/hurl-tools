#!/usr/bin/env bash
# Vendors the `hurl` binary's CLI sources (main.rs, run.rs, cli/) from the hurl crate
# into hurl-embedded/src/vendor so hurl-tools can run the exact Hurl CLI in-process.
#
# The hurl crate only publishes its library; the CLI front end lives in the binary
# target. These files use only the public library API, so they compile unchanged
# apart from the entry point, which takes its arguments instead of reading argv.
#
# The library itself goes to vendor/hurl, which the workspace builds in place of the
# published crate ([patch.crates-io] in Cargo.toml). scripts/hurl-inspect.patch adds the
# one thing it lacks: a way for the debugger to follow a request (src/runner/inspect.rs
# and the lines that call it).
#
# Usage: scripts/vendor-hurl-cli.sh [VERSION]   (defaults to the version in Cargo.lock)
set -euo pipefail

root="$(cd "$(dirname "$0")/.." && pwd)"
version="${1:-$(awk '/^name = "hurl"$/{getline; gsub(/version = |"/,""); print}' "$root/Cargo.lock")}"
# The workspace no longer downloads the published crate: a throwaway one does, so cargo
# checks what it gets.
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
mkdir "$work/src" && touch "$work/src/lib.rs"
printf '[package]\nname = "fetch"\nversion = "0.0.0"\nedition = "2021"\n[dependencies]\nhurl = "=%s"\n[workspace]\n' "$version" > "$work/Cargo.toml"
cargo fetch --manifest-path "$work/Cargo.toml" >/dev/null
src="$(find "${CARGO_HOME:-$HOME/.cargo}/registry/src" -maxdepth 2 -type d -name "hurl-$version" | head -n1)"
[ -n "$src" ] || { echo "hurl-$version not found in the cargo registry" >&2; exit 1; }

dest="$root/hurl-embedded/src/vendor"
rm -rf "$dest"
mkdir -p "$dest"
cp -R "$src/src/cli" "$dest/cli"
cp "$src/src/run.rs" "$dest/run.rs"

# main.rs becomes entry.rs: `fn main()` -> `pub fn main_with_args(args)`.
sed -e 's/^fn main() -> ExitCode {/pub fn main_with_args<I, T>(args: I) -> ExitCode\nwhere\n    I: IntoIterator<Item = T>,\n    T: Into<std::ffi::OsString> + Clone,\n{/' \
    -e 's/^    let args = env::args_os();$/    let args: Vec<std::ffi::OsString> = args.into_iter().map(Into::into).collect();/' \
    -e 's/^mod cli;$//' -e 's/^mod run;$//' \
    "$src/src/main.rs" > "$dest/entry.rs"
grep -q 'pub fn main_with_args' "$dest/entry.rs" || { echo "entry point patch failed" >&2; exit 1; }

# hurl-tools runs a copy of a file whose request a hook changed: Hurl reads that copy's
# text but keeps the real file's name in messages and reports (see `read_input` in lib.rs).
sed -i.bak 's/^        let content = filename.read_to_string();$/        let content = crate::read_input(\&filename);/' "$dest/run.rs" && rm "$dest/run.rs.bak"
grep -q 'crate::read_input' "$dest/run.rs" || { echo "input patch failed" >&2; exit 1; }

# Reports have secrets redacted: hurl-tools takes the captured values from the results
# themselves, to give them to the requests it runs next (see `keep_captured` in lib.rs).
sed -i.bak 's/^    \/\/ Compute duration of the test here to not take reports writings into account\.$/    crate::keep_captured(\&runs);\n\n&/' "$dest/entry.rs" && rm "$dest/entry.rs.bak"
grep -q 'crate::keep_captured' "$dest/entry.rs" || { echo "captures patch failed" >&2; exit 1; }

# The CLI reports its own package version; pin it to the vendored Hurl version.
# The debugger reads variables as `--variable` does (hurl-embedded/src/inspect.rs).
sed -i.bak 's/^mod variables;$/pub(crate) mod variables;/' "$dest/cli/options/mod.rs" && rm "$dest/cli/options/mod.rs.bak"
grep -q '^pub(crate) mod variables;' "$dest/cli/options/mod.rs" || { echo "variables patch failed" >&2; exit 1; }
sed -i.bak "s/env!(\"CARGO_PKG_VERSION\")/\"$version\"/" "$dest/cli/options/mod.rs" && rm "$dest/cli/options/mod.rs.bak"

cat > "$dest/README.md" <<MD
Vendored from hurl $version (Apache-2.0, Copyright Orange). Regenerate with
\`scripts/vendor-hurl-cli.sh\`; do not edit by hand. See ../lib.rs for how it is wired in.
MD
printf "%s" "$version" > "$dest/HURL_VERSION"
echo "Vendored hurl $version CLI into $dest"

lib="$root/vendor/hurl"
rm -rf "$lib"
mkdir -p "$lib"
cp -R "$src/src" "$src/native" "$src/build.rs" "$lib/"
rm -r "$lib/src/cli" "$lib/src/main.rs" "$lib/src/run.rs"
# Without the binary, its tests and its lints (warnings in it are not ours to fix).
awk '/^\[/ { skip = /^\[\[(bin|test)\]\]/ || /^\[lints/ } !skip' "$src/Cargo.toml" > "$lib/Cargo.toml"
printf '[lints.rust]\ndeprecated = "allow"\n' >> "$lib/Cargo.toml"
patch --directory="$lib" --strip=1 --forward --no-backup-if-mismatch < "$root/scripts/hurl-inspect.patch"
cat > "$lib/README.md" <<MD
The library of hurl $version (Apache-2.0, Copyright Orange) with \`scripts/hurl-inspect.patch\`
applied, which lets the debugger follow a request. Regenerate with
\`scripts/vendor-hurl-cli.sh\`; do not edit by hand. To change the patch, edit the files
here and update it with \`diff -ruN\` against the published crate.
MD
echo "Vendored the hurl $version library into $lib"

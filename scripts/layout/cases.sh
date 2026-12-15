#!/usr/bin/env bash
# Exercise the real check against a small, independent Git index.
set -euo pipefail

root=$(cd "$(dirname "$0")/../.." && pwd)
scratch=$(mktemp -d)
trap 'rm -rf -- "$scratch"' EXIT
cd "$scratch"
git init -q
mkdir -p scripts/layout modules/{syntax/{api,vendor},spell/api} tests/nested
mkdir -p modules/spell/src/personal/case
cp "$root/scripts/check-layout.sh" scripts/
touch modules/syntax/apis.h modules/syntax/api/syntax.{syntax,view}.fipe
touch modules/spell/api/spell.spell{,_open,_personal,_query,_format}.fipe
touch modules/spell/src/personal/case/data.rs
long=scripts/layout/long-files.txt
inline=scripts/layout/inline-tests.txt

lines() {
    printf '%*s' "$1" '' | tr ' ' '\n' > "$2"
}

passes() {
    local out
    out=$(scripts/check-layout.sh) || { echo "$out"; exit 1; }
    [[ -z "$out" ]] || { echo "unexpected output: $out"; exit 1; }
}

fails() {
    local out status=0
    out=$(scripts/check-layout.sh) || status=$?
    if [[ $status != 1 || $out != "$1:"*"$2"* || $out == *$'\n'* ]]; then
        echo "expected one failure for $1 ($2), got $status [$out]"
        exit 1
    fi
}

lines 1100 old.rs
echo 'old.rs 1100' > "$long"
echo 'src.rs' > "$inline"
echo '#[cfg(test)] mod unit {}' > src.rs
echo '#[cfg(test)] mod tests;' > lib.rs
for path in tests.rs view_tests.rs tests/nested/body.rs; do
    cp src.rs "$path"
done
lines 1000 edge.rs
lines 5000 guide.md
lines 1001 modules/syntax/vendor/parser.c
lines 1001 modules/syntax/apis.h
lines 1001 modules/spell/api/spell.spell.fipe
lines 1001 modules/spell/src/personal/case/data.rs
lines 1001 plain
lines 1001 sample.s
git add -- scripts modules tests *.rs guide.md plain sample.s
lines 1001 untracked.rs
passes

printf x >> edge.rs
fails edge.rs "1001 lines"
lines 1000 edge.rs

for ext in rs sh py lua scm fipe c h ts mjs html; do
    path="new file.$ext"
    lines 1001 "$path"
    git add -- "$path"
    fails "$path" '1001 lines'
    git rm -qf -- "$path"
done
echo '#!/bin/sh' > build
cat edge.rs >> build
git add -- build
fails build '1001 lines'
git rm -qf build

lines 1101 old.rs
fails old.rs '1101 lines'
lines 1050 old.rs
fails old.rs '1050 lines'
echo 'old.rs 1050' > "$long"
passes
lines 1000 old.rs
fails old.rs 'remove'
: > "$long"
passes
echo 'gone.py 1234' > "$long"
fails gone.py 'remove'
: > "$long"

echo '#[cfg(test)] mod unit {}' >> lib.rs
fails lib.rs 'inline'
printf '%s\n' '#[cfg(test)]' '// comment' '#[allow(dead_code)]' \
    'pub(crate) mod checks' '{ }' > lib.rs
fails lib.rs 'inline'

cat > lib.rs <<'RUST'
#[cfg(test)]
/* Local cases. */
mod tests {
    #[test]
    fn works() {}
}
RUST
fails lib.rs 'inline'
printf '%s\n' '#[cfg(test)]' '/* Local' '   cases. */' 'mod tests {}' > lib.rs
fails lib.rs 'inline'
printf '%s\n' '#[cfg(test)]' '' 'mod tests {}' > lib.rs
fails lib.rs 'inline'
printf '%s\n' '#[cfg(test)]' '// Local cases.' 'mod tests {}' > lib.rs
fails lib.rs 'inline'
printf '%s\n' '#[cfg(test)]' '#[allow(dead_code)]' 'mod tests {}' > lib.rs
fails lib.rs 'inline'

# The separate rustfmt gate puts this attribute on its own line.
echo 'fn f() {} #[cfg(test)] mod tests {}' > lib.rs
passes

# Known false alarms in examples.
cat > lib.rs <<'RUST'
/*
#[cfg(test)]
mod examples {}
*/
RUST
fails lib.rs 'inline'
cat > lib.rs <<'RUST'
const SOURCE: &str = r#"
#[cfg(test)]
mod examples {}
"#;
RUST
fails lib.rs 'inline'

echo '#[cfg(test)] mod unit;' > lib.rs
passes
cp lib.rs src.rs
fails src.rs 'remove'
: > "$inline"
passes
git rm -qf modules/spell/api/spell.spell.fipe
fails modules/spell/api/spell.spell.fipe "exemption"
touch modules/spell/api/spell.spell.fipe
git add modules/spell/api/spell.spell.fipe
rm modules/syntax/apis.h
fails modules/syntax/apis.h 'exemption'

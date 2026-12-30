set -e
b() { cargo build --locked --release -p oxhive-engine && cp target/release/oxhive-engine "target/$1"; }
cargo build --locked --release -p oxhive-engine-kvm --example start --example interrupts
b near
sed -i 's/MOST: Duration = Duration::from_micros(50)/MOST: Duration = Duration::from_micros(0)/' crates/oxhive-engine-kvm/src/bells.rs
test "$(git diff --name-only | wc -l)" = 1
b sleeps
git checkout -q -- crates
# Without any bell, and with the thread of the disk hearing of its own ends.
sed -i 's/self\.drives\.ends(&slot))/None)/' crates/oxhive-engine/src/engine.rs
sed -i 's/if !all.is_empty() {/if all.len() > 1 << 20 {/' crates/oxhive-engine/src/processors.rs
test "$(git diff --name-only | wc -l)" = 2
b none
git checkout -q -- crates

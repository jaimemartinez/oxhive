#!/bin/sh
# uses.sh SECONDS [ADDRESS]: what a person does with a machine, measured inside it. Beside it: work.c, big.c and, for a system for
# ARM with a kernel of another kind, work-native, which is the side that asks and is the same program in every machine.
# It needs gcc, g++, python3, openssl and nginx-light. It prints lines "R NAME VALUE UNIT", as work.c.
cd "$(dirname "$0")" || exit 1
s=$1
export LC_ALL=C.UTF-8 PATH=/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin
echo "INFO $(uname -srm), $(nproc) processors, $(. /etc/os-release; echo "$PRETTY_NAME"), $(gcc --version | head -1)"
gcc -O2 -static -pthread work.c -o work || exit 1
one() { ./work "$@" 2>&1; }
cat >many.cc <<'X'
#include <algorithm>
#include <iostream>
#include <map>
#include <regex>
#include <string>
#include <vector>
int main(int n, char **v) {
    std::map<std::string, std::vector<int>> m;
    std::regex r("([a-z]+)([0-9]*)");
    for (int i = 0; i < n; i++) { std::smatch f; std::string s = v[i]; if (std::regex_match(s, f, r)) m[f[1]].push_back(i); }
    for (auto &[k, l] : m) { std::sort(l.begin(), l.end()); std::cout << k << l.size() << "\n"; }
}
X
cat >some.py <<'X'
import json, re
def fib(n): return n if n < 2 else fib(n - 1) + fib(n - 2)
fib(24)
d = [{"n": i, "s": str(i) * 3, "l": list(range(i % 9))} for i in range(20000)]
assert json.loads(json.dumps(d)) == d
w = {}
for x in re.findall(r"\w+", " ".join(f"word{i % 997} of{i % 31}" for i in range(60000))): w[x] = w.get(x, 0) + 1
sorted(w.items(), key=lambda p: (-p[1], p[0]))
X
cat >base.py <<'X'
import sqlite3
c = sqlite3.connect("base.db")
c.execute("drop table if exists t"); c.execute("create table t(a integer primary key, b int, c text)")
c.execute("with recursive n(i) as (select 1 union all select i + 1 from n where i < 100000) insert into t select i, i * 7919 % 100003, 'row ' || i from n")
c.commit(); c.execute("create index i on t(b)"); c.commit()
for k in range(2000): c.execute("update t set c = 'new' where b = ?", (k * 31,))
c.commit()
c.execute("select b % 100, count(*), max(c) from t group by 1 order by 2").fetchall()
X
for k in integer float calls syscall fork exec switch; do one $k 1 "$s"; done
one time compile gcc -O2 -c big.c -o big.o
one time compile-c++ g++ -O2 -c many.cc -o many.o
one time link g++ many.o -o many
# Sixty files, one after the other in both processors, and joined at the end: most of the work of a compiler on a day.
[ ! -d project ] || { rm -f project/*.o project/all; one time project make -s -C project -j2 all; ./project/all >/dev/null || echo "the project does not run"; }
one time small-programs sh -c 'i=0; while [ $i -lt 200 ]; do /bin/true; i=$((i + 1)); done'
one time python python3 some.py
one time python-start sh -c 'for i in 1 2 3 4 5 6 7 8 9 10; do python3 -c pass; done'
one time database python3 base.py
one time compress sh -c 'cat work work work work work work work work | gzip -6 >x.gz'
for a in aes-128-gcm aes-256-cbc sha256 chacha20-poly1305; do
    openssl speed -elapsed -mr -seconds "$s" -bytes 16384 -evp $a 2>/dev/null |
        awk -F: -v n=$a '/^\+F/ { v = $NF } END { if (v) printf "R %s %.3f MiB/s\n", n, v / 1048576; else print n " gave no result" }'
done
[ -f drive ] || dd if=/dev/urandom of=drive bs=1M count=300 oflag=direct 2>/dev/null
for k in seqread seqwrite randread randwrite; do one $k 1 "$s" "$PWD/drive"; done
# The network of the machine: from a server outside, and what a web server of its own answers.
[ -z "$2" ] || curl -so /dev/null -w 'R download %{speed_download} B/s\n' "$2"
head -c 4000 /dev/zero >page.html
at=$(mktemp -d) && cp page.html "$at" && chmod 755 "$at"
printf 'worker_processes 2; error_log /dev/null; pid %s/pid; events {}\nhttp { access_log off; keepalive_requests 1000000000; server { listen 8099; root %s; } }\n' "$PWD" "$at" >web.conf
sudo nginx -c "$PWD/web.conf"; sleep 2
ask=./work; [ ! -x work-native ] || ask=./work-native
$ask web 4 "$s" 127.0.0.1 8099 2>&1
sudo kill "$(cat pid)"
rm -rf "$at"
echo FINISHED

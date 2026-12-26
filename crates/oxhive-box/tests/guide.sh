#!/bin/bash
# The case of docs/guide/18-containers.md, done as it is written there: each order is printed with what it
# answers. `real.sh guide` calls it, on a computer that is thrown away afterwards.
# It needs OXHIVE and TOKEN in its environment, curl, jq and the internet for the images.
set -uo pipefail
WEB_IMAGE=gitea/gitea:28.5.0-rootless
out=$(mktemp) reds=() now= order=

show() { order=$1; printf '$ %s\n' "$1"; eval "$1" >"$out" 2>&1; cat "$out"; echo; }
# A check that fails says what it is, what was expected and what there was, here and again at the end.
# The text of an order may have what is secret, so it is told as it was written, without its values.
red() {
  local got
  got=$(tail -n 5 "$out" | cut -c1-300)
  reds+=("$now: $1"$'\n'"    expected: $2"$'\n'"    order:    $(head -n 1 <<<"$order" | cut -c1-200)"$'\n'"    got:      ${3:-${got:-(nothing)}}")
  printf '!!! %s\n' "${reds[-1]}"
}
# Whether the last order said it. The second one is the name of the check.
has() { grep -qF -- "$1" "$out" || red "${2:-the answer}" "it says \"$1\""; }
hasnt() { ! grep -qF -- "$1" "$out" || red "$3" "it does not say $2" "it says it"; }
finish() {
  [ ${#reds[@]} = 0 ] && { echo "guide: ok"; exit 0; }
  printf '\n===== %s checks failed =====\n' ${#reds[@]}
  printf '%s\n' "${reds[@]}"
  echo "guide: something is not as expected"
  exit 1
}
# Without it, nothing that follows means anything: it ends there, with what the web said.
stop() {
  [ ${#reds[@]} != 0 ] || red "$1" "it is there"
  echo "guide: stopped in $now: $1"
  [ -z "${WEB:-}" ] || { ox GET "/containers/$WEB" | jq '{state, ended, missing}'; ox GET "/containers/$WEB/logs" | jq -r '.data // empty' | base64 -d | tail -n 80; }
  finish
}
must() { grep -qF -- "$1" "$out" || { has "$@"; stop "it cannot go on without \"$1\""; }; }
# What a terminal said, without the marks for whoever draws it: bash puts some around each line that it reads.
plain() { tr -d '\r' | sed $'s/\x1b\\][^\x07]*\x07//g; s/\x1b\\[[0-9;?]*[@-~]//g'; }
part() { now=$1; printf '\n===== %s =====\n' "$1"; }
# Until the order says it: containers take a while to be ready.
until_has() { order=$1; for _ in $(seq 90); do eval "$1" >"$out" 2>&1; grep -qF -- "$2" "$out" && return; sleep 1; done; cat "$out"; has "$2" "${3:-waited 90 times for it}"; }

ox() { curl -sS -X "$1" "$OXHIVE/api$2" -H "Authorization: Bearer $TOKEN" -H 'Content-Type: application/json' ${3:+-d "$3"}; }
go() {
  local r t
  r=$(ox "$@"); t=$(jq -r '.task // empty' <<<"$r")
  [ -n "$t" ] || { echo "$r"; return; }
  while r=$(ox GET "/tasks/$t"); [ "$(jq -r .state <<<"$r")" = running ]; do sleep 1; done
  jq -r '.state + (if (.message // "") == "" then "" else ": " + .message end)' <<<"$r"
}
id_of() { ox GET /containers | jq -r --arg n "$1" '.data[] | select(.settings.name == $n) | .id'; }
image() { ox GET /containers/images | jq -r --arg n "$1" '.[] | select(.name | contains($n)) | .digest'; }
# Changes the networks like the page does: with what there was and the change.
nets() {
  local now
  now=$(ox GET /networks)
  go PUT /networks "$(jq -c "{revision: .data.revision, intent: (.data.intent | $1)}" <<<"$now")"
  now=$(ox GET /networks | jq -c '.data.pending // empty | {id}')
  [ -z "$now" ] || go POST /networks/confirm "$now"
}

part "ready"
show 'ox GET /containers/status | jq .'
must '"problems": []'

part "network"
show $'nets \'.networks += [{"name":"shop","kind":{"local":{"node":"node"}},"cidrs":["198.51.100.0/24"]}]\''
must ok

part "images"
show $'go POST /containers/images \'{"reference":"postgres:16"}\''
must ok
show "go POST /containers/images '{\"reference\":\"$WEB_IMAGE\"}'"
must ok
show $'ox GET /containers/images | jq \'.[] | {name, kind, size, run}\''
show $'go POST /containers/images \'{"reference":"docker.io/library/this-is-not-an-image-xyz"}\''
show $'go POST /containers/images \'{"reference":"registry.invalid/app"}\''
has "Cannot find the server"

part "database"
show $'go POST /containers/volumes \'{"name":"db-data","size_gib":2}\''
must ok
show 'DB_PASSWORD=$(openssl rand -hex 16); WEB_SECRET=$(openssl rand -hex 32)'
show $'go POST /containers "$(jq -n --arg password "$DB_PASSWORD" --arg image "$(image postgres)" \'{
  image: $image,
  settings: {
    name: "db", cpu: 100, memory_mib: 512, disk_gib: 4,
    mounts: [{volume: "db-data", path: "/var/lib/postgresql/data"}],
    networks: [{mode: "named", network: "shop", address: "198.51.100.20"}],
    env: [
      {name: "POSTGRES_USER", value: "gitea"},
      {name: "POSTGRES_DB", value: "gitea"},
      {name: "POSTGRES_PASSWORD", value: $password, secret: true}],
    autostart: {order: 0, delay_secs: 10}, restart: true}}\')"'
must ok
show 'DB=$(id_of db); echo $DB'
[ -n "$DB" ] || stop "there is no db"
show 'go POST /containers/$DB/power/start'
must ok
until_has 'ox GET /containers/$DB/logs | jq -r .data | base64 -d' 'init process complete'
sleep 3
show 'ox GET /containers/$DB/logs | jq -r .data | base64 -d | tail -n 8'
must "database system is ready to accept connections"
show 'ox GET /containers/$DB | jq .'
hasnt "$DB_PASSWORD" "the value of the secret" "the secret is not told"

part "web"
show $'for v in web-var-lib-gitea web-etc-gitea; do go POST /containers/volumes "{\\"name\\":\\"$v\\",\\"size_gib\\":2}"; done'
has ok
SITE=http://127.0.0.1:3000
show $'go POST /containers "$(jq -n --arg password "$DB_PASSWORD" --arg key "$WEB_SECRET" --arg site "$SITE" --arg image "$(image gitea)" \'{
  image: $image,
  settings: {
    name: "web", cpu: 200, memory_mib: 1024, disk_gib: 8,
    mounts: [{volume: "web-var-lib-gitea", path: "/var/lib/gitea"}, {volume: "web-etc-gitea", path: "/etc/gitea"}],
    networks: [
      {mode: "nat", ports: [{host: 3000, guest: 3000, open: true}]},
      {mode: "named", network: "shop", address: "198.51.100.10"}],
    env: [
      {name: "GITEA__server__ROOT_URL", value: ($site + "/")},
      {name: "GITEA__database__DB_TYPE", value: "postgres"},
      {name: "GITEA__database__HOST", value: "198.51.100.20:5432"},
      {name: "GITEA__database__NAME", value: "gitea"},
      {name: "GITEA__database__USER", value: "gitea"},
      {name: "GITEA__database__PASSWD", value: $password, secret: true},
      {name: "GITEA__security__SECRET_KEY", value: $key, secret: true},
      {name: "GITEA__security__INSTALL_LOCK", value: "true"},
      {name: "GITEA__service__DISABLE_REGISTRATION", value: "true"}],
    autostart: {order: 1, delay_secs: 0}, restart: true}}\')"'
must ok
show 'WEB=$(id_of web); echo $WEB'
[ -n "$WEB" ] || stop "there is no web"
show 'go POST /containers/$WEB/power/start'
must ok
READY='curl -sS -m 20 -w " %{http_code}\n" $SITE/api/healthz'

part "rule"
sleep 45
show "$READY"
show 'ox GET /containers/$WEB | jq "{state, ended, restarts}"; ox GET /containers/$WEB/logs | jq -r .data | base64 -d | tail -n 40'
show $'nets ".groups += [{name: \\"web\\", vms: [\\"vm-$WEB\\"]}, {name: \\"db\\", vms: [\\"vm-$DB\\"]}]"'
show $'ox POST /networks/explain "{\\"from\\":\\"vm-$WEB\\",\\"to\\":\\"vm-$DB\\",\\"service\\":\\"tcp/5432\\"}" | jq .'
show $'nets \'.rules += [{"name":"database","from":{"group":"web"},"to":"db","services":["tcp/5432"]}]\''
has ok
show $'ox POST /networks/explain "{\\"from\\":\\"vm-$WEB\\",\\"to\\":\\"vm-$DB\\",\\"service\\":\\"tcp/5432\\"}" | jq .'
show $'ox POST /networks/explain "{\\"from\\":\\"vm-$WEB\\",\\"to\\":\\"vm-$DB\\",\\"service\\":\\"tcp/22\\"}" | jq .'
echo "--- does it go on by itself?"
for _ in $(seq 60); do [ "$(curl -s -m 5 -o /dev/null -w '%{http_code}' $SITE/api/healthz)" = 200 ] && break; sleep 2; done
show "$READY"
if ! grep -q 200 "$out"; then
  echo "--- no: it is started again"
  show 'go POST /containers/$WEB/power/restart'
  until_has "$READY" ' 200'
  show "$READY"
  must ' 200'
fi
show 'ox GET /containers/$WEB/logs | jq -r .data | base64 -d | tail -n 60'
show 'curl -sS -m 60 -o /dev/null -w "%{http_code}\n" -L $SITE/'
show 'NODE=$(ip -4 route get 192.0.2.1 | sed -n "s/.* src \([0-9.]*\).*/\1/p"); curl -sS -m 20 -o /dev/null -w "from the address of the node: %{http_code}\n" http://$NODE:3000/api/healthz 2>&1 | sed "s/$NODE/192.0.2.10/"'

part "terminal"
show $'T=$(ox POST /containers/$WEB/terminal \'{"rows":24,"cols":100}\'); echo $T'
term_of='if type == "object" then (.id // .term // .name // .terminal) else . end'
TERM_ID=$(jq -r "$term_of" <<<"$T")
type_in() { ox POST "/containers/$1/terminal/$TERM_ID" "{\"data\":\"$(printf '%s\n' "$2" | base64 -w0)\"}"; sleep 2; }
SCREEN='ox GET "/containers/$WEB/terminal/$TERM_ID?at=0" | jq -r .data | base64 -d | plain'
type_in "$WEB" 'gitea admin user create --admin --username shop --email shop@example.com --random-password'
sleep 5
SITE_PASSWORD=$(eval "$SCREEN" | sed -n "s/.*generated random password is '\([^']*\)'.*/\1/p" | head -n 1)
[ -n "$SITE_PASSWORD" ] || {
  order='gitea admin user create'
  red "the first password" "the terminal shows it" "$(eval "$SCREEN" | tail -n 6 | cut -c1-200)"
}
for order in id 'ls -ln /var/lib/gitea /etc/gitea' 'df -h / /var/lib/gitea' 'touch /var/lib/gitea/x && echo written && rm /var/lib/gitea/x' "grep -c '^PASSWD' /etc/gitea/app.ini" 'cat /proc/self/uid_map' 'free -m' 'nproc' 'uname -r' 'cat /etc/resolv.conf' 'mount -t tmpfs none /mnt' 'unshare -U true'; do type_in "$WEB" "$order"; done
show "$SCREEN"' | sed "s|${SITE_PASSWORD:-=nothing=}|(taken out)|"'
has "New user 'shop' has been successfully created!" "the first administrator is made"
has 'uid=1000' "who the programs of the web are"
has written "the web can write in its volumes"
ox DELETE "/containers/$WEB/terminal/$TERM_ID"
show 'uname -r; ps -eo uid,args | grep "[g]itea.* web" | head -n 3'

# What a person does in the browser: to sign in and to write. Its password goes by the input of curl, which others cannot see.
site() { printf 'user = "shop:%s"\n' "$SITE_PASSWORD" | curl -sS -m 60 -K - -H 'Content-Type: application/json' "$@"; }
order="to make a repository"
site "$SITE/api/v1/user/repos" -d '{"name":"tasks"}' >"$out" 2>&1
[ -z "$SITE_PASSWORD" ] || has '"full_name":"shop/tasks"' "to sign in with the first password"
# Without somebody who signs in, only the web is not judged: the rows of `sql` do not need it.
write() {
  [ -n "$SITE_PASSWORD" ] || { echo "nobody signed in: \"$1\" is not written in the web"; return; }
  site "$SITE/api/v1/repos/shop/tasks/issues" -d "$(jq -n --arg t "$1" '{title: $t}')" >"$out" 2>&1
  jq -c '{number, title, state, message}' "$out"
  order="to write \"$1\""
  has '"number":' "to write in the web"
  show "$TITLES"
  has "$1"
}
# Asks the database itself, in a terminal of its container. What it answers goes between two "=", because the
# terminal also shows what is written in it.
sql() {
  local TERM_ID said
  TERM_ID=$(ox POST "/containers/$DB/terminal" '{"rows":24,"cols":200}' | jq -r "$term_of")
  type_in "$DB" "psql -U gitea -d gitea -qtAc \"$1\""
  said=$(ox GET "/containers/$DB/terminal/$TERM_ID?at=0" | jq -r .data | base64 -d | plain)
  ox DELETE "/containers/$DB/terminal/$TERM_ID"
  order="psql: $1"
  printf '$ %s\n%s\n' "$order" "$said"
  grep '^=.*=$' <<<"$said" >"$out" || printf '%s\n' "$said" | tail -n 5 >"$out"
}
rows() { sql "select '=' || string_agg(said, ', ' order by said) || '=' from trial"; }
is() { grep -qxF -- "$1" "$out" || red "$2" "$1"; }
TITLES="curl -sS -m 60 $SITE/api/v1/repos/shop/tasks/issues | jq -r '.[].title'"
write "Before the backup"
sql "create table trial (said text); insert into trial values ('1 before')"
rows
is "=1 before=" "the database has the row from before the backup"

part "backup"
show 'go POST /containers/$DB/backups'
must ok
show 'go POST /containers/$WEB/backups'
has ok
show $'ox GET /backups | jq \'.items[] | {id, vm, name, container, created, verified}\''
show $'ox GET /backups | jq \'.items[0]\''
BACKUP=$(ox GET /backups | jq -r --argjson i "$DB" '[.items[] | select(.vm == $i)][0].id')
[ -n "$BACKUP" ] || stop "there is no backup of db"
write "After the backup"
sql "insert into trial values ('2 after')"
rows
is "=1 before, 2 after=" "the database has the two rows"

part "loss"
show 'go DELETE /containers/$DB'
has "Stop the container first"
show 'go POST /containers/$DB/power/shutdown'
show 'go DELETE /containers/volumes/db-data'
has "take it away from it first"
show 'go DELETE /containers/$DB'
has ok
show 'ox GET /containers/volumes | jq -c ".[]"'
show 'go DELETE /containers/volumes/db-data'
has ok
# It may say so or stay silent: what it must not say is that it is well.
show "$READY"
hasnt ' 200' "that it is well" "the web without its database"

part "restore"
show 'go POST /backups/$BACKUP/restore "{}"'
must ok
show 'OLD=$DB; DB=$(id_of db); echo "$OLD is now $DB"'
show 'ox GET /containers/$DB | jq "{id, state, missing, settings}"'
has '"delay_secs": 10' "the restored one with its own name keeps how it starts"
show 'go POST /containers/$DB/power/start'
has "has no value"
show $'ox GET /containers/$DB | jq --arg password "$DB_PASSWORD" \'.settings | (.env[] | select(.name == "POSTGRES_PASSWORD") | .value) = $password\' > db.json; go PUT /containers/$DB "$(cat db.json)"; rm db.json'
has ok
show 'go POST /containers/$DB/power/start'
has ok
sleep 10
show 'ox GET /containers/$DB/logs | jq -r .data | base64 -d | tail -n 6'
has "ready to accept connections"
show "$READY"
show $'ox GET /networks | jq -c \'.data.intent.groups[]\''
show $'nets ".groups = [.groups[] | if .name == \\"db\\" then .vms = [\\"vm-$DB\\"] else . end]"'
until_has "$READY" ' 200'
show "$READY"
must ' 200'
rows
is "=1 before=" "the database is as it was in the backup"
if [ -n "$SITE_PASSWORD" ]; then
  show "$TITLES"
  has "Before the backup"
  hasnt "After the backup" "After the backup" "the web is as it was in the backup"
fi
show 'ox GET /containers/volumes | jq -c ".[]"'

part "a look before putting it back"
show 'go POST /backups/$BACKUP/restore "{}"'
show $'ox GET /containers | jq -c \'.data[] | {id, name: .settings.name, state, volume: .settings.mounts[0].volume, networks: .settings.networks}\''
TWIN=$(ox GET /containers | jq -r '.data[] | select(.settings.name | startswith("db-restored")) | .id')
show 'ox GET /containers/$TWIN | jq -c "{autostart: .settings.autostart}"'
has '"autostart":null' "the one beside the original does not start by itself"
show $'ox GET /containers/$TWIN | jq --arg password "$DB_PASSWORD" \'.settings | (.env[] | select(.name == "POSTGRES_PASSWORD") | .value) = $password\' > twin.json; go PUT /containers/$TWIN "$(cat twin.json)"'
show 'go POST /containers/$TWIN/power/start'
show $'go PUT /containers/$TWIN "$(jq \'.networks = []\' twin.json)"; rm twin.json'
show 'go POST /containers/$TWIN/power/start'
show 'go POST /containers/$TWIN/power/stop'
show 'V=$(ox GET /containers/$TWIN | jq -r ".settings.mounts[0].volume"); go DELETE /containers/$TWIN; go DELETE /containers/volumes/$V'

part "changes while it runs"
show $'ox GET /containers/$WEB | jq \'.settings | .cpu = 150 | .memory_mib = 1536\' > web.json; go PUT /containers/$WEB "$(cat web.json)"; ox GET /containers/$WEB | jq "{state, pending, cpu: .settings.cpu, memory: .settings.memory_mib}"'
show $'go PUT /containers/$WEB "$(jq \'.tasks = 1024\' web.json)"; ox GET /containers/$WEB | jq "{state, pending}"'
show 'go POST /containers/$WEB/power/restart; ox GET /containers/$WEB | jq "{state, pending}"'
show $'go PUT /containers/$WEB "$(jq \'.disk_gib = 2\' web.json)"'
has "A disk can only grow"
show $'go PUT /containers/$WEB "$(jq \'.disk_gib = 10\' web.json)"; ox GET /containers/$WEB | jq "{state, pending, usage}"'
show $'go PUT /containers/$WEB "$(jq \'.disk_gib = 10 | .mounts[0].path = "/proc/x"\' web.json)"'
show $'go PUT /containers/$WEB "$(jq \'.disk_gib = 10 | .networks = [.networks[1], .networks[1]]\' web.json)"'
show $'go PUT /containers/$WEB "$(jq \'.disk_gib = 10 | .networks[1].address = "198.51.100.20"\' web.json)"'
has "is the address of db" "the address of another container is refused when it is written"
show $'go PUT /containers/$WEB "$(jq \'.disk_gib = 10 | .networks[1].address = null\' web.json)"; go POST /containers/$WEB/power/restart'
has "write the address that the container will have" "a network that gives no addresses asks for one"
show $'go PUT /containers/$WEB "$(jq \'.disk_gib = 10\' web.json)"; go POST /containers/$WEB/power/start; ox GET /containers/$WEB | jq .state'
has running "the web runs again"
until_has "$READY" ' 200' "the database was reached again after somebody asked for its address"

part "output and use"
show 'ox GET /containers/$WEB/logs | jq "{next, bytes: (.data | length)}"'
show 'sleep 25; ox GET /containers/$WEB | jq "{usage}"; ox GET "/containers/$WEB/metrics?range=hour" | jq "keys"'

part "snapshot and copy"
show $'go POST /containers/$WEB/snapshots \'{"name":"before-upgrade"}\''
has ok
show $'ox GET /containers/$WEB | jq .snapshots'
show 'go POST /containers/$WEB/snapshots/before-upgrade/rollback'
has "Stop the container first"
show 'go POST /containers/$WEB/power/shutdown; go POST /containers/$WEB/snapshots/before-upgrade/rollback; go DELETE /containers/$WEB/snapshots/before-upgrade; go POST /containers/$WEB/power/start'
show $'go POST /containers/$WEB/copy \'{"name":"web-copy"}\'; ox GET /containers/$(id_of web-copy) | jq .settings; go DELETE /containers/$(id_of web-copy)'

part "a system"
show $'ox GET /containers/systems | jq -c \'length, (.[] | select(.reference | contains("debian") or contains("alpine")))\''
show $'go POST /containers/images \'{"reference":"system:debian/trixie"}\''
has ok
show $'go POST /containers "$(jq -n --arg image "$(image trixie)" \'{image: $image, settings: {name: "tools", cpu: 100, memory_mib: 512, disk_gib: 4, networks: [{mode: "nat"}]}}\')"'
show 'TOOLS=$(id_of tools); go POST /containers/$TOOLS/power/start'
has ok
sleep 10
TERM_ID=$(ox POST "/containers/$TOOLS/terminal" '{"rows":24,"cols":100}' | jq -r "$term_of")
for order in 'head -n 2 /etc/os-release' 'systemctl is-system-running' 'systemctl list-units --type=service --state=running --no-pager --plain | head' 'apt-get update 2>&1 | tail -n 3'; do type_in "$TOOLS" "$order"; done
sleep 15
show 'ox GET "/containers/$TOOLS/terminal/$TERM_ID?at=0" | jq -r .data | base64 -d | plain'
show 'go POST /containers/$TOOLS/power/stop; go DELETE /containers/$TOOLS'

part "what goes wrong"
small() { jq -n --arg image "$(image postgres)" --argjson more "$1" '{image: $image, settings: ({name: "other", cpu: 100, memory_mib: 256, disk_gib: 4} + $more)}'; }
show $'go POST /containers "$(small \'{"networks":[{"mode":"nat","ports":[{"host":3000,"guest":3000}]}]}\')"'
has "is published by the container"
show $'go POST /containers "$(small \'{"name":"web"}\')"'
show $'go POST /containers "$(small \'{"mounts":[{"volume":"web-etc-gitea","path":"/data"}]}\')"'
show $'go POST /containers "$(small \'{"mounts":[{"volume":"nothing","path":"/data"}]}\')"'
show $'go POST /containers "$(small \'{"disk_gib":100000}\')"'
show $'go POST /containers "$(small \'{"command":["/bin/sh","-c","echo I cannot find my settings; exit 3"],"restart":true}\')"; go POST /containers/$(id_of other)/power/start; sleep 12; ox GET /containers/$(id_of other) | jq "{state, ended}"; ox GET /containers/$(id_of other)/logs | jq -r .data | base64 -d'
show 'go POST /containers/$(id_of other)/power/stop; go DELETE /containers/$(id_of other)'
show $'go POST /containers "$(small \'{"memory_mib":32,"command":["tail","/dev/zero"]}\')"; go POST /containers/$(id_of other)/power/start; sleep 4; ox GET /containers/$(id_of other) | jq "{state, ended}"; go DELETE /containers/$(id_of other)'
show $'python3 -m http.server 8099 >/dev/null 2>&1 & HTTP=$!; sleep 1; go POST /containers "$(small \'{"networks":[{"mode":"nat","ports":[{"host":8099,"guest":80}]}]}\')"; go POST /containers/$(id_of other)/power/start; kill $HTTP; go DELETE /containers/$(id_of other)'
show 'go DELETE "/containers/images/$(image postgres)"; ox GET /containers/$DB | jq -r .state'

part "end"
for c in web db; do go POST "/containers/$(id_of $c)/power/shutdown"; go DELETE "/containers/$(id_of $c)"; done
finish

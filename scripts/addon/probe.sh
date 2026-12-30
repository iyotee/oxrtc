#!/bin/bash
# What an app's run script asks the Supervisor, asked by bashio itself (the one
# in the Home Assistant base image) through `with-contenv`'s environment file.
# run_app.py starts it in that image; it prints PASS or FAIL per check.
set -u

# s6-overlay's `/init` keeps the container's environment in files that
# `with-contenv` reads back for every run script; the same two steps here.
mkdir -p /run/s6/container_environment
printf '%s' "$SUPERVISOR_TOKEN" >/run/s6/container_environment/SUPERVISOR_TOKEN
checks=$(mktemp)
cat >"$checks" <<'BASHIO'
#!/command/with-contenv bashio
failed=0
check() {
    if [[ "$2" == "$3" ]]; then echo "PASS $1: $2"; else echo "FAIL $1: got '$2', want '$3'"; failed=1; fi
}
check "bashio::app.ingress_port" "$(bashio::app.ingress_port)" "$EXPECT_PORT"
check "bashio::app.ingress_entry" "$(bashio::app.ingress_entry)" "$EXPECT_ENTRY"
check "bashio::app.ingress_url" "$(bashio::app.ingress_url)" "$EXPECT_ENTRY/"
if bashio::supervisor.ping; then check "supervisor ping" ok ok; else check "supervisor ping" refused ok; fi
if [[ "$EXPECT_HASSIO_API" == "true" ]]; then
    check "bashio::network.ipv4_address" "$(bashio::network.ipv4_address)" "$EXPECT_LAN"
else
    check "/network/info without hassio_api" \
        "$(curl -s -o /dev/null -w '%{http_code}' -H "Authorization: Bearer $SUPERVISOR_TOKEN" http://supervisor/network/info)" 403
fi
check "no token" "$(curl -s -o /dev/null -w '%{http_code}' http://supervisor/addons/self/info)" 401
check "another token" \
    "$(curl -s -o /dev/null -w '%{http_code}' -H 'Authorization: Bearer nope' http://supervisor/addons/self/info)" 403
exit "$failed"
BASHIO
chmod +x "$checks"
# The environment is taken from the files only, as in an app.
env -u SUPERVISOR_TOKEN \
    EXPECT_PORT="$EXPECT_PORT" EXPECT_ENTRY="$EXPECT_ENTRY" EXPECT_LAN="$EXPECT_LAN" \
    EXPECT_HASSIO_API="$EXPECT_HASSIO_API" "$checks"

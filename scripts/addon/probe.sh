#!/command/with-contenv bashio
# shellcheck shell=bash
# What an app's run script asks the Supervisor, asked by bashio itself.
# run_app.py starts it in the Home Assistant base image as the image's command:
# s6-overlay's `/init` runs it with an empty environment, and `with-contenv`
# gives it the container's, SUPERVISOR_TOKEN included, as to every run script.
# It prints PASS or FAIL per check.
failed=0

check() {
    if [[ "$2" == "$3" ]]; then
        echo "PASS $1: $2"
    else
        echo "FAIL $1: got '$2', want '$3'"
        failed=1
    fi
}

status() {
    curl -s -o /dev/null -w '%{http_code}' "$@"
}

check "bashio::app.ingress_port" "$(bashio::app.ingress_port)" "$EXPECT_PORT"
check "bashio::app.ingress_entry" "$(bashio::app.ingress_entry)" "$EXPECT_ENTRY"
check "bashio::app.ingress_url" "$(bashio::app.ingress_url)" "$EXPECT_ENTRY/"
if bashio::supervisor.ping; then ping=ok; else ping=refused; fi
check "bashio::supervisor.ping" "$ping" ok
if [[ "$EXPECT_HASSIO_API" == "true" ]]; then
    check "bashio::network.ipv4_address" "$(bashio::network.ipv4_address)" "$EXPECT_LAN"
else
    check "/network/info without hassio_api" \
        "$(status -H "Authorization: Bearer $SUPERVISOR_TOKEN" http://supervisor/network/info)" 403
fi
check "no token" "$(status http://supervisor/addons/self/info)" 401
check "another token" "$(status -H 'Authorization: Bearer nope' http://supervisor/addons/self/info)" 403
exit "$failed"

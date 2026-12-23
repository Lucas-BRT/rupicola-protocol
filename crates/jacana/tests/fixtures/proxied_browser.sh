#!/bin/sh
# Runs the browser that browser.conf, next to this file, names, with every request going to its proxy.
. "$(dirname "$0")/browser.conf"
exec "$browser" --proxy-server="$proxy" "$@"

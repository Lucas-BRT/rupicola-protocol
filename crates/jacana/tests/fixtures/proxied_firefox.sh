#!/bin/sh
# Runs the Firefox that browser.conf, next to this file, names, with every request going to its proxy.
. "$(dirname "$0")/browser.conf"
address=${proxy#http://}
for argument in "$@"; do
    [ "$previous" = --profile ] && profile=$argument
    previous=$argument
done
cat >> "$profile/user.js" <<PREFERENCES
user_pref("network.proxy.type", 1);
user_pref("network.proxy.http", "${address%:*}");
user_pref("network.proxy.http_port", ${address##*:});
PREFERENCES
exec "$browser" "$@"

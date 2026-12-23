#!/bin/sh
# Answers like `adb` with one device attached, and logs every command to `$0.log`.
echo "$*" >> "$0.log"
case "$*" in
  "exec-out screencap -p") cat "$0.png" ;;
  "shell wm density") echo "Physical density: 320" ;;
  "exec-out uiautomator dump /dev/tty") cat "$0.xml" ;;
  "shell monkey -p org.missing "*) echo "** No activities found to run, monkey aborted." ;;
  "shell screenrecord "*) exec sleep 60 ;;
  "pull "*) echo clip > "$3" ;;
esac

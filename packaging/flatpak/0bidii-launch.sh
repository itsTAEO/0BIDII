#!/bin/sh
# Terminal dash, opened from the app menu's "Terminal dash" action.
0bidii dash "$@"
status=$?
echo
if [ "$status" -ne 0 ]; then
    echo "Couldn't start the terminal dash (see the message above)."
    echo "Tip: the 0BIDII window (click the app icon) can pair and connect the adapter for you."
fi
printf "Press Enter to close..."
read -r _

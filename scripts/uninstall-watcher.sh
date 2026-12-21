#!/bin/bash
# Stop the background watcher and remove it from login.
LABEL="local.reddit-extract.watcher"
launchctl bootout "gui/$(id -u)/$LABEL" 2>/dev/null && echo "Stopped." || echo "Was not running."
rm -f "$HOME/Library/LaunchAgents/$LABEL.plist" && echo "Removed from login."

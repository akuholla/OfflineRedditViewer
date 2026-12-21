#!/bin/bash
# Run `reddit-extract --watch` in the background, now and at every login (macOS launch agent).
# Captures:  ~/Downloads/reddit-captures   (where the browser extension saves)
# Output:    <project>/output/<YYYY-MM-DD>/  (or pass another folder as the first argument)
# Log:       ~/Library/Logs/reddit-extract.log
set -euo pipefail

PROJECT="$(cd "$(dirname "$0")/.." && pwd)"
OUTPUT="${1:-$PROJECT/output}"
LABEL="local.reddit-extract.watcher"
PLIST="$HOME/Library/LaunchAgents/$LABEL.plist"
BIN="$PROJECT/target/release/reddit-extract"
LOG="$HOME/Library/Logs/reddit-extract.log"

echo "Building release binary..."
(cd "$PROJECT" && cargo build --release --quiet)
mkdir -p "$OUTPUT" "$HOME/Downloads/reddit-captures" "$HOME/Library/LaunchAgents"

cat > "$PLIST" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key><string>$LABEL</string>
  <key>ProgramArguments</key>
  <array>
    <string>$BIN</string>
    <string>--watch</string>
    <string>$HOME/Downloads/reddit-captures</string>
    <string>--output-dir</string>
    <string>$OUTPUT</string>
  </array>
  <key>WorkingDirectory</key><string>$PROJECT</string>
  <key>RunAtLoad</key><true/>
  <key>KeepAlive</key><true/>
  <key>ThrottleInterval</key><integer>30</integer>
  <key>StandardOutPath</key><string>$LOG</string>
  <key>StandardErrorPath</key><string>$LOG</string>
</dict>
</plist>
PLIST

launchctl bootout "gui/$(id -u)/$LABEL" 2>/dev/null || true
launchctl bootstrap "gui/$(id -u)" "$PLIST"
echo "Watcher running. Output: $OUTPUT   Log: $LOG"
echo "If the log says 'Operation not permitted', allow the program to read Downloads:"
echo "  System Settings > Privacy & Security > Full Disk Access > + > $BIN"

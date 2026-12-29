#!/bin/sh
# Builds dist/Nevis.dmg to share: the app and an Applications link to drag it onto.
set -eu
cd "$(dirname "$0")/.."

scripts/bundle.sh
stage=$(mktemp -d)
cp -R dist/Nevis.app "$stage/"
ln -s /Applications "$stage/Applications"
rm -f dist/Nevis.dmg
hdiutil create -volname Nevis -srcfolder "$stage" -fs HFS+ -format ULFO -ov dist/Nevis.dmg >/dev/null
rm -rf "$stage"
echo dist/Nevis.dmg
